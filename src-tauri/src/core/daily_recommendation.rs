//! «今日推荐» — generation of a real playlist from *aggregated* library features.
//!
//! The LLM never sees an individual track: it receives a compact library
//! portrait and returns a closed-vocabulary feature recipe. Everything that
//! touches concrete tracks stays local (tickets 02/03/04 of the wayfinder map).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use chrono::{Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::SqlitePool;

use crate::core::smart_playlist::engine;
use crate::core::smart_playlist::rules::{
    build_order, build_where, Group, Limit, Match, Node, Op, Rule, SmartRules, Value as RuleValue,
};
use crate::mapper::playlist::playlist::playlist_track_view::PlaylistTrackView;
use crate::repository::library::library_track_repository::LibraryTrackRepository;
use crate::repository::playlist::playlist_repository::PlaylistRepository;
use crate::repository::settings::settings_repository::SettingsRepository;

const INTENTS: &[&str] = &[
    "comfort", "energize", "focus", "discover", "nostalgia", "mellow", "celebrate",
];
const MOODS: &[&str] = &["怀旧", "振作", "平静", "略感伤", "轻快", "专注"];
const WEATHERS: &[&str] = &["晴", "雨", "阴", "雪", "风"];
const RATING_TIERS: &[&str] = &["unrated", "low", "mid", "high"];
const MIN_TRACKS: usize = 10;
const MAX_TRACKS: usize = 50;
const PER_ARTIST_CAP: usize = 4;
const CATALOG_MAX_CHARS: usize = 6000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyRecommendation {
    pub playlist_id: i64,
    pub name: String,
    pub reason: String,
    /// `llm` when a recipe was accepted, `local` on silent fallback.
    pub source: String,
    pub date: String,
    pub tracks: Vec<DailyTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectionResult {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Lists {
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default)]
    pub decades: Vec<String>,
    #[serde(default)]
    pub formats: Vec<String>,
    #[serde(default)]
    pub rating_tiers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BoostEntry {
    pub value: String,
    pub weight: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Weights {
    #[serde(default = "half")]
    pub familiarity: f64,
    #[serde(default = "half")]
    pub novelty: f64,
    #[serde(default = "half")]
    pub mood_match: f64,
}

impl Default for Weights {
    fn default() -> Self {
        Self { familiarity: 0.5, novelty: 0.5, mood_match: 0.5 }
    }
}

fn half() -> f64 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SoftContext {
    #[serde(default)]
    pub mood: Option<String>,
    #[serde(default)]
    pub weather: Option<String>,
}

/// `deny_unknown_fields` is deliberate: a model that emits `tracks`, `ids` or
/// `paths` has broken the one rule we cannot negotiate — item selection stays
/// local. Such a response fails to parse and is rejected as a whole.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub schema_version: i64,
    pub intent: String,
    pub reason: String,
    #[serde(default)]
    pub include: Lists,
    #[serde(default)]
    pub exclude: Lists,
    #[serde(rename = "boost", default)]
    pub boost_items: Vec<BoostEntry>,
    #[serde(default)]
    pub weights: Weights,
    #[serde(default)]
    pub soft_context: SoftContext,
}

#[derive(Debug, Deserialize)]
struct ChatResponse {
    choices: Vec<ChatChoice>,
}

#[derive(Debug, Deserialize)]
struct ChatChoice {
    message: ChatMessage,
}

#[derive(Debug, Deserialize)]
struct ChatMessage {
    content: Option<String>,
}

fn today() -> String {
    Local::now().format("%Y-%m-%d").to_string()
}

fn fallback_label(locale: &str) -> &'static str {
    match locale {
        "en" => "Local daily mix",
        "fr" => "Mix local du jour",
        "de" => "Lokaler Daily Mix",
        "es" => "Mix local del día",
        "it" => "Mix locale del giorno",
        _ => "本地每日混歌",
    }
}

fn cache_key(profil_id: i64, library_id: i64) -> String {
    format!("daily_recommendation:{profil_id}:{library_id}")
}

/// The generated card is a system playlist: no rename, no edit, no delete.
pub async fn is_daily_playlist(pool: &SqlitePool, playlist_id: i64) -> bool {
    let name: Option<String> = sqlx::query_scalar("SELECT name FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    name.as_deref() == Some("今日推荐")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CacheEntry {
    date: String,
    playlist_id: i64,
    reason: String,
    source: String,
    renewals: i64,
    /// 2 = sélection multi-bibliothèques (Emby inclus). Les anciennes entrées
    /// sont régénérées même si elles portent la date du jour.
    #[serde(default)]
    algo: u32,
}

const CACHE_ALGO: u32 = 2;

async fn setting(pool: &SqlitePool, key: &'static str) -> String {
    SettingsRepository::get(pool, key)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .trim()
        .to_string()
}

async fn credentials(pool: &SqlitePool) -> Result<(String, String, String), String> {
    let endpoint = setting(pool, "ai_endpoint").await;
    let key = setting(pool, "ai_api_key").await;
    let model = setting(pool, "ai_model").await;
    if endpoint.is_empty() || key.is_empty() || model.is_empty() {
        return Err("ai_not_configured".into());
    }
    Ok((endpoint, key, model))
}

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| format!("http client: {e}"))
}

/// Minimal ping used by the settings page. Never logs the key.
pub async fn test_connection(pool: &SqlitePool) -> Result<ConnectionResult, String> {
    let (endpoint, key, model) = credentials(pool).await?;
    let client = http_client()?;
    let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    let response = client
        .post(url)
        .header("Authorization", format!("Bearer {key}"))
        .json(&json!({
            "model": model,
            "messages": [{"role": "user", "content": "ping"}],
            "max_tokens": 1
        }))
        .send()
        .await
        .map_err(|e| format!("request: {e}"))?;
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    if status.is_success() && body.contains("choices") {
        Ok(ConnectionResult { ok: true, message: "ok".into() })
    } else {
        Ok(ConnectionResult {
            ok: false,
            message: format!("HTTP {status}"),
        })
    }
}

async fn pairs(
    pool: &SqlitePool,
    sql: &str,
    library_id: i64,
) -> Vec<(String, i64)> {
    sqlx::query_as::<_, (String, i64)>(sqlx::AssertSqlSafe(sql.to_string()))
        .bind(library_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default()
}

fn top(mut rows: Vec<(String, i64)>, n: usize) -> Vec<(String, i64)> {
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.into_iter().filter(|(v, _)| !v.is_empty()).take(n).collect()
}

fn normalize(rows: &[(String, i64)]) -> serde_json::Map<String, Value> {
    let total: i64 = rows.iter().map(|(_, n)| *n).sum::<i64>().max(1);
    let mut out = serde_json::Map::new();
    for (value, n) in rows.iter().take(6) {
        let share = (*n as f64 / total as f64 * 100.0).round() / 100.0;
        out.insert(value.clone(), json!(share));
    }
    out
}

/// The compact portrait sent to the model. Aggregates only — no file paths,
/// no titles, no ids of individual tracks.
pub async fn build_catalog(
    pool: &SqlitePool,
    profil_id: i64,
    _library_id: i64,
    locale: &str,
) -> Result<Value, String> {
    let from = "FROM library_tracks lt
        LEFT JOIN library_cache lc ON lc.id = lt.cache_id
        LEFT JOIN library_albums la ON la.id = lt.library_album_id
        LEFT JOIN library_files lf ON lf.id = lt.file_id
        LEFT JOIN artists a ON a.id = lt.artist_id
        WHERE lt.library_id IN (SELECT id FROM library WHERE profil_id = ?)";

    let genre_rows = pairs(
        pool,
        &format!("SELECT lc.genre, COUNT(*) {from} AND lc.genre IS NOT NULL AND lc.genre <> '' GROUP BY lc.genre"),
        profil_id,
    )
    .await;
    let artist_rows = pairs(
        pool,
        &format!("SELECT a.name, COUNT(*) {from} AND a.name IS NOT NULL AND a.name <> '' GROUP BY a.name"),
        profil_id,
    )
    .await;
    let decade_sql = format!(
        "SELECT CAST(COALESCE(la.year, CAST(substr(lc.year, 1, 4) AS INTEGER)) / 10 AS INTEGER) * 10 AS d, COUNT(*) {from}
         GROUP BY d HAVING d IS NOT NULL"
    );
    let decade_rows: Vec<(String, i64)> = sqlx::query_as::<_, (Option<i64>, i64)>(
        sqlx::AssertSqlSafe(decade_sql),
    )
    .bind(profil_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(d, n)| (format!("{}s", d.unwrap_or(0)), n))
    .collect();
    let format_rows = pairs(
        pool,
        &format!("SELECT COALESCE(NULLIF(lc.audio_format, ''), UPPER(lf.extension), 'unknown') AS f, COUNT(*) {from} GROUP BY f"),
        profil_id,
    )
    .await;
    let rating_rows = pairs(
        pool,
        &format!("SELECT CASE WHEN lt.rating >= 4.5 THEN 'high' WHEN lt.rating >= 3.5 THEN 'mid' WHEN lt.rating > 0 THEN 'low' ELSE 'unrated' END AS t, COUNT(*) {from} GROUP BY t"),
        profil_id,
    )
    .await;

    let genre_top = top(genre_rows, 10);
    let artist_top = top(artist_rows, 8);
    let decade_top = top(decade_rows, 8);
    let format_top = top(format_rows, 8);
    let rating_top = top(rating_rows, 4);

    // Immediate signals only (ticket 01). Skips/searches/dislikes arrive later.
    let liked_sql = format!(
        "SELECT lc.genre, COUNT(*) FROM library_tracks lt
         LEFT JOIN library_cache lc ON lc.id = lt.cache_id
         JOIN track_liked tl ON tl.path = (SELECT lf.path FROM library_files lf WHERE lf.id = lt.file_id)
         WHERE lt.library_id IN (SELECT id FROM library WHERE profil_id = ?)
           AND lc.genre IS NOT NULL AND lc.genre <> '' AND tl.profil_id = ?
         GROUP BY lc.genre"
    );
    let liked_genres: Vec<(String, i64)> = sqlx::query_as::<_, (String, i64)>(
        sqlx::AssertSqlSafe(liked_sql),
    )
        .bind(profil_id)
        .bind(profil_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();

    let taste_sql = format!(
        "SELECT lc.genre, SUM(lt.play_count + CASE WHEN tl.path IS NOT NULL THEN 3 ELSE 0 END)
         FROM library_tracks lt
         LEFT JOIN library_cache lc ON lc.id = lt.cache_id
         LEFT JOIN track_liked tl ON tl.path = (SELECT lf.path FROM library_files lf WHERE lf.id = lt.file_id) AND tl.profil_id = ?
         WHERE lt.library_id IN (SELECT id FROM library WHERE profil_id = ?)
           AND lc.genre IS NOT NULL AND lc.genre <> ''
         GROUP BY lc.genre"
    );
    let taste_rows: Vec<(String, i64)> = sqlx::query_as::<_, (String, i64)>(
        sqlx::AssertSqlSafe(taste_sql),
    )
        .bind(profil_id)
        .bind(profil_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
    let taste_genres = normalize(&top(taste_rows, 6));

    let has_signal = !taste_genres.is_empty();
    let now = Local::now();
    let season = match now.month() {
        3..=5 => "spring",
        6..=8 => "summer",
        9..=11 => "autumn",
        _ => "winter",
    };
    let time_of_day = match now.hour() {
        5..=11 => "morning",
        12..=17 => "afternoon",
        18..=21 => "evening",
        _ => "night",
    };

    let vocabulary = json!({
        "genres": genre_top.iter().map(|(v,_)| v).collect::<Vec<_>>(),
        "artists": artist_top.iter().map(|(v,_)| v).collect::<Vec<_>>(),
        "decades": decade_top.iter().map(|(v,_)| v).collect::<Vec<_>>(),
        "formats": format_top.iter().map(|(v,_)| v).collect::<Vec<_>>(),
        "rating_tiers": RATING_TIERS,
        "intents": INTENTS,
        "moods": MOODS,
        "weathers": WEATHERS
    });

    Ok(json!({
        "schema_version": 1,
        "locale": locale,
        "library": {
            "tracks": genre_top.iter().map(|(_,n)| n).sum::<i64>(),
            "artists": artist_top.len(),
            "genres": genre_top.len()
        },
        "vocabulary": vocabulary,
        "distribution": {
            "genres": genre_top,
            "artists": artist_top,
            "decades": decade_top,
            "formats": format_top,
            "rating_tiers": rating_top
        },
        "behavior": {
            "window_days": 14,
            "available_now": {
                "play_count_top_genres": genre_top.iter().take(4).map(|(v,_)| v.clone()).collect::<Vec<_>>(),
                "liked_top_genres": liked_genres.iter().take(6).map(|(v,_)| v.clone()).collect::<Vec<_>>(),
                "recent_played_genres": genre_top.iter().take(3).map(|(v,_)| v.clone()).collect::<Vec<_>>()
            },
            "pending_telemetry": ["completed", "skipped", "search", "post_search_play", "dislike"]
        },
        "taste_vector": { "genres": taste_genres },
        "soft_context": {
            "mood": if has_signal { json!({"value":"怀旧","source":"history","confidence":0.7}) } else { Value::Null },
            "weather": Value::Null,
            "time_of_day": time_of_day,
            "season": season
        },
        "limits": {
            "max_tracks": MAX_TRACKS,
            "min_tracks": MIN_TRACKS,
            "per_artist_cap": PER_ARTIST_CAP,
            "min_genres": 3
        }
    }))
}

fn schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["schema_version", "intent", "reason"],
        "properties": {
            "schema_version": {"const": 1},
            "intent": {"type": "string", "enum": INTENTS},
            "reason": {"type": "string", "maxLength": 120},
            "include": {"type": "object"},
            "exclude": {"type": "object"},
            "boost": {"type": "object"},
            "weights": {"type": "object"},
            "soft_context": {"type": "object"}
        }
    })
}

fn system_prompt(locale: &str) -> String {
    format!(
        "You are a music-programming assistant for a LOCAL music library.\n\
         You receive aggregated library features only — no individual tracks.\n\
         Respond with ONE JSON object matching the supplied schema, nothing else.\n\
         Choose every enum value from the library vocabulary. Never invent artists or genres.\n\
         Never output track ids, titles, paths or any per-track field.\n\
         `include`/`exclude` pick values from `vocabulary`; `boost` entries are {{value,weight}} with weight 0–2.\n\
         `weights` values are 0–1. `soft_context` is a weak hint and may be null.\n\
         Write `reason` as ONE short sentence in the user's UI language: {locale}.\n\
         Do not mention song titles in `reason`. Keep the `reason` under 120 characters."
    )
}

/// Ask the model. Three attempts: json_schema → json_object → plain prompt.
/// A 4xx from the endpoint means "unsupported", not "bad recipe".
pub async fn ask_llm(pool: &SqlitePool, catalog: &Value, locale: &str) -> Result<Recipe, String> {
    let (endpoint, key, model) = credentials(pool).await?;
    let client = http_client()?;
    let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    let mut catalog_text = catalog.to_string();
    if catalog_text.len() > CATALOG_MAX_CHARS {
        catalog_text.truncate(CATALOG_MAX_CHARS);
    }
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt(locale)},
            {"role": "user", "content": catalog_text}
        ],
        "temperature": 0.85,
        "max_tokens": 700
    });

    let mut last_error = String::from("no response");
    for format in [
        json!({"type": "json_schema", "json_schema": {"name": "daily_recipe", "strict": true, "schema": schema()}}),
        json!({"type": "json_object"}),
        Value::Null,
    ] {
        let mut payload = body.clone();
        if let Some(f) = format.as_object() {
            payload["response_format"] = json!(f);
        }
        let response = match client
            .post(&url)
            .header("Authorization", format!("Bearer {key}"))
            .json(&payload)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => {
                last_error = format!("network: {e}");
                continue;
            }
        };
        let status = response.status();
        let raw = response.text().await.unwrap_or_default();
        if !status.is_success() {
            last_error = format!("HTTP {status}");
            if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNPROCESSABLE_ENTITY {
                continue; // endpoint does not support this response_format
            }
            return Err(last_error);
        }
        let chat: ChatResponse = match serde_json::from_str(&raw) {
            Ok(c) => c,
            Err(e) => {
                last_error = format!("bad response json: {e}");
                continue;
            }
        };
        let content = chat.choices.first().and_then(|c| c.message.content.clone()).unwrap_or_default();
        match serde_json::from_str::<Recipe>(&content) {
            Ok(recipe) => return Ok(recipe),
            Err(e) => last_error = format!("bad recipe: {e}"),
        }
    }
    Err(last_error)
}

/// Local business validation after schema parsing (ticket 02).
fn validate(mut recipe: Recipe, catalog: &Value) -> Result<Recipe, String> {
    if recipe.schema_version != 1 {
        return Err("bad schema_version".into());
    }
    if !INTENTS.contains(&recipe.intent.as_str()) {
        return Err("intent outside vocabulary".into());
    }
    let reason = recipe.reason.trim().to_string();
    if reason.is_empty() || reason.chars().count() > 120 || reason.contains('/') {
        return Err("invalid reason".into());
    }
    recipe.reason = reason;

    let vocab = |key: &str| -> HashSet<String> {
        catalog["vocabulary"][key]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    let (genres, artists, decades, formats, tiers) = (
        vocab("genres"), vocab("artists"), vocab("decades"), vocab("formats"), vocab("rating_tiers"),
    );
    let filter = |list: &mut Vec<String>, allowed: &HashSet<String>| {
        list.retain(|v| allowed.contains(v));
    };
    filter(&mut recipe.include.genres, &genres);
    filter(&mut recipe.include.artists, &artists);
    filter(&mut recipe.include.decades, &decades);
    filter(&mut recipe.include.formats, &formats);
    filter(&mut recipe.include.rating_tiers, &tiers);
    filter(&mut recipe.exclude.genres, &genres);
    filter(&mut recipe.exclude.artists, &artists);
    filter(&mut recipe.exclude.decades, &decades);

    // exclude wins over include
    let excluded_genres = recipe.exclude.genres.clone();
    let excluded_artists = recipe.exclude.artists.clone();
    let excluded_decades = recipe.exclude.decades.clone();
    recipe.include.genres.retain(|v| !excluded_genres.contains(v));
    recipe.include.artists.retain(|v| !excluded_artists.contains(v));
    recipe.include.decades.retain(|v| !excluded_decades.contains(v));

    recipe.boost_items.retain(|b| {
        b.weight.is_finite() && (0.0..=2.0).contains(&b.weight) && genres.contains(&b.value)
    });
    for w in [&mut recipe.weights.familiarity, &mut recipe.weights.novelty, &mut recipe.weights.mood_match] {
        if !w.is_finite() || !(0.0..=1.0).contains(w) {
            *w = 0.5;
        }
    }
    Ok(recipe)
}

fn rules_from_recipe(recipe: &Recipe) -> SmartRules {
    let mut groups: Vec<Node> = Vec::new();
    let mut push = |field: &str, values: &[String], op: Op| {
        if values.is_empty() {
            return;
        }
        let rules = values
            .iter()
            .map(|v| Node::Rule(Rule {
                field: field.to_string(),
                op,
                value: Some(RuleValue::Text(v.clone())),
            }))
            .collect();
        groups.push(Node::Group(Group { match_mode: Match::Any, rules }));
    };
    push("genre", &recipe.include.genres, Op::Is);
    push("artist", &recipe.include.artists, Op::Is);
    push("audio_format", &recipe.include.formats, Op::Is);
    for decade in &recipe.include.decades {
        let year: i64 = decade.trim_end_matches('s').parse().unwrap_or(0);
        if year == 0 {
            continue;
        }
        groups.push(Node::Rule(Rule {
            field: "year".into(),
            op: Op::Between,
            value: Some(RuleValue::Pair(year as f64, (year + 9) as f64)),
        }));
    }
    for tier in &recipe.include.rating_tiers {
        let rule = match tier.as_str() {
            "high" => Some(Rule { field: "rating".into(), op: Op::Gte, value: Some(RuleValue::Number(4.5)) }),
            "mid" => Some(Rule { field: "rating".into(), op: Op::Between, value: Some(RuleValue::Pair(3.5, 4.5)) }),
            "low" => Some(Rule { field: "rating".into(), op: Op::Lt, value: Some(RuleValue::Number(3.5)) }),
            "unrated" => Some(Rule { field: "rating".into(), op: Op::IsEmpty, value: None }),
            _ => None,
        };
        if let Some(r) = rule {
            groups.push(Node::Rule(r));
        }
    }
    // `exclude` needs a group of negations.
    let mut exclusions: Vec<Node> = Vec::new();
    let mut exclude = |field: &str, values: &[String]| {
        values.iter().for_each(|v| {
            exclusions.push(Node::Rule(Rule {
                field: field.to_string(),
                op: Op::IsNot,
                value: Some(RuleValue::Text(v.clone())),
            }))
        });
    };
    exclude("genre", &recipe.exclude.genres);
    exclude("artist", &recipe.exclude.artists);
    if !exclusions.is_empty() {
        groups.push(Node::Group(Group { match_mode: Match::All, rules: exclusions }));
    }
    if groups.is_empty() {
        groups.push(Node::Rule(Rule { field: "is_available".into(), op: Op::IsTrue, value: None }));
    }

    SmartRules {
        root: Group { match_mode: Match::All, rules: groups },
        limit: Some(Limit { count: Some(300), sort: Some("random".into()), desc: false }),
    }
}

async fn pick_tracks(
    pool: &SqlitePool,
    profil_id: i64,
    catalog: &Value,
    recipe: &Recipe,
    rules: &SmartRules,
) -> Result<Vec<DailyTrack>, String> {
    let candidates = engine::evaluate(pool, 0, rules, None).await?;
    // Tous les morceaux du profil, y compris les bibliothèques distantes
    // (Emby/Jellyfin) : une recommandation ne doit pas se limiter au local.
    let in_library: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT id FROM library_tracks WHERE library_id IN (SELECT id FROM library WHERE profil_id = ?)",
    )
    .bind(profil_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    let genre_by_id: HashMap<String, String> = sqlx::query_as::<_, (String, Option<String>)>(
        "SELECT lt.id, lc.genre FROM library_tracks lt
         LEFT JOIN library_cache lc ON lc.id = lt.cache_id
         WHERE lt.library_id IN (SELECT id FROM library WHERE profil_id = ?)",
    )
    .bind(profil_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .map(|(id, genre)| (id, genre.unwrap_or_default()))
    .collect();

    let taste = catalog["taste_vector"]["genres"].as_object();
    let boosts: HashMap<&str, f64> = recipe
        .boost_items
        .iter()
        .map(|b| (b.value.as_str(), b.weight))
        .collect();
    let mut scored: Vec<(f64, String, PlaylistTrackView)> = candidates
        .into_iter()
        .filter(|t| in_library.contains(&t.library_track_id))
        .map(|t| {
            let genre = genre_by_id.get(&t.library_track_id).cloned().unwrap_or_default();
            let taste_weight = taste
                .and_then(|m| m.get(&genre).and_then(|v| v.as_f64()))
                .unwrap_or(0.0);
            let boost = boosts.get(genre.as_str()).copied().unwrap_or(1.0);
            let familiar = t.play_count.max(0) as f64 / 20.0;
            let score = (1.0 + taste_weight * 1.5 + recipe.weights.mood_match * 0.1) * boost
                + familiar.min(1.0) * recipe.weights.familiarity
                + (1.0 - familiar.min(1.0)) * recipe.weights.novelty * 0.3;
            (score, genre, t)
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));

    let library_by_id: HashMap<String, i64> = sqlx::query_as::<_, (String, i64)>(
        "SELECT id, library_id FROM library_tracks WHERE library_id IN (SELECT id FROM library WHERE profil_id = ?)",
    )
    .bind(profil_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();

    // Mélange équilibré entre les bibliothèques : sans cela, une bibliothèque
    // distante (Emby) avec des dizaines de milliers de titres peut être noyée
    // par la bibliothèque locale — ou l'inverse.
    let mut buckets: HashMap<i64, Vec<(String, PlaylistTrackView)>> = HashMap::new();
    let mut per_artist: HashMap<String, usize> = HashMap::new();
    let mut genres: HashSet<String> = HashSet::new();
    for (_, genre, track) in scored {
        let artist = track.artist_name.clone().unwrap_or_default();
        let count = per_artist.entry(artist.clone()).or_insert(0);
        if *count >= PER_ARTIST_CAP {
            continue;
        }
        *count += 1;
        genres.insert(genre.clone());
        let lib = library_by_id.get(&track.library_track_id).copied().unwrap_or(0);
        buckets.entry(lib).or_default().push((genre, track));
    }
    for bucket in buckets.values_mut() {
        bucket.reverse(); // `pop()` renvoie alors le meilleur score de chaque bibliothèque.
    }
    let mut keys: Vec<i64> = buckets.keys().copied().collect();
    keys.sort();
    let mut out = Vec::new();
    'outer: loop {
        let mut added = false;
        for lib in &keys {
            if let Some(bucket) = buckets.get_mut(lib) {
                if let Some((_, track)) = bucket.pop() {
                    out.push(DailyTrack {
                        id: track.library_track_id,
                        title: track.title.unwrap_or_default(),
                        artist: track.artist_name.unwrap_or_default(),
                        path: track.path.unwrap_or_default(),
                    });
                    added = true;
                    if out.len() >= MAX_TRACKS {
                        break 'outer;
                    }
                }
            }
        }
        if !added {
            break;
        }
    }
    // Light guardrails: ≥3 genres and ≥10 tracks, otherwise fall back.
    if out.len() < MIN_TRACKS || genres.len() < 3 {
        return Ok(Vec::new());
    }
    Ok(out)
}

async fn load_cache(pool: &SqlitePool, profil_id: i64, library_id: i64) -> Option<CacheEntry> {
    let raw = SettingsRepository::get(pool, &cache_key(profil_id, library_id))
        .await
        .ok()??;
    serde_json::from_str(&raw).ok()
}

async fn save_cache(pool: &SqlitePool, profil_id: i64, library_id: i64, entry: &CacheEntry) {
    if let Ok(json) = serde_json::to_string(entry) {
        let _ = SettingsRepository::set(pool, &cache_key(profil_id, library_id), &json).await;
    }
}

/// Si le cache est perdu, on réutilise la playlist système existante au lieu
/// d'en créer une deuxième, et on supprime les doublons déjà présents.
async fn dedupe_daily_playlists(pool: &SqlitePool, profil_id: i64, keep_id: i64) {
    let duplicates: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM playlists WHERE profil_id = ? AND name = '今日推荐' AND id <> ?",
    )
    .bind(profil_id)
    .bind(keep_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    for id in duplicates {
        let _ = PlaylistRepository::delete_playlist(pool, id).await;
    }
}

async fn persist_playlist(
    pool: &SqlitePool,
    profil_id: i64,
    library_id: i64,
    existing: Option<i64>,
    rules: &SmartRules,
    reason: &str,
) -> Result<i64, String> {
    // Le jeu de règles sert d'abord à un large vivier de candidats (300) ;
    // celui qui est enregistré doit bornir la playlist à 30 morceaux, sinon
    // `get_playlist_tracks_view` restitue les 300 pistes à la carte.
    let mut stored = rules.clone();
    if let Some(limit) = stored.limit.as_mut() {
        limit.count = Some(MAX_TRACKS as i64);
    }
    let rules_json = serde_json::to_string(&stored).map_err(|e| format!("rules: {e}"))?;
    match existing {
        Some(id) => {
            sqlx::query(
                "UPDATE playlists SET rules = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ? AND profil_id = ?",
            )
            .bind(&rules_json)
            .bind(reason)
            .bind(id)
            .bind(profil_id)
            .execute(pool)
            .await
            .map_err(|e| format!("update playlist: {e}"))?;
            dedupe_daily_playlists(pool, profil_id, id).await;
            Ok(id)
        }
        None => {
            let reused: Option<i64> = sqlx::query_scalar(
                "SELECT id FROM playlists WHERE profil_id = ? AND name = '今日推荐' ORDER BY id LIMIT 1",
            )
            .bind(profil_id)
            .fetch_optional(pool)
            .await
            .ok()
            .flatten();
            let id = if let Some(id) = reused {
                sqlx::query(
                    "UPDATE playlists SET rules = ?, description = ?, updated_at = CURRENT_TIMESTAMP WHERE id = ?",
                )
                .bind(&rules_json)
                .bind(reason)
                .bind(id)
                .execute(pool)
                .await
                .map_err(|e| format!("reuse playlist: {e}"))?;
                id
            } else {
                PlaylistRepository::insert_smart(
                    pool,
                    profil_id,
                    "今日推荐",
                    "#8b5cf6",
                    "lucide:sparkles",
                    &rules_json,
                    true,
                    -1, // toutes les sources, y compris Emby
                )
                .await
                .map_err(|e| format!("create playlist: {e}"))?
            };
            let _ = sqlx::query(
                "UPDATE playlists SET library_id = ?, description = ?, source_id = -1 WHERE id = ?",
            )
            .bind(library_id)
            .bind(reason)
            .bind(id)
            .execute(pool)
            .await;
            dedupe_daily_playlists(pool, profil_id, id).await;
            Ok(id)
        }
    }
}

async fn fallback(
    pool: &SqlitePool,
    profil_id: i64,
    library_id: i64,
    cache: Option<CacheEntry>,
    reason: &str,
) -> Result<DailyRecommendation, String> {
    let rules = SmartRules {
        root: Group {
            match_mode: Match::All,
            rules: vec![Node::Rule(Rule { field: "is_available".into(), op: Op::IsTrue, value: None })],
        },
        limit: Some(Limit { count: Some(300), sort: Some("random".into()), desc: false }),
    };
    let tracks = pick_tracks(pool, profil_id, &json!({"taste_vector":{"genres":{}}}), &Recipe {
        schema_version: 1,
        intent: "discover".into(),
        reason: reason.into(),
        include: Lists::default(),
        exclude: Lists::default(),
        boost_items: vec![],
        weights: Weights { familiarity: 0.8, novelty: 0.2, mood_match: 0.0 },
        soft_context: SoftContext::default(),
    }, &rules).await.unwrap_or_default();
    let id = persist_playlist(pool, profil_id, library_id, cache.as_ref().map(|c| c.playlist_id), &rules, reason).await?;
    let entry = CacheEntry {
        date: today(),
        playlist_id: id,
        reason: reason.to_string(),
        source: "local".into(),
        renewals: cache.as_ref().map(|c| c.renewals).unwrap_or(0),
        algo: CACHE_ALGO,
    };
    save_cache(pool, profil_id, library_id, &entry).await;
    Ok(DailyRecommendation {
        playlist_id: id,
        name: "今日推荐".into(),
        reason: reason.to_string(),
        source: "local".into(),
        date: entry.date,
        tracks,
    })
}

/// Main entry. `renew` bypasses the daily cache but respects the quota.
pub async fn generate(
    pool: &SqlitePool,
    profil_id: i64,
    library_id: i64,
    renew: bool,
) -> Result<DailyRecommendation, String> {
    let locale = SettingsRepository::get(pool, "language")
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "fr".into());
    let mut cache = load_cache(pool, profil_id, library_id).await;
    // Une entrée d'avant la sélection multi-bibliothèques doit être régénérée
    // même si elle porte la date du jour ; on garde l'id de la playlist pour
    // réécrire la même carte au lieu d'en créer une deuxième.
    if let Some(c) = &cache {
        if c.algo < CACHE_ALGO {
            cache = Some(CacheEntry {
                date: String::new(),
                playlist_id: c.playlist_id,
                reason: c.reason.clone(),
                source: c.source.clone(),
                renewals: 0,
                algo: CACHE_ALGO,
            });
        }
    }
    // Normalise aussi les playlists créées par les versions précédentes (LIMIT 30/300).
    if let Some(c) = &cache {
        ensure_playlist_capped(pool, c.playlist_id).await;
    }
    if !renew {
        if let Some(c) = &cache {
            if c.date == today() {
                let tracks = read_playlist_tracks(pool, profil_id, c.playlist_id).await;
                return Ok(DailyRecommendation {
                    playlist_id: c.playlist_id,
                    name: "今日推荐".into(),
                    reason: c.reason.clone(),
                    source: c.source.clone(),
                    date: c.date.clone(),
                    tracks,
                });
            }
        }
    }
    if let Some(c) = &cache {
        if c.date == today() && c.renewals >= 3 {
            let tracks = read_playlist_tracks(pool, profil_id, c.playlist_id).await;
            return Ok(DailyRecommendation {
                playlist_id: c.playlist_id,
                name: "今日推荐".into(),
                reason: c.reason.clone(),
                source: c.source.clone(),
                date: c.date.clone(),
                tracks,
            });
        }
    }

    let enabled = SettingsRepository::get(pool, "ai_enabled")
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        == "true";
    let fallback_reason = fallback_label(&locale);
    if !enabled {
        return fallback(pool, profil_id, library_id, cache, fallback_reason).await;
    }

    let catalog = build_catalog(pool, profil_id, library_id, &locale).await?;
    let recipe = match ask_llm(pool, &catalog, &locale).await.and_then(|r| validate(r, &catalog)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("[daily_recommendation] LLM unavailable, falling back: {e}");
            return fallback(pool, profil_id, library_id, cache, fallback_reason).await;
        }
    };
    let rules = rules_from_recipe(&recipe);
    if let Err(e) = (|| {
        build_where(&rules)?;
        build_order(&rules.limit)?;
        Ok::<(), String>(())
    })() {
        eprintln!("[daily_recommendation] invalid rules, falling back: {e}");
        return fallback(pool, profil_id, library_id, cache, fallback_reason).await;
    }
    let tracks = pick_tracks(pool, profil_id, &catalog, &recipe, &rules).await.unwrap_or_default();
    if tracks.is_empty() {
        return fallback(pool, profil_id, library_id, cache, fallback_reason).await;
    }

    let id = persist_playlist(pool, profil_id, library_id, cache.as_ref().map(|c| c.playlist_id), &rules, &recipe.reason).await?;
    let entry = CacheEntry {
        date: today(),
        playlist_id: id,
        reason: recipe.reason.clone(),
        source: "llm".into(),
        renewals: cache.as_ref().filter(|c| c.date == today()).map(|c| c.renewals + 1).unwrap_or(0),
        algo: CACHE_ALGO,
    };
    save_cache(pool, profil_id, library_id, &entry).await;
    Ok(DailyRecommendation {
        playlist_id: id,
        name: "今日推荐".into(),
        reason: recipe.reason,
        source: "llm".into(),
        date: entry.date,
        tracks,
    })
}

async fn ensure_playlist_capped(pool: &SqlitePool, playlist_id: i64) {
    let raw: Option<String> = sqlx::query_scalar("SELECT rules FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let Some(raw) = raw else { return };
    let Ok(mut rules) = serde_json::from_str::<SmartRules>(&raw) else { return };
    let wrong = rules
        .limit
        .as_ref()
        .and_then(|l| l.count)
        .map(|n| n != MAX_TRACKS as i64)
        .unwrap_or(true);
    if !wrong {
        return;
    }
    if let Some(limit) = rules.limit.as_mut() {
        limit.count = Some(MAX_TRACKS as i64);
    } else {
        rules.limit = Some(Limit { count: Some(MAX_TRACKS as i64), sort: Some("random".into()), desc: false });
    }
    if let Ok(json) = serde_json::to_string(&rules) {
        let _ = sqlx::query("UPDATE playlists SET rules = ? WHERE id = ?")
            .bind(json)
            .bind(playlist_id)
            .execute(pool)
            .await;
    }
}

async fn read_playlist_tracks(pool: &SqlitePool, profil_id: i64, playlist_id: i64) -> Vec<DailyTrack> {
    let rules: Option<String> = sqlx::query_scalar("SELECT rules FROM playlists WHERE id = ?")
        .bind(playlist_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_default();
    let Some(rules) = rules else { return Vec::new() };
    let Ok(parsed) = serde_json::from_str::<SmartRules>(&rules) else { return Vec::new() };
    let Ok(tracks) = engine::evaluate(pool, playlist_id, &parsed, None).await else { return Vec::new() };
    let in_library: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT id FROM library_tracks WHERE library_id IN (SELECT id FROM library WHERE profil_id = ?)",
    )
    .bind(profil_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default()
    .into_iter()
    .collect();
    tracks
        .into_iter()
        .filter(|t| in_library.contains(&t.library_track_id))
        .take(MAX_TRACKS)
        .map(|t| DailyTrack {
            id: t.library_track_id,
            title: t.title.unwrap_or_default(),
            artist: t.artist_name.unwrap_or_default(),
            path: t.path.unwrap_or_default(),
        })
        .collect()
}

pub async fn record_play_event(
    pool: &SqlitePool,
    profil_id: i64,
    path: &str,
    outcome: &str,
) -> Result<(), String> {
    let outcome = match outcome {
        "start" | "completed" | "skipped" | "stopped" => outcome,
        _ => return Err("invalid outcome".into()),
    };
    let track_id = LibraryTrackRepository::find_id_by_path(pool, path).await.ok().flatten();
    if outcome == "start" {
        sqlx::query(
            "INSERT INTO play_events (profil_id, track_id, path, outcome, started_at) VALUES (?, ?, ?, 'start', CURRENT_TIMESTAMP)",
        )
        .bind(profil_id)
        .bind(track_id)
        .bind(path)
        .execute(pool)
        .await
        .map_err(|e| format!("record start: {e}"))?;
    } else {
        let updated = sqlx::query(
            "UPDATE play_events SET outcome = ?, ended_at = CURRENT_TIMESTAMP WHERE id = (
                SELECT id FROM play_events WHERE profil_id = ? AND path = ? AND outcome = 'start'
                ORDER BY started_at DESC LIMIT 1)",
        )
        .bind(outcome)
        .bind(profil_id)
        .bind(path)
        .execute(pool)
        .await
        .map_err(|e| format!("record outcome: {e}"))?;
        if updated.rows_affected() == 0 {
            sqlx::query(
                "INSERT INTO play_events (profil_id, track_id, path, outcome, ended_at) VALUES (?, ?, ?, ?, CURRENT_TIMESTAMP)",
            )
            .bind(profil_id)
            .bind(track_id)
            .bind(path)
            .bind(outcome)
            .execute(pool)
            .await
            .map_err(|e| format!("record outcome insert: {e}"))?;
        }
    }
    Ok(())
}

pub async fn record_search(
    pool: &SqlitePool,
    profil_id: i64,
    query: &str,
    matched_track_ids: &[String],
) -> Result<(), String> {
    let ids = serde_json::to_string(matched_track_ids).unwrap_or_else(|_| "[]".into());
    sqlx::query(
        "INSERT INTO search_query_log (profil_id, query, matched_track_ids) VALUES (?, ?, ?)",
    )
    .bind(profil_id)
    .bind(query)
    .bind(ids)
    .execute(pool)
    .await
    .map_err(|e| format!("record search: {e}"))?;
    Ok(())
}
