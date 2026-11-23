//! Commandes Tauri pour «今日推荐» et les signaux de comportement.
//! Aucune donnée n'est envoyée tant que l'utilisateur n'a pas activé
//! la fonction dans les réglages AI.

use tauri::State;

use crate::core::daily_recommendation::{
    self, ConnectionResult, DailyRecommendation,
};
use crate::state::AppState;

async fn library_of(pool: &sqlx::SqlitePool, profil_id: i64, library_id: Option<i64>) -> Result<i64, String> {
    if let Some(id) = library_id {
        return Ok(id);
    }
    sqlx::query_scalar::<_, i64>("SELECT id FROM library WHERE profil_id = ? ORDER BY id LIMIT 1")
        .bind(profil_id)
        .fetch_optional(pool)
        .await
        .map_err(|e| format!("bibliothèque : {e}"))?
        .ok_or_else(|| "Aucune bibliothèque pour ce profil".into())
}

#[tauri::command]
pub async fn test_llm_connection(state: State<'_, AppState>) -> Result<ConnectionResult, String> {
    daily_recommendation::test_connection(&state.pool).await
}

#[tauri::command]
pub async fn get_daily_recommendation(
    state: State<'_, AppState>,
    profil_id: i64,
    library_id: Option<i64>,
) -> Result<DailyRecommendation, String> {
    let library_id = library_of(&state.pool, profil_id, library_id).await?;
    daily_recommendation::generate(&state.pool, profil_id, library_id, false).await
}

#[tauri::command]
pub async fn renew_daily_recommendation(
    state: State<'_, AppState>,
    profil_id: i64,
    library_id: Option<i64>,
) -> Result<DailyRecommendation, String> {
    let library_id = library_of(&state.pool, profil_id, library_id).await?;
    daily_recommendation::generate(&state.pool, profil_id, library_id, true).await
}

#[tauri::command]
pub async fn record_play_event(
    state: State<'_, AppState>,
    profil_id: i64,
    path: String,
    outcome: String,
) -> Result<(), String> {
    daily_recommendation::record_play_event(&state.pool, profil_id, &path, &outcome).await
}

#[tauri::command]
pub async fn record_search(
    state: State<'_, AppState>,
    profil_id: i64,
    query: String,
    matched_track_ids: Vec<String>,
) -> Result<(), String> {
    daily_recommendation::record_search(&state.pool, profil_id, &query, &matched_track_ids).await
}
