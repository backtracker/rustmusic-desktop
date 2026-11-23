-- Événements de comportement pour «今日推荐» (wayfinder, tickets 01/03).
-- Ces tables ne sont écrites que par les hooks explicites du lecteur :
-- `last_position` n'est PAS un signal de complétion (voir ticket 01).

CREATE TABLE IF NOT EXISTS play_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profil_id INTEGER NOT NULL,
  track_id TEXT NULL,
  path TEXT NOT NULL,
  outcome TEXT NOT NULL,          -- start | completed | skipped | stopped
  started_at DATETIME NULL,
  ended_at DATETIME NULL,
  source_id INTEGER NOT NULL DEFAULT 0,
  FOREIGN KEY (profil_id) REFERENCES profil(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_play_events_profil_started
  ON play_events(profil_id, started_at DESC);

CREATE TABLE IF NOT EXISTS search_query_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profil_id INTEGER NOT NULL,
  query TEXT NOT NULL,
  matched_track_ids TEXT NULL,    -- JSON array
  source_id INTEGER NULL,
  created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
  FOREIGN KEY (profil_id) REFERENCES profil(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_search_query_log_profil_created
  ON search_query_log(profil_id, created_at DESC);

-- Miroir de track_liked, mais sans écriture serveur : un « je n'aime pas »
-- est une pondération locale faible, réversible, qui décroît avec le temps.
CREATE TABLE IF NOT EXISTS track_dislike (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  profil_id INTEGER NOT NULL,
  path TEXT NOT NULL,
  created_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
  FOREIGN KEY (profil_id) REFERENCES profil(id) ON DELETE CASCADE,
  UNIQUE(profil_id, path)
);
CREATE INDEX IF NOT EXISTS idx_track_dislike_profil_created
  ON track_dislike(profil_id, created_at DESC);
