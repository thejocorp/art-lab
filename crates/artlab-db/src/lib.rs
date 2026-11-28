//! SQLite storage for Art Lab: WAL mode, embedded migrations, runtime queries.

use anyhow::{Context, Result};
use artlab_core::{
    Asset, CardEngine, Character, CharacterAsset, CharacterAssetRole, Consent, GpuLease, Job,
    JobKind, JobStatus, Licence, Provenance, SourceKind, Worker,
};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{Row, Sqlite, SqlitePool, Transaction};
use std::path::Path;
use std::str::FromStr;

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
}

/// A transaction that will write, opened with `BEGIN IMMEDIATE`.
///
/// A plain `BEGIN` (deferred) transaction that reads first and writes later
/// cannot upgrade to a write when another connection committed in between:
/// SQLite answers "database is locked" at once, without waiting for the busy
/// timeout (`SQLITE_BUSY_SNAPSHOT` in WAL mode). The worker writes job rows all
/// the time, so a page action such as choosing a pose failed now and then.
/// `BEGIN IMMEDIATE` takes the write lock up front and waits its turn instead.
pub type WriteTx = Transaction<'static, Sqlite>;

fn ids_from_json(s: &str) -> Vec<String> {
    serde_json::from_str(s).unwrap_or_default()
}

fn ids_to_json(ids: &[String]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".into())
}

fn row_asset(r: &SqliteRow) -> Asset {
    Asset {
        id: r.get("id"),
        kind: r.get("kind"),
        path: r.get("path"),
        blake3: r.get("blake3"),
        mime: r.get("mime"),
        width: r.get("width"),
        height: r.get("height"),
        created_at: r.get("created_at"),
        archived_at: r.get("archived_at"),
    }
}

fn row_link(r: &SqliteRow) -> CharacterAsset {
    let role: String = r.get("role");
    CharacterAsset {
        character_id: r.get("character_id"),
        asset_id: r.get("asset_id"),
        role: CharacterAssetRole::parse(&role).unwrap_or(CharacterAssetRole::Reference),
        step: r.get("step"),
        label: r.get("label"),
        chosen: r.get::<i64, _>("chosen") != 0,
    }
}

fn row_job(r: &SqliteRow) -> Job {
    let kind: String = r.get("kind");
    let status: String = r.get("status");
    let ids: String = r.get("result_asset_ids");
    Job {
        id: r.get("id"),
        kind: JobKind::new(kind),
        status: JobStatus::parse(&status).unwrap_or(JobStatus::Failed),
        params_json: r.get("params_json"),
        result_asset_ids: ids_from_json(&ids),
        error: r.get("error"),
        status_line: r.get("status_line"),
        pause_ok: r.get::<i64, _>("pause_ok") != 0,
        created_at: r.get("created_at"),
        started_at: r.get("started_at"),
        finished_at: r.get("finished_at"),
        worker_id: r.get("worker_id"),
        claimed_at: r.get("claimed_at"),
        lease_until: r.get("lease_until"),
        attempts: r.get("attempts"),
        percent: r.get("percent"),
    }
}

fn row_worker(r: &SqliteRow) -> Worker {
    let classes: String = r.get("classes");
    Worker {
        id: r.get("id"),
        name: r.get("name"),
        token_hash: r.get("token_hash"),
        classes: ids_from_json(&classes),
        capacity: r.get("capacity"),
        last_seen: r.get("last_seen"),
        created_at: r.get("created_at"),
        disabled: r.get::<i64, _>("disabled") != 0,
    }
}

/// `?, ?, ?` for an IN list.
fn placeholders(n: usize) -> String {
    std::iter::repeat_n("?", n).collect::<Vec<_>>().join(", ")
}

fn row_character(r: &SqliteRow) -> Character {
    Character {
        id: r.get("id"),
        slug: r.get("slug"),
        name: r.get("name"),
        notes: r.get("notes"),
        look: r.get("look"),
        created_at: r.get("created_at"),
    }
}

/// One call of the speech maker (write or improve): what went in, what came out, what it cost.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PromptHistory {
    pub id: String,
    /// `speech_write`, `speech_improve` or `title`.
    pub kind: String,
    pub lang: String,
    pub input: String,
    pub output: String,
    pub model: String,
    pub usd: f64,
    pub seconds: f64,
    pub created_at: i64,
}

impl Db {
    /// Opens (or creates) the database file, switches on WAL and runs migrations.
    pub async fn open(path: &Path) -> Result<Self> {
        let opts = SqliteConnectOptions::from_str(&format!("sqlite://{}", path.display()))
            .with_context(|| format!("bad db path {}", path.display()))?
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .foreign_keys(true)
            .busy_timeout(std::time::Duration::from_secs(10));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .connect_with(opts)
            .await
            .context("open sqlite")?;
        sqlx::migrate!("./migrations")
            .run(&pool)
            .await
            .context("migrate")?;
        Ok(Self { pool })
    }

    /// An in-memory database for tests.
    pub async fn open_memory() -> Result<Self> {
        let opts = SqliteConnectOptions::from_str("sqlite::memory:")?.foreign_keys(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await?;
        sqlx::migrate!("./migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// Starts a transaction that is going to write (see [`WriteTx`]).
    async fn begin_write(&self) -> Result<WriteTx> {
        Ok(self.pool.begin_with("BEGIN IMMEDIATE").await?)
    }

    // ---- assets ------------------------------------------------------------

    pub async fn insert_asset(
        &self,
        a: &Asset,
        p: &Provenance,
        l: &Licence,
        c: Option<&Consent>,
    ) -> Result<()> {
        let mut tx = self.begin_write().await?;
        sqlx::query(
            "INSERT INTO assets (id, kind, path, blake3, mime, width, height, created_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&a.id)
        .bind(&a.kind)
        .bind(&a.path)
        .bind(&a.blake3)
        .bind(&a.mime)
        .bind(a.width)
        .bind(a.height)
        .bind(a.created_at)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO provenance (asset_id, source_kind, engine, model, prompt, seed, params_json, parent_asset_ids)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&a.id)
        .bind(p.source_kind.as_str())
        .bind(&p.engine)
        .bind(&p.model)
        .bind(&p.prompt)
        .bind(p.seed)
        .bind(&p.params_json)
        .bind(ids_to_json(&p.parent_asset_ids))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO licence (asset_id, text, commercial_ok, note) VALUES (?, ?, ?, ?)",
        )
        .bind(&a.id)
        .bind(&l.text)
        .bind(l.commercial_ok as i64)
        .bind(&l.note)
        .execute(&mut *tx)
        .await?;
        if let Some(c) = c {
            sqlx::query(
                "INSERT INTO consent (asset_id, subject, kind, evidence) VALUES (?, ?, ?, ?)",
            )
            .bind(&a.id)
            .bind(&c.subject)
            .bind(&c.kind)
            .bind(&c.evidence)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn asset(&self, id: &str) -> Result<Option<Asset>> {
        Ok(sqlx::query("SELECT * FROM assets WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_asset(&r)))
    }

    pub async fn asset_by_blake3(&self, hash: &str) -> Result<Option<Asset>> {
        Ok(sqlx::query("SELECT * FROM assets WHERE blake3 = ? LIMIT 1")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_asset(&r)))
    }

    /// Live (not archived) assets, newest first.
    pub async fn assets(&self, limit: i64) -> Result<Vec<Asset>> {
        Ok(sqlx::query(
            "SELECT * FROM assets WHERE archived_at IS NULL ORDER BY created_at DESC, id LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(row_asset)
        .collect())
    }

    /// Archived assets, most recently archived first.
    pub async fn archived_assets(&self, limit: i64) -> Result<Vec<Asset>> {
        Ok(sqlx::query(
            "SELECT * FROM assets WHERE archived_at IS NOT NULL ORDER BY archived_at DESC, id LIMIT ?",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(row_asset)
        .collect())
    }

    /// Hides an asset (`Some(now)`) or brings it back (`None`). Never deletes.
    pub async fn set_archived(&self, id: &str, archived_at: Option<i64>) -> Result<bool> {
        let n = sqlx::query("UPDATE assets SET archived_at = ? WHERE id = ?")
            .bind(archived_at)
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected();
        Ok(n > 0)
    }

    pub async fn provenance(&self, asset_id: &str) -> Result<Option<Provenance>> {
        let r = sqlx::query("SELECT * FROM provenance WHERE asset_id = ?")
            .bind(asset_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.map(|r| {
            let sk: String = r.get("source_kind");
            let parents: String = r.get("parent_asset_ids");
            Provenance {
                asset_id: r.get("asset_id"),
                source_kind: match sk.as_str() {
                    "generated" => SourceKind::Generated,
                    "derived" => SourceKind::Derived,
                    _ => SourceKind::Uploaded,
                },
                engine: r.get("engine"),
                model: r.get("model"),
                prompt: r.get("prompt"),
                seed: r.get("seed"),
                params_json: r.get("params_json"),
                parent_asset_ids: ids_from_json(&parents),
            }
        }))
    }

    pub async fn licence(&self, asset_id: &str) -> Result<Option<Licence>> {
        let r = sqlx::query("SELECT * FROM licence WHERE asset_id = ?")
            .bind(asset_id)
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.map(|r| Licence {
            asset_id: r.get("asset_id"),
            text: r.get("text"),
            commercial_ok: r.get::<i64, _>("commercial_ok") != 0,
            note: r.get("note"),
        }))
    }

    // ---- prompt history (the Live room's speech maker) ---------------------

    pub async fn insert_prompt_history(&self, h: &PromptHistory) -> Result<()> {
        sqlx::query(
            "INSERT INTO prompt_history (id, kind, lang, input, output, model, usd, seconds, created_at) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&h.id)
        .bind(&h.kind)
        .bind(&h.lang)
        .bind(&h.input)
        .bind(&h.output)
        .bind(&h.model)
        .bind(h.usd)
        .bind(h.seconds)
        .bind(h.created_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Newest first.
    pub async fn prompt_history(&self, limit: i64) -> Result<Vec<PromptHistory>> {
        Ok(
            sqlx::query(
                "SELECT * FROM prompt_history ORDER BY created_at DESC, rowid DESC LIMIT ?",
            )
            .bind(limit)
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(|r| PromptHistory {
                id: r.get("id"),
                kind: r.get("kind"),
                lang: r.get("lang"),
                input: r.get("input"),
                output: r.get("output"),
                model: r.get("model"),
                usd: r.get("usd"),
                seconds: r.get("seconds"),
                created_at: r.get("created_at"),
            })
            .collect(),
        )
    }

    // ---- characters --------------------------------------------------------

    pub async fn insert_character(&self, c: &Character) -> Result<()> {
        sqlx::query(
            "INSERT INTO characters (id, slug, name, notes, look, created_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&c.id)
        .bind(&c.slug)
        .bind(&c.name)
        .bind(&c.notes)
        .bind(&c.look)
        .bind(c.created_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn set_character_look(&self, id: &str, look: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE characters SET look = ? WHERE id = ?")
            .bind(look)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn characters(&self) -> Result<Vec<Character>> {
        Ok(sqlx::query("SELECT * FROM characters ORDER BY name")
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(row_character)
            .collect())
    }

    pub async fn character_by_slug(&self, slug: &str) -> Result<Option<Character>> {
        Ok(sqlx::query("SELECT * FROM characters WHERE slug = ?")
            .bind(slug)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_character(&r)))
    }

    pub async fn character(&self, id: &str) -> Result<Option<Character>> {
        Ok(sqlx::query("SELECT * FROM characters WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_character(&r)))
    }

    pub async fn link_character_asset(&self, ca: &CharacterAsset) -> Result<()> {
        sqlx::query(
            "INSERT INTO character_assets (character_id, asset_id, role, step, label, chosen)
             VALUES (?, ?, ?, ?, ?, ?)
             ON CONFLICT(character_id, asset_id) DO UPDATE SET role = excluded.role,
               step = excluded.step, label = excluded.label, chosen = excluded.chosen",
        )
        .bind(&ca.character_id)
        .bind(&ca.asset_id)
        .bind(ca.role.as_str())
        .bind(&ca.step)
        .bind(&ca.label)
        .bind(ca.chosen as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Marks one picture as the choice for its step and label; the other
    /// pictures with the same step and label lose the mark. Returns false
    /// when the picture is not linked to the character.
    pub async fn choose_for_step(&self, character_id: &str, asset_id: &str) -> Result<bool> {
        let mut tx = self.begin_write().await?;
        let Some(row) = sqlx::query(
            "SELECT step, label FROM character_assets WHERE character_id = ? AND asset_id = ?",
        )
        .bind(character_id)
        .bind(asset_id)
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let step: Option<String> = row.get("step");
        let label: Option<String> = row.get("label");
        sqlx::query(
            "UPDATE character_assets SET chosen = 0 WHERE character_id = ? AND step IS ? AND label IS ?",
        )
        .bind(character_id)
        .bind(&step)
        .bind(&label)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE character_assets SET chosen = 1 WHERE character_id = ? AND asset_id = ?",
        )
        .bind(character_id)
        .bind(asset_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Marks one generated picture as the canon face; the previous canon face
    /// goes back to "generated".
    pub async fn set_canon_face(&self, character_id: &str, asset_id: &str) -> Result<bool> {
        let mut tx = self.begin_write().await?;
        let exists =
            sqlx::query("SELECT 1 FROM character_assets WHERE character_id = ? AND asset_id = ?")
                .bind(character_id)
                .bind(asset_id)
                .fetch_optional(&mut *tx)
                .await?
                .is_some();
        if !exists {
            return Ok(false);
        }
        sqlx::query(
            "UPDATE character_assets SET role = 'generated', chosen = 0 WHERE character_id = ? AND role = 'canon_face'",
        )
        .bind(character_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE character_assets SET role = 'canon_face', step = 'face', chosen = 1 WHERE character_id = ? AND asset_id = ?",
        )
        .bind(character_id)
        .bind(asset_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(true)
    }

    /// Live assets of a character with their link (role, step, label, chosen), oldest first.
    pub async fn character_assets(
        &self,
        character_id: &str,
    ) -> Result<Vec<(Asset, CharacterAsset)>> {
        let rows = sqlx::query(
            "SELECT a.*, ca.character_id, ca.asset_id, ca.role, ca.step, ca.label, ca.chosen
             FROM character_assets ca
             JOIN assets a ON a.id = ca.asset_id
             WHERE ca.character_id = ? AND a.archived_at IS NULL ORDER BY a.created_at, a.path",
        )
        .bind(character_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.iter().map(|r| (row_asset(r), row_link(r))).collect())
    }

    /// The character links of an asset.
    pub async fn asset_characters(&self, asset_id: &str) -> Result<Vec<CharacterAsset>> {
        let rows = sqlx::query("SELECT * FROM character_assets WHERE asset_id = ?")
            .bind(asset_id)
            .fetch_all(&self.pool)
            .await?;
        Ok(rows.iter().map(row_link).collect())
    }

    // ---- jobs --------------------------------------------------------------

    pub async fn insert_job(&self, j: &Job) -> Result<()> {
        sqlx::query(
            "INSERT INTO jobs (id, kind, status, params_json, result_asset_ids, error, status_line, pause_ok,
               created_at, started_at, finished_at, worker_id, claimed_at, lease_until, attempts, percent)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&j.id)
        .bind(j.kind.as_str())
        .bind(j.status.as_str())
        .bind(&j.params_json)
        .bind(ids_to_json(&j.result_asset_ids))
        .bind(&j.error)
        .bind(&j.status_line)
        .bind(j.pause_ok as i64)
        .bind(j.created_at)
        .bind(j.started_at)
        .bind(j.finished_at)
        .bind(&j.worker_id)
        .bind(j.claimed_at)
        .bind(j.lease_until)
        .bind(j.attempts)
        .bind(j.percent)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn job(&self, id: &str) -> Result<Option<Job>> {
        Ok(sqlx::query("SELECT * FROM jobs WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_job(&r)))
    }

    pub async fn jobs(&self, limit: i64) -> Result<Vec<Job>> {
        Ok(
            sqlx::query("SELECT * FROM jobs ORDER BY created_at DESC, id LIMIT ?")
                .bind(limit)
                .fetch_all(&self.pool)
                .await?
                .iter()
                .map(row_job)
                .collect(),
        )
    }

    pub async fn jobs_with_status(&self, status: JobStatus) -> Result<Vec<Job>> {
        Ok(
            sqlx::query("SELECT * FROM jobs WHERE status = ? ORDER BY created_at, id")
                .bind(status.as_str())
                .fetch_all(&self.pool)
                .await?
                .iter()
                .map(row_job)
                .collect(),
        )
    }

    pub async fn next_queued_job(&self) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "SELECT * FROM jobs WHERE status = 'queued' ORDER BY created_at, id LIMIT 1",
        )
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    /// The oldest queued job of one of these kinds.
    pub async fn next_queued_of_kinds(&self, kinds: &[&str]) -> Result<Option<Job>> {
        if kinds.is_empty() {
            return Ok(None);
        }
        let sql = format!(
            "SELECT * FROM jobs WHERE status = 'queued' AND kind IN ({}) ORDER BY created_at, id LIMIT 1",
            placeholders(kinds.len())
        );
        let mut q = sqlx::query(&sql);
        for k in kinds {
            q = q.bind(*k);
        }
        Ok(q.fetch_optional(&self.pool).await?.map(|r| row_job(&r)))
    }

    /// Writes the job's own fields back (status, line, error, results, times,
    /// pause_ok, percent). Who holds the job (worker, lease) is changed only by
    /// `claim_job`, the lease calls and `requeue_job`.
    pub async fn update_job(&self, j: &Job) -> Result<()> {
        sqlx::query(
            "UPDATE jobs SET status = ?, result_asset_ids = ?, error = ?, status_line = ?, pause_ok = ?,
               started_at = ?, finished_at = ?, percent = ?
             WHERE id = ?",
        )
        .bind(j.status.as_str())
        .bind(ids_to_json(&j.result_asset_ids))
        .bind(&j.error)
        .bind(&j.status_line)
        .bind(j.pause_ok as i64)
        .bind(j.started_at)
        .bind(j.finished_at)
        .bind(j.percent)
        .bind(&j.id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Changes only the status line. Returns the row, or none when the job is gone.
    pub async fn set_job_line(&self, id: &str, line: &str) -> Result<Option<Job>> {
        Ok(
            sqlx::query("UPDATE jobs SET status_line = ? WHERE id = ? RETURNING *")
                .bind(line)
                .bind(id)
                .fetch_optional(&self.pool)
                .await?
                .map(|r| row_job(&r)),
        )
    }

    // ---- the claim: one worker, one job, atomically ---------------------------

    /// Hands the oldest queued job of one of `kinds` to `worker_id`: it becomes
    /// running with a lease until `lease_until`. One UPDATE statement, so two
    /// workers can never get the same job. None when nothing is waiting.
    pub async fn claim_job(
        &self,
        kinds: &[&str],
        worker_id: &str,
        now: i64,
        lease_until: i64,
        line: &str,
    ) -> Result<Option<Job>> {
        if kinds.is_empty() {
            return Ok(None);
        }
        let sql = format!(
            "UPDATE jobs SET status = 'running', worker_id = ?, claimed_at = ?, lease_until = ?,
               attempts = attempts + 1, started_at = ?, status_line = ?, percent = NULL, error = NULL
             WHERE id = (SELECT id FROM jobs WHERE status = 'queued' AND kind IN ({})
                         ORDER BY created_at, id LIMIT 1)
             RETURNING *",
            placeholders(kinds.len())
        );
        let mut q = sqlx::query(&sql)
            .bind(worker_id)
            .bind(now)
            .bind(lease_until)
            .bind(now)
            .bind(line);
        for k in kinds {
            q = q.bind(*k);
        }
        Ok(q.fetch_optional(&self.pool).await?.map(|r| row_job(&r)))
    }

    /// The running jobs of one worker, oldest first.
    pub async fn running_jobs_of(&self, worker_id: &str) -> Result<Vec<Job>> {
        Ok(sqlx::query(
            "SELECT * FROM jobs WHERE status = 'running' AND worker_id = ? ORDER BY claimed_at, id",
        )
        .bind(worker_id)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(row_job)
        .collect())
    }

    /// A heartbeat: every running job of the worker keeps its lease until `until`.
    pub async fn extend_leases(&self, worker_id: &str, until: i64) -> Result<u64> {
        Ok(sqlx::query(
            "UPDATE jobs SET lease_until = ? WHERE status = 'running' AND worker_id = ?",
        )
        .bind(until)
        .bind(worker_id)
        .execute(&self.pool)
        .await?
        .rows_affected())
    }

    /// Running jobs whose lease ran out, except those of `except_worker`
    /// (the built-in worker lives inside the server and needs no lease).
    pub async fn expired_running_jobs(&self, now: i64, except_worker: &str) -> Result<Vec<Job>> {
        Ok(sqlx::query(
            "SELECT * FROM jobs WHERE status = 'running' AND lease_until IS NOT NULL AND lease_until < ?
               AND (worker_id IS NULL OR worker_id != ?) ORDER BY claimed_at, id",
        )
        .bind(now)
        .bind(except_worker)
        .fetch_all(&self.pool)
        .await?
        .iter()
        .map(row_job)
        .collect())
    }

    /// A running job goes back in line (nobody holds it). False when it is not running any more.
    pub async fn requeue_job(
        &self,
        id: &str,
        line: &str,
        error: Option<&str>,
    ) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "UPDATE jobs SET status = 'queued', worker_id = NULL, claimed_at = NULL, lease_until = NULL,
               percent = NULL, status_line = ?, error = COALESCE(?, error)
             WHERE id = ? AND status = 'running' RETURNING *",
        )
        .bind(line)
        .bind(error)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    /// Like `requeue_job`, but the try does not count: the job was taken away
    /// from its worker (a game needs the card), it did not fail. The claim
    /// added one to `attempts`; this takes it off again, so a later real
    /// failure still has all its tries. False (None) when the job is not running.
    pub async fn requeue_job_uncounted(&self, id: &str, line: &str) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "UPDATE jobs SET status = 'queued', worker_id = NULL, claimed_at = NULL, lease_until = NULL,
               percent = NULL, status_line = ?, attempts = MAX(attempts - 1, 0)
             WHERE id = ? AND status = 'running' RETURNING *",
        )
        .bind(line)
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    /// Progress from the worker that holds the job; extends its lease. None when
    /// the job is not running under this worker (cancelled, requeued, done).
    pub async fn set_progress(
        &self,
        id: &str,
        worker_id: &str,
        percent: Option<i64>,
        line: Option<&str>,
        lease_until: i64,
    ) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "UPDATE jobs SET percent = COALESCE(?, percent), status_line = COALESCE(?, status_line), lease_until = ?
             WHERE id = ? AND status = 'running' AND worker_id = ? RETURNING *",
        )
        .bind(percent)
        .bind(line)
        .bind(lease_until)
        .bind(id)
        .bind(worker_id)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    /// The job is done, with these results. None when it was not running under this worker.
    pub async fn finish_job(
        &self,
        id: &str,
        worker_id: &str,
        result_asset_ids: &[String],
        line: &str,
        finished_at: i64,
    ) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "UPDATE jobs SET status = 'done', result_asset_ids = ?, status_line = ?, finished_at = ?,
               percent = 100, error = NULL
             WHERE id = ? AND status = 'running' AND worker_id = ? RETURNING *",
        )
        .bind(ids_to_json(result_asset_ids))
        .bind(line)
        .bind(finished_at)
        .bind(id)
        .bind(worker_id)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    /// The job failed for good. None when it was not running under this worker.
    pub async fn fail_job(
        &self,
        id: &str,
        worker_id: &str,
        error: &str,
        line: &str,
        finished_at: i64,
    ) -> Result<Option<Job>> {
        Ok(sqlx::query(
            "UPDATE jobs SET status = 'failed', error = ?, status_line = ?, finished_at = ?
             WHERE id = ? AND status = 'running' AND worker_id = ? RETURNING *",
        )
        .bind(error)
        .bind(line)
        .bind(finished_at)
        .bind(id)
        .bind(worker_id)
        .fetch_optional(&self.pool)
        .await?
        .map(|r| row_job(&r)))
    }

    // ---- workers -----------------------------------------------------------

    pub async fn insert_worker(&self, w: &Worker) -> Result<()> {
        sqlx::query(
            "INSERT INTO workers (id, name, token_hash, classes, capacity, last_seen, created_at, disabled)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&w.id)
        .bind(&w.name)
        .bind(&w.token_hash)
        .bind(ids_to_json(&w.classes))
        .bind(w.capacity)
        .bind(w.last_seen)
        .bind(w.created_at)
        .bind(w.disabled as i64)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn worker(&self, id: &str) -> Result<Option<Worker>> {
        Ok(sqlx::query("SELECT * FROM workers WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_worker(&r)))
    }

    pub async fn worker_by_token_hash(&self, hash: &str) -> Result<Option<Worker>> {
        Ok(sqlx::query("SELECT * FROM workers WHERE token_hash = ?")
            .bind(hash)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| row_worker(&r)))
    }

    pub async fn workers(&self) -> Result<Vec<Worker>> {
        Ok(sqlx::query("SELECT * FROM workers ORDER BY created_at, id")
            .fetch_all(&self.pool)
            .await?
            .iter()
            .map(row_worker)
            .collect())
    }

    /// A worker registered: what it serves and how much, and that it is alive.
    pub async fn register_worker(
        &self,
        id: &str,
        classes: &[String],
        capacity: i64,
        now: i64,
    ) -> Result<()> {
        sqlx::query("UPDATE workers SET classes = ?, capacity = ?, last_seen = ? WHERE id = ?")
            .bind(ids_to_json(classes))
            .bind(capacity)
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn worker_seen(&self, id: &str, now: i64) -> Result<()> {
        sqlx::query("UPDATE workers SET last_seen = ? WHERE id = ?")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Revokes the worker's token. False when there is no such worker.
    pub async fn disable_worker(&self, id: &str) -> Result<bool> {
        Ok(sqlx::query("UPDATE workers SET disabled = 1 WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?
            .rows_affected()
            > 0)
    }

    // ---- gpu lease ---------------------------------------------------------

    pub async fn lease(&self) -> Result<Option<GpuLease>> {
        let r = sqlx::query("SELECT * FROM gpu_lease WHERE one = 1")
            .fetch_optional(&self.pool)
            .await?;
        Ok(r.map(|r| GpuLease {
            holder: r.get("holder"),
            job_id: r.get("job_id"),
            since: r.get("since"),
            expires_at: r.get("expires_at"),
            heretic_was_running: r.get::<i64, _>("heretic_was_running") != 0,
            engine: CardEngine::parse(&r.get::<String, _>("engine")).unwrap_or_default(),
        }))
    }

    pub async fn set_lease(&self, l: &GpuLease) -> Result<()> {
        sqlx::query(
            "INSERT INTO gpu_lease (one, holder, job_id, since, expires_at, heretic_was_running, engine)
             VALUES (1, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(one) DO UPDATE SET holder = excluded.holder, job_id = excluded.job_id,
               since = excluded.since, expires_at = excluded.expires_at,
               heretic_was_running = excluded.heretic_was_running, engine = excluded.engine",
        )
        .bind(&l.holder)
        .bind(&l.job_id)
        .bind(l.since)
        .bind(l.expires_at)
        .bind(l.heretic_was_running as i64)
        .bind(l.engine.as_str())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn clear_lease(&self) -> Result<()> {
        sqlx::query("DELETE FROM gpu_lease")
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- sessions ----------------------------------------------------------

    pub async fn insert_session(&self, id: &str, created_at: i64, expires_at: i64) -> Result<()> {
        sqlx::query("INSERT INTO sessions (id, created_at, expires_at) VALUES (?, ?, ?)")
            .bind(id)
            .bind(created_at)
            .bind(expires_at)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// True when the session exists and has not run out.
    pub async fn session_valid(&self, id: &str, now: i64) -> Result<bool> {
        Ok(
            sqlx::query("SELECT 1 FROM sessions WHERE id = ? AND expires_at > ?")
                .bind(id)
                .bind(now)
                .fetch_optional(&self.pool)
                .await?
                .is_some(),
        )
    }

    pub async fn delete_session(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn purge_sessions(&self, now: i64) -> Result<()> {
        sqlx::query("DELETE FROM sessions WHERE expires_at <= ?")
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- settings ----------------------------------------------------------

    pub async fn setting(&self, key: &str) -> Result<Option<String>> {
        Ok(sqlx::query("SELECT value FROM settings WHERE key = ?")
            .bind(key)
            .fetch_optional(&self.pool)
            .await?
            .map(|r| r.get("value")))
    }

    pub async fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES (?, ?)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )
        .bind(key)
        .bind(value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The cause of the flaky API tests, shown on purpose: a deferred
    /// transaction that reads first fails at once when another connection
    /// writes before its own write. `begin_write` waits its turn instead.
    #[tokio::test]
    async fn write_transactions_wait_instead_of_failing() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("t.db")).await.unwrap();
        db.set_setting("k", "1").await.unwrap();

        // the pitfall: plain BEGIN, read, someone else commits, then our write
        let mut tx = db.pool.begin().await.unwrap();
        sqlx::query("SELECT value FROM settings WHERE key = 'k'")
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
        db.set_setting("k", "2").await.unwrap();
        let err = sqlx::query("UPDATE settings SET value = '3' WHERE key = 'k'")
            .execute(&mut *tx)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("locked"), "{err}");
        drop(tx);

        // the fix: BEGIN IMMEDIATE; the other writer waits for us and lands after us
        let mut tx = db.begin_write().await.unwrap();
        sqlx::query("SELECT value FROM settings WHERE key = 'k'")
            .fetch_optional(&mut *tx)
            .await
            .unwrap();
        let db2 = db.clone();
        let other = tokio::spawn(async move { db2.set_setting("k", "other").await });
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!other.is_finished(), "the other writer must wait for us");
        sqlx::query("UPDATE settings SET value = '3' WHERE key = 'k'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        other.await.unwrap().unwrap();
        assert_eq!(db.setting("k").await.unwrap().as_deref(), Some("other"));
    }

    #[tokio::test]
    async fn step_choices_are_one_per_label() {
        let db = Db::open_memory().await.unwrap();
        for id in ["f1", "f2", "s1"] {
            db.insert_asset(&asset(id), &uploaded(id), &licence(id), None)
                .await
                .unwrap();
        }
        db.insert_character(&Character {
            id: "c".into(),
            slug: "x".into(),
            name: "X".into(),
            notes: None,
            look: None,
            created_at: 1,
        })
        .await
        .unwrap();
        for (id, label) in [("f1", "front"), ("f2", "front"), ("s1", "side")] {
            let mut l = CharacterAsset::new("c", id, CharacterAssetRole::Generated);
            l.step = Some("body".into());
            l.label = Some(label.into());
            db.link_character_asset(&l).await.unwrap();
        }
        assert!(db.choose_for_step("c", "f1").await.unwrap());
        assert!(db.choose_for_step("c", "s1").await.unwrap());
        assert!(db.choose_for_step("c", "f2").await.unwrap());
        assert!(!db.choose_for_step("c", "zzz").await.unwrap());
        let chosen: Vec<String> = db
            .character_assets("c")
            .await
            .unwrap()
            .into_iter()
            .filter(|(_, l)| l.chosen)
            .map(|(a, _)| a.id)
            .collect();
        assert_eq!(chosen, vec!["f2".to_string(), "s1".to_string()]);
        let links = db.asset_characters("f2").await.unwrap();
        assert_eq!(links[0].label.as_deref(), Some("front"));
    }

    fn asset(id: &str) -> Asset {
        Asset {
            id: id.into(),
            kind: "image".into(),
            path: format!("assets/{id}.png"),
            blake3: format!("hash-{id}"),
            mime: "image/png".into(),
            width: Some(10),
            height: Some(10),
            created_at: 1,
            archived_at: None,
        }
    }

    fn uploaded(id: &str) -> Provenance {
        Provenance {
            asset_id: id.into(),
            source_kind: SourceKind::Uploaded,
            engine: None,
            model: None,
            prompt: None,
            seed: None,
            params_json: None,
            parent_asset_ids: vec![],
        }
    }

    fn licence(id: &str) -> Licence {
        Licence {
            asset_id: id.into(),
            text: "test".into(),
            commercial_ok: false,
            note: None,
        }
    }

    #[tokio::test]
    async fn assets_characters_and_canon_face() {
        let db = Db::open_memory().await.unwrap();
        db.insert_asset(&asset("a1"), &uploaded("a1"), &licence("a1"), None)
            .await
            .unwrap();
        db.insert_asset(&asset("a2"), &uploaded("a2"), &licence("a2"), None)
            .await
            .unwrap();
        let c = Character {
            id: "c1".into(),
            slug: "g0ter".into(),
            name: "G0ter".into(),
            notes: None,
            look: None,
            created_at: 1,
        };
        db.insert_character(&c).await.unwrap();
        for (a, role) in [
            ("a1", CharacterAssetRole::Reference),
            ("a2", CharacterAssetRole::Generated),
        ] {
            db.link_character_asset(&CharacterAsset::new("c1", a, role))
                .await
                .unwrap();
        }
        assert_eq!(
            db.character_by_slug("g0ter").await.unwrap().unwrap().name,
            "G0ter"
        );
        assert!(db.set_canon_face("c1", "a2").await.unwrap());
        assert!(!db.set_canon_face("c1", "nope").await.unwrap());
        let list = db.character_assets("c1").await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].1.role, CharacterAssetRole::CanonFace);
        assert!(list[1].1.chosen);
        assert_eq!(list[1].1.step.as_deref(), Some("face"));

        // look notes
        db.set_character_look("c1", Some("masked guard"))
            .await
            .unwrap();
        assert_eq!(
            db.character("c1").await.unwrap().unwrap().look.as_deref(),
            Some("masked guard")
        );

        // archive hides, restore brings back, nothing is deleted
        assert!(db.set_archived("a1", Some(50)).await.unwrap());
        assert_eq!(db.assets(10).await.unwrap().len(), 1);
        assert_eq!(db.archived_assets(10).await.unwrap()[0].id, "a1");
        assert_eq!(db.character_assets("c1").await.unwrap().len(), 1);
        assert!(db.set_archived("a1", None).await.unwrap());
        assert_eq!(db.assets(10).await.unwrap().len(), 2);
        assert!(!db.set_archived("nope", None).await.unwrap());
        assert_eq!(
            db.asset_by_blake3("hash-a1").await.unwrap().unwrap().id,
            "a1"
        );
        assert_eq!(db.licence("a1").await.unwrap().unwrap().text, "test");
        assert_eq!(
            db.provenance("a2").await.unwrap().unwrap().source_kind,
            SourceKind::Uploaded
        );
    }

    #[tokio::test]
    async fn jobs_lease_sessions_settings() {
        let db = Db::open_memory().await.unwrap();
        let mut j = Job::new("j1".into(), JobKind::from("text2img"), "{}".into(), 5);
        db.insert_job(&j).await.unwrap();
        assert_eq!(db.next_queued_job().await.unwrap().unwrap().id, "j1");
        j.status = JobStatus::Done;
        j.result_asset_ids = vec!["a1".into()];
        j.finished_at = Some(9);
        db.update_job(&j).await.unwrap();
        let back = db.job("j1").await.unwrap().unwrap();
        assert_eq!(back, j);
        assert!(db.next_queued_job().await.unwrap().is_none());

        assert!(db.lease().await.unwrap().is_none());
        let l = GpuLease {
            holder: "artlab".into(),
            job_id: Some("j1".into()),
            since: 1,
            expires_at: 100,
            heretic_was_running: true,
            engine: CardEngine::Voicelab,
        };
        db.set_lease(&l).await.unwrap();
        db.set_lease(&l).await.unwrap(); // upsert, still one row
        assert_eq!(db.lease().await.unwrap().unwrap(), l);
        db.clear_lease().await.unwrap();
        assert!(db.lease().await.unwrap().is_none());

        db.insert_session("s1", 1, 100).await.unwrap();
        assert!(db.session_valid("s1", 50).await.unwrap());
        assert!(!db.session_valid("s1", 100).await.unwrap());
        db.purge_sessions(100).await.unwrap();
        assert!(!db.session_valid("s1", 50).await.unwrap());

        assert!(db.setting("always_allow_pause").await.unwrap().is_none());
        db.set_setting("always_allow_pause", "1").await.unwrap();
        db.set_setting("always_allow_pause", "0").await.unwrap();
        assert_eq!(
            db.setting("always_allow_pause").await.unwrap().as_deref(),
            Some("0")
        );
    }

    /// A lease row written before the engine column existed means ComfyUI.
    #[tokio::test]
    async fn an_old_lease_row_means_comfyui() {
        let db = Db::open_memory().await.unwrap();
        sqlx::query(
            "INSERT INTO gpu_lease (one, holder, since, expires_at, heretic_was_running) VALUES (1, 'artlab', 1, 100, 1)",
        )
        .execute(&db.pool)
        .await
        .unwrap();
        let l = db.lease().await.unwrap().unwrap();
        assert_eq!(l.engine, CardEngine::Comfyui);
        assert!(l.heretic_was_running);
        let v = GpuLease {
            engine: CardEngine::Voicelab,
            ..l
        };
        db.set_lease(&v).await.unwrap();
        assert_eq!(
            db.lease().await.unwrap().unwrap().engine,
            CardEngine::Voicelab
        );
    }

    /// Rows written before M3 keep their kind strings, known or not.
    #[tokio::test]
    async fn old_job_rows_keep_their_kind_strings() {
        let db = Db::open_memory().await.unwrap();
        for (id, kind) in [
            ("a", "face_closeup"),
            ("b", "remove_bg"),
            ("c", "something_old"),
        ] {
            sqlx::query(
                "INSERT INTO jobs (id, kind, status, params_json, created_at) VALUES (?, ?, 'done', '{}', 1)",
            )
            .bind(id)
            .bind(kind)
            .execute(&db.pool)
            .await
            .unwrap();
        }
        assert_eq!(db.job("a").await.unwrap().unwrap().kind, "face_closeup");
        assert_eq!(db.job("b").await.unwrap().unwrap().kind, "remove_bg");
        let c = db.job("c").await.unwrap().unwrap();
        assert_eq!(c.kind.as_str(), "something_old");
        assert_eq!(c.attempts, 0);
        assert_eq!(c.worker_id, None);
        assert_eq!(db.jobs(10).await.unwrap().len(), 3);
    }

    fn queued(id: &str, kind: &str, created_at: i64) -> Job {
        Job::new(id.into(), JobKind::from(kind), "{}".into(), created_at)
    }

    #[tokio::test]
    async fn claim_is_first_come_and_by_kind() {
        let db = Db::open_memory().await.unwrap();
        db.insert_job(&queued("j1", "text2img", 1)).await.unwrap();
        db.insert_job(&queued("j2", "remove_bg", 2)).await.unwrap();
        db.insert_job(&queued("j3", "text2img", 3)).await.unwrap();
        assert!(db
            .claim_job(&[], "w", 10, 100, "x")
            .await
            .unwrap()
            .is_none());
        assert!(db
            .claim_job(&["song"], "w", 10, 100, "x")
            .await
            .unwrap()
            .is_none());
        let j = db
            .claim_job(&["text2img"], "w", 10, 100, "Taken")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(j.id, "j1");
        assert_eq!(j.status, JobStatus::Running);
        assert_eq!(j.worker_id.as_deref(), Some("w"));
        assert_eq!(j.claimed_at, Some(10));
        assert_eq!(j.started_at, Some(10));
        assert_eq!(j.lease_until, Some(100));
        assert_eq!(j.attempts, 1);
        assert_eq!(j.status_line, "Taken");
        assert_eq!(
            db.next_queued_of_kinds(&["text2img", "remove_bg"])
                .await
                .unwrap()
                .unwrap()
                .id,
            "j2"
        );
        let j = db
            .claim_job(&["text2img", "remove_bg"], "w", 11, 101, "Taken")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(j.id, "j2");
        assert_eq!(db.running_jobs_of("w").await.unwrap().len(), 2);
        assert_eq!(db.extend_leases("w", 500).await.unwrap(), 2);
        assert_eq!(db.job("j1").await.unwrap().unwrap().lease_until, Some(500));
    }

    /// Two claimers on a real file, many times: no job is ever handed out twice.
    #[tokio::test(flavor = "multi_thread", worker_threads = 3)]
    async fn claim_is_atomic_across_connections() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("claims.db")).await.unwrap();
        for i in 0..30 {
            db.insert_job(&queued(&format!("j{i:02}"), "text2img", 1))
                .await
                .unwrap();
        }
        let mut tasks = Vec::new();
        for w in ["a", "b", "c"] {
            let db = db.clone();
            tasks.push(tokio::spawn(async move {
                let mut got = Vec::new();
                while let Some(j) = db.claim_job(&["text2img"], w, 1, 100, "t").await.unwrap() {
                    got.push(j.id);
                }
                got
            }));
        }
        let mut all = Vec::new();
        for t in tasks {
            all.extend(t.await.unwrap());
        }
        all.sort();
        let expect: Vec<String> = (0..30).map(|i| format!("j{i:02}")).collect();
        assert_eq!(all, expect, "every job claimed exactly once");
        assert!(db.next_queued_job().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn leases_run_out_and_jobs_go_back_in_line() {
        let db = Db::open_memory().await.unwrap();
        db.insert_job(&queued("j1", "text2img", 1)).await.unwrap();
        db.insert_job(&queued("j2", "remove_bg", 1)).await.unwrap();
        db.claim_job(&["text2img"], "w", 10, 20, "t")
            .await
            .unwrap()
            .unwrap();
        db.claim_job(&["remove_bg"], "builtin", 10, 20, "t")
            .await
            .unwrap()
            .unwrap();
        assert!(db
            .expired_running_jobs(19, "builtin")
            .await
            .unwrap()
            .is_empty());
        let late = db.expired_running_jobs(21, "builtin").await.unwrap();
        assert_eq!(late.len(), 1, "the built-in worker has no lease");
        assert_eq!(late[0].id, "j1");
        let back = db
            .requeue_job("j1", "Back in line", Some("worker gone"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(back.error.as_deref(), Some("worker gone"));
        assert_eq!(back.status, JobStatus::Queued);
        assert_eq!(back.worker_id, None);
        assert_eq!(back.lease_until, None);
        assert_eq!(back.attempts, 1);
        assert!(db.requeue_job("j1", "again", None).await.unwrap().is_none());
        let again = db
            .claim_job(&["text2img"], "w2", 30, 40, "t")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(again.id, "j1");
        assert_eq!(again.attempts, 2);
    }

    #[tokio::test]
    async fn an_uncounted_requeue_gives_the_try_back() {
        let db = Db::open_memory().await.unwrap();
        db.insert_job(&queued("j1", "text2img", 1)).await.unwrap();
        let first = db
            .claim_job(&["text2img"], "w", 10, 20, "t")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.attempts, 1);
        db.set_progress("j1", "w", Some(40), None, 20)
            .await
            .unwrap();
        let back = db
            .requeue_job_uncounted("j1", "Paused for the game")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(back.status, JobStatus::Queued);
        assert_eq!(back.attempts, 0, "the game did not use up a try");
        assert_eq!(back.status_line, "Paused for the game");
        assert_eq!(back.error, None);
        assert_eq!(
            (back.worker_id, back.lease_until, back.percent),
            (None, None, None)
        );
        // not running any more: nothing to do (and no going below 0)
        assert!(db.requeue_job_uncounted("j1", "x").await.unwrap().is_none());
        let again = db
            .claim_job(&["text2img"], "w", 30, 40, "t")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(again.attempts, 1, "a second run is the first try");
        // a real failure back in line still counts
        let failed = db
            .requeue_job("j1", "Back in line", Some("boom"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed.attempts, 1);
    }

    #[tokio::test]
    async fn progress_finish_and_fail_need_the_right_worker() {
        let db = Db::open_memory().await.unwrap();
        db.insert_job(&queued("j1", "text2img", 1)).await.unwrap();
        assert!(db
            .set_progress("j1", "w", Some(10), None, 99)
            .await
            .unwrap()
            .is_none());
        db.claim_job(&["text2img"], "w", 10, 20, "t")
            .await
            .unwrap()
            .unwrap();
        assert!(db
            .set_progress("j1", "someone-else", Some(10), None, 99)
            .await
            .unwrap()
            .is_none());
        let j = db
            .set_progress("j1", "w", Some(40), Some("Step 4 of 10"), 99)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(j.percent, Some(40));
        assert_eq!(j.status_line, "Step 4 of 10");
        assert_eq!(j.lease_until, Some(99));
        let j = db
            .set_progress("j1", "w", None, None, 120)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(j.percent, Some(40), "no percent given keeps the old one");
        assert_eq!(j.status_line, "Step 4 of 10");
        assert!(db
            .finish_job("j1", "other", &["a".into()], "Done", 50)
            .await
            .unwrap()
            .is_none());
        let done = db
            .finish_job("j1", "w", &["a".into()], "Done in 3 s", 50)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(done.status, JobStatus::Done);
        assert_eq!(done.result_asset_ids, vec!["a".to_string()]);
        assert_eq!(done.percent, Some(100));
        assert!(db
            .fail_job("j1", "w", "late", "Failed", 60)
            .await
            .unwrap()
            .is_none());

        db.insert_job(&queued("j2", "text2img", 2)).await.unwrap();
        db.claim_job(&["text2img"], "w", 10, 20, "t")
            .await
            .unwrap()
            .unwrap();
        let failed = db
            .fail_job("j2", "w", "boom", "Failed: boom", 61)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(failed.status, JobStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("boom"));
        assert_eq!(failed.finished_at, Some(61));
    }

    #[tokio::test]
    async fn workers_tokens_and_revocation() {
        let db = Db::open_memory().await.unwrap();
        let w = Worker {
            id: "comfy-1".into(),
            name: "ComfyUI".into(),
            token_hash: "hash-1".into(),
            classes: vec![],
            capacity: 1,
            last_seen: None,
            created_at: 1,
            disabled: false,
        };
        db.insert_worker(&w).await.unwrap();
        assert!(db.insert_worker(&w).await.is_err(), "ids are unique");
        assert_eq!(
            db.worker_by_token_hash("hash-1").await.unwrap(),
            Some(w.clone())
        );
        assert!(db.worker_by_token_hash("hash-2").await.unwrap().is_none());
        db.register_worker("comfy-1", &["comfyui".into(), "tools".into()], 2, 5)
            .await
            .unwrap();
        let w2 = db.worker("comfy-1").await.unwrap().unwrap();
        assert_eq!(w2.classes, vec!["comfyui".to_string(), "tools".to_string()]);
        assert_eq!(w2.capacity, 2);
        assert_eq!(w2.last_seen, Some(5));
        db.worker_seen("comfy-1", 9).await.unwrap();
        assert_eq!(db.workers().await.unwrap()[0].last_seen, Some(9));
        assert!(db.disable_worker("comfy-1").await.unwrap());
        assert!(!db.disable_worker("nope").await.unwrap());
        assert!(
            db.worker_by_token_hash("hash-1")
                .await
                .unwrap()
                .unwrap()
                .disabled
        );
        let json = serde_json::to_value(&w2).unwrap();
        assert!(
            json.get("token_hash").is_none(),
            "the hash never leaves the server"
        );
    }

    #[tokio::test]
    async fn prompt_history_round_trips_newest_first() {
        let db = Db::open_memory().await.unwrap();
        let h = |id: &str, at| PromptHistory {
            id: id.into(),
            kind: "speech_write".into(),
            lang: "en".into(),
            input: "idea".into(),
            output: "speech".into(),
            model: "m".into(),
            usd: 0.00045,
            seconds: 1.5,
            created_at: at,
        };
        db.insert_prompt_history(&h("a", 1)).await.unwrap();
        db.insert_prompt_history(&h("b", 2)).await.unwrap();
        let got = db.prompt_history(10).await.unwrap();
        assert_eq!(got, [h("b", 2), h("a", 1)]);
        assert_eq!(db.prompt_history(1).await.unwrap().len(), 1);
        // the speeches table of the same migration exists
        sqlx::query("SELECT count(*) FROM speeches")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    }
}
