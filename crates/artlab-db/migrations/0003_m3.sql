-- Art Lab, migration 0003 (M3): workers and the job claim. Additive only.

-- Workers that take jobs over HTTP (/api/v1/workers). The token itself is shown
-- once when the worker is created and never stored; only its blake3 hash is.
CREATE TABLE workers (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL DEFAULT '',
  token_hash  TEXT NOT NULL UNIQUE,
  classes     TEXT NOT NULL DEFAULT '[]',   -- JSON array of worker classes it serves
  capacity    INTEGER NOT NULL DEFAULT 1,   -- jobs it may run at once
  last_seen   INTEGER,                      -- last register / heartbeat / claim / progress
  created_at  INTEGER NOT NULL,
  disabled    INTEGER NOT NULL DEFAULT 0    -- 1: token revoked
);

-- Who holds a job, and until when, before it goes back in line.
ALTER TABLE jobs ADD COLUMN worker_id TEXT;
ALTER TABLE jobs ADD COLUMN claimed_at INTEGER;
ALTER TABLE jobs ADD COLUMN lease_until INTEGER;
ALTER TABLE jobs ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0;
ALTER TABLE jobs ADD COLUMN percent INTEGER;
CREATE INDEX jobs_worker ON jobs(worker_id, status);
