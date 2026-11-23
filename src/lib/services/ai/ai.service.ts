/**
 * Wrapper for the Tauri commands behind «今日推荐» (daily recommendation).
 * Mirror of `src-tauri/src/commands/ai/ai_command.rs`.
 *
 * The feature is strictly opt-in: nothing leaves the machine until the user
 * fills in an OpenAI-compatible endpoint and flips the switch in settings.
 */

import { invoke } from "@tauri-apps/api/core";

export type PlayOutcome = "start" | "completed" | "skipped" | "stopped";

export type DailyRecommendation = {
  /** Id of the generated smart playlist (is_mix=1). */
  playlist_id: number;
  name: string;
  /** One sentence in the current UI language, written by the LLM. */
  reason: string;
  /** `llm` when the recipe was accepted, `local` on silent fallback. */
  source: "llm" | "local";
  /** Local date `YYYY-MM-DD` this list was generated for. */
  date: string;
  tracks: Array<{
    id: string;
    title: string;
    artist: string;
    path: string;
  }>;
};

export type ConnectionResult = {
  ok: boolean;
  /** Short, already-localisable token on failure; raw error on success. */
  message: string;
};

/** Minimal `POST /chat/completions` ping with `max_tokens: 1`. */
export async function testLlmConnection(): Promise<ConnectionResult> {
  return invoke<ConnectionResult>("test_llm_connection");
}

/** Read today's card. Generates on first call of the day when enabled. */
export async function getDailyRecommendation(
  profilId: number,
  libraryId?: number | null,
): Promise<DailyRecommendation | null> {
  return invoke<DailyRecommendation | null>("get_daily_recommendation", {
    profilId,
    libraryId: libraryId ?? null,
  });
}

/** Ask the LLM again for a different set (subject to the daily quota). */
export async function renewDailyRecommendation(
  profilId: number,
  libraryId?: number | null,
): Promise<DailyRecommendation | null> {
  return invoke<DailyRecommendation | null>("renew_daily_recommendation", {
    profilId,
    libraryId: libraryId ?? null,
  });
}

/** Behaviour telemetry required by the taste profile (ticket 01). */
export async function recordPlayEvent(
  profilId: number,
  path: string,
  outcome: PlayOutcome,
): Promise<void> {
  return invoke<void>("record_play_event", { profilId, path, outcome });
}

export async function recordSearch(
  profilId: number,
  query: string,
  matchedTrackIds: string[],
): Promise<void> {
  return invoke<void>("record_search", { profilId, query, matchedTrackIds });
}
