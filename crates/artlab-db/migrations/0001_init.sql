-- Art Lab, migration 0001 (M1). Times are unix seconds.

CREATE TABLE assets (
  id          TEXT PRIMARY KEY,
  kind        TEXT NOT NULL,               -- image | ...
  path        TEXT NOT NULL,               -- relative to the data dir: assets/<blake3>.<ext>
  blake3      TEXT NOT NULL,
  mime        TEXT NOT NULL,
  width       INTEGER,
  height      INTEGER,
  created_at  INTEGER NOT NULL
);
CREATE INDEX assets_created ON assets(created_at DESC);
CREATE INDEX assets_blake3 ON assets(blake3);

CREATE TABLE provenance (
  asset_id          TEXT PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
  source_kind       TEXT NOT NULL CHECK (source_kind IN ('generated','uploaded','derived')),
  engine            TEXT,
  model             TEXT,
  prompt            TEXT,
  seed              INTEGER,
  params_json       TEXT,
  parent_asset_ids  TEXT NOT NULL DEFAULT '[]'  -- JSON array of asset ids
);

-- never optional: every asset has a licence row
CREATE TABLE licence (
  asset_id       TEXT PRIMARY KEY REFERENCES assets(id) ON DELETE CASCADE,
  text           TEXT NOT NULL,
  commercial_ok  INTEGER NOT NULL DEFAULT 0,
  note           TEXT
);

CREATE TABLE consent (
  asset_id  TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
  subject   TEXT NOT NULL,
  kind      TEXT NOT NULL,                 -- own_work | written_consent | none
  evidence  TEXT,
  PRIMARY KEY (asset_id, subject)
);

CREATE TABLE characters (
  id          TEXT PRIMARY KEY,
  slug        TEXT NOT NULL UNIQUE,
  name        TEXT NOT NULL,
  notes       TEXT,
  created_at  INTEGER NOT NULL
);

CREATE TABLE character_assets (
  character_id  TEXT NOT NULL REFERENCES characters(id) ON DELETE CASCADE,
  asset_id      TEXT NOT NULL REFERENCES assets(id) ON DELETE CASCADE,
  role          TEXT NOT NULL CHECK (role IN ('reference','generated','canon_face')),
  PRIMARY KEY (character_id, asset_id)
);

CREATE TABLE jobs (
  id                TEXT PRIMARY KEY,
  kind              TEXT NOT NULL,
  status            TEXT NOT NULL CHECK (status IN ('queued','waiting_ok','running','done','failed','cancelled')),
  params_json       TEXT NOT NULL,
  result_asset_ids  TEXT NOT NULL DEFAULT '[]',
  error             TEXT,
  status_line       TEXT NOT NULL DEFAULT '',
  pause_ok          INTEGER NOT NULL DEFAULT 0,
  created_at        INTEGER NOT NULL,
  started_at        INTEGER,
  finished_at       INTEGER
);
CREATE INDEX jobs_status ON jobs(status, created_at);

-- one row at most: who holds the card
CREATE TABLE gpu_lease (
  one                  INTEGER PRIMARY KEY CHECK (one = 1),
  holder               TEXT NOT NULL,
  job_id               TEXT,
  since                INTEGER NOT NULL,
  expires_at           INTEGER NOT NULL,
  heretic_was_running  INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE sessions (
  id          TEXT PRIMARY KEY,            -- blake3 of the cookie token
  created_at  INTEGER NOT NULL,
  expires_at  INTEGER NOT NULL
);

CREATE TABLE settings (
  key    TEXT PRIMARY KEY,
  value  TEXT NOT NULL
);
