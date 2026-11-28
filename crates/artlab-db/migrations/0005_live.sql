-- Art Lab, migration 0005 (Live room): finished speeches and prompt history. Additive only.
CREATE TABLE speeches (
  id           TEXT PRIMARY KEY,
  asset_id     TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
  name         TEXT NOT NULL,
  text         TEXT NOT NULL,
  lang         TEXT NOT NULL,                 -- a code from [live.languages], such as en
  voice        TEXT NOT NULL,                 -- owner-local (more later)
  duration_ms  INTEGER NOT NULL DEFAULT 0,
  favourite    INTEGER NOT NULL DEFAULT 0,
  plays        INTEGER NOT NULL DEFAULT 0,
  created_at   INTEGER NOT NULL
);
CREATE INDEX speeches_created ON speeches(created_at DESC);

CREATE TABLE prompt_history (
  id          TEXT PRIMARY KEY,
  kind        TEXT NOT NULL,                  -- speech_write | speech_improve | title
  lang        TEXT NOT NULL DEFAULT '',
  input       TEXT NOT NULL,
  output      TEXT NOT NULL,
  model       TEXT NOT NULL,
  usd         REAL NOT NULL DEFAULT 0,
  seconds     REAL NOT NULL DEFAULT 0,
  created_at  INTEGER NOT NULL
);
CREATE INDEX prompt_history_created ON prompt_history(created_at DESC);
