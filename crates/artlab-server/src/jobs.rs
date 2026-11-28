//! Jobs: submit, approve, cancel, and the worker side (claim, heartbeat,
//! progress, result, fail). The HTTP worker routes (`workers_api.rs`) and the
//! built-in worker (`builtin.rs`) call the same functions here; the scheduler
//! (`scheduler.rs`) moves jobs between queued, waiting_ok and running around them.

use crate::assets::{sniff_mime, LICENCE_GENERATED};
use crate::state::Shared;
use anyhow::{anyhow, Result};
use artlab_core::{
    now, workflow, CharacterAsset, CharacterAssetRole, Job, JobEvent, JobKind, JobKindDef,
    JobStatus, Licence, Provenance, SourceKind,
};
use serde_json::{Map, Value};
use std::sync::atomic::Ordering;

/// The worker that lives inside the server (ComfyUI through the adapter, rembg
/// through the helper). It has no token and no lease: if the server dies, its
/// jobs die with it and a restart marks them failed.
pub const BUILTIN_WORKER: &str = "builtin";

/// Job parameters as stored in `params_json` for the six built-in kinds.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct JobParams {
    pub template: String,
    pub prompt: String,
    pub negative: Option<String>,
    pub seed: Option<u64>,
    pub steps: Option<u32>,
    pub cfg: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Reference asset ids (klein), or the one input picture of an edit tool.
    pub refs: Vec<String>,
    pub character_id: Option<String>,
    /// Builder step the result belongs to: face | body | pose.
    pub step: Option<String>,
    /// front | side | back | standing | walking | action | sitting, or a Make preset name.
    pub label: Option<String>,
    /// Extra template parameters (upscale_model, ...).
    pub extra: Map<String, Value>,
}

impl Default for JobParams {
    fn default() -> Self {
        Self {
            template: "sdxl-text2img".into(),
            prompt: String::new(),
            negative: None,
            seed: None,
            steps: None,
            cfg: None,
            width: None,
            height: None,
            refs: vec![],
            character_id: None,
            step: None,
            label: None,
            extra: Map::new(),
        }
    }
}

pub fn random_seed() -> u64 {
    // keep it below 2^53 so the page can show it exactly
    rand::random::<u64>() % (1u64 << 53)
}

/// Why a worker call was refused.
#[derive(Debug, thiserror::Error)]
pub enum JobError {
    #[error("No such job.")]
    NotFound,
    #[error("This job is not running under this worker any more: it is {}.", .0.as_str())]
    NotHeld(JobStatus),
    #[error("{0}")]
    Bad(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

/// One result file from a worker.
#[derive(Debug, Clone)]
pub struct ResultFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// What the worker says about its result.
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct ResultMeta {
    /// The engine that made it ("comfyui", "rembg", "voice-lab"); the worker id when empty.
    pub engine: Option<String>,
    /// The model file or name.
    pub model: Option<String>,
    /// A note for the licence row (template name, weights).
    pub note: Option<String>,
}

// ---- submit, approve, cancel ---------------------------------------------------

/// A job of one of the built-in kinds with typed parameters.
pub async fn submit(state: &Shared, kind: &str, mut params: JobParams) -> Result<Job> {
    if params.seed.is_none() {
        params.seed = Some(random_seed());
    }
    submit_value(state, kind, serde_json::to_value(&params)?).await
}

/// Any kind from the registry, parameters as JSON. Unknown kinds and missing or
/// wrongly typed parameters are refused with a clear text.
pub async fn submit_value(state: &Shared, kind: &str, mut params: Value) -> Result<Job> {
    let def = state
        .kinds
        .check_params(kind, &params)
        .map_err(|e| anyhow!("{e}"))?;
    if def.params.contains_key("seed") {
        if let Some(obj) = params.as_object_mut() {
            if obj.get("seed").is_none_or(Value::is_null) {
                obj.insert("seed".into(), Value::from(random_seed()));
            }
        }
    }
    let job = Job::new(
        uuid::Uuid::new_v4().to_string(),
        JobKind::new(kind),
        serde_json::to_string(&params)?,
        now(),
    );
    state.db.insert_job(&job).await?;
    state.emit(JobEvent::Job(job.clone()));
    state.touch_activity();
    state.poke();
    Ok(job)
}

/// The user pressed "Pause Heretic for this job".
pub async fn approve(state: &Shared, id: &str) -> Result<Option<Job>> {
    let Some(mut job) = state.db.job(id).await? else {
        return Ok(None);
    };
    if job.status != JobStatus::WaitingOk {
        return Err(anyhow!("this job is not waiting for an OK"));
    }
    job.pause_ok = true;
    move_to(
        state,
        &mut job,
        JobStatus::Queued,
        "OK given, waiting in line",
    )
    .await?;
    state.wake.notify_one();
    Ok(Some(job))
}

pub async fn cancel(state: &Shared, id: &str) -> Result<Option<Job>> {
    let Some(mut job) = state.db.job(id).await? else {
        return Ok(None);
    };
    match job.status {
        JobStatus::Queued | JobStatus::WaitingOk => {
            job.finished_at = Some(now());
            move_to(
                state,
                &mut job,
                JobStatus::Cancelled,
                "Cancelled before it started",
            )
            .await?;
        }
        JobStatus::Running => {
            // the built-in worker is told through the engine; an HTTP worker hears
            // it from its next progress or heartbeat answer
            if job.worker_id.as_deref() == Some(BUILTIN_WORKER)
                && job.kind != artlab_core::kinds::REMOVE_BG
            {
                if let Err(e) = state.image.interrupt().await {
                    tracing::warn!("interrupt failed: {e}");
                }
            }
            job.finished_at = Some(now());
            move_to(
                state,
                &mut job,
                JobStatus::Cancelled,
                "Cancelled while running",
            )
            .await?;
        }
        _ => return Err(anyhow!("this job is already finished")),
    }
    state.poke();
    Ok(Some(job))
}

/// Moves a job the server itself holds (queued, waiting) to another state.
pub(crate) async fn move_to(
    state: &Shared,
    job: &mut Job,
    next: JobStatus,
    line: &str,
) -> Result<()> {
    if job.status != next && !job.status.can_move_to(next) {
        return Err(anyhow!(
            "a job cannot go from {} to {}",
            job.status.as_str(),
            next.as_str()
        ));
    }
    job.status = next;
    job.status_line = line.to_string();
    state.db.update_job(job).await?;
    state.emit(JobEvent::Job(job.clone()));
    Ok(())
}

/// A new status line for a job (the card gate talking while a job waits).
pub(crate) async fn set_line(state: &Shared, job_id: &str, line: &str) {
    match state.db.set_job_line(job_id, line).await {
        Ok(Some(job)) => state.emit(JobEvent::Job(job)),
        Ok(None) => {}
        Err(e) => tracing::warn!("status line not saved: {e}"),
    }
}

/// On server start: jobs the built-in worker was running are failed (they died
/// with the server). Jobs of HTTP workers stay; their lease decides.
pub async fn recover(state: &Shared) -> Result<()> {
    for mut job in state.db.jobs_with_status(JobStatus::Running).await? {
        let external = job
            .worker_id
            .as_deref()
            .is_some_and(|w| w != BUILTIN_WORKER);
        if external {
            continue;
        }
        job.error = Some("The server was restarted while this job ran.".into());
        job.finished_at = Some(now());
        move_to(
            state,
            &mut job,
            JobStatus::Failed,
            "Stopped by a server restart. Start it again if you still want it.",
        )
        .await?;
    }
    Ok(())
}

// ---- the worker side -------------------------------------------------------------

/// Hands the next job the worker may take to it, or none. Card jobs are only
/// handed out while the card gate is open for the engine of their kind (and no
/// hand-over to the other engine is waiting); a worker at its capacity gets none.
pub async fn claim(
    state: &Shared,
    worker_id: &str,
    classes: &[String],
    capacity: i64,
    line: &str,
) -> Result<Option<Job>> {
    if capacity > 0 && state.db.running_jobs_of(worker_id).await?.len() as i64 >= capacity {
        return Ok(None);
    }
    let card_engine = if state.handover_pending.load(Ordering::SeqCst) {
        None
    } else {
        state.gate.open_engine().await
    };
    let kinds: Vec<&str> = state
        .kinds
        .for_classes(classes)
        .into_iter()
        .filter(|k| !k.needs_card || (card_engine.is_some() && k.engine == card_engine))
        .map(|k| k.id.as_str())
        .collect();
    if kinds.is_empty() {
        return Ok(None);
    }
    let t = now();
    let job = state
        .db
        .claim_job(&kinds, worker_id, t, t + state.cfg.worker_lease_secs, line)
        .await?;
    if let Some(j) = &job {
        state.emit(JobEvent::Job(j.clone()));
        state.touch_activity();
        state.wake.notify_one();
    }
    Ok(job)
}

/// The worker is alive: its running jobs keep their lease. Returns them.
pub async fn heartbeat(state: &Shared, worker_id: &str) -> Result<Vec<Job>> {
    let t = now();
    state
        .db
        .extend_leases(worker_id, t + state.cfg.worker_lease_secs)
        .await?;
    state.db.running_jobs_of(worker_id).await
}

/// Progress on a job the worker holds; extends its lease.
pub async fn progress(
    state: &Shared,
    worker_id: &str,
    job_id: &str,
    percent: Option<i64>,
    line: Option<&str>,
) -> Result<Job, JobError> {
    let t = now();
    let done = state
        .db
        .set_progress(
            job_id,
            worker_id,
            percent.map(|p| p.clamp(0, 100)),
            line,
            t + state.cfg.worker_lease_secs,
        )
        .await?;
    match done {
        Some(job) => {
            state.emit(JobEvent::Job(job.clone()));
            state.touch_activity();
            Ok(job)
        }
        None => Err(not_held(state, job_id).await),
    }
}

/// The job is done: the files go into the library with provenance and a
/// licence, linked like today's results, and the job becomes done.
pub async fn finish(
    state: &Shared,
    worker_id: &str,
    job_id: &str,
    files: Vec<ResultFile>,
    meta: ResultMeta,
) -> Result<Job, JobError> {
    let job = held_job(state, worker_id, job_id).await?;
    if files.is_empty() {
        return Err(JobError::Bad(
            "The worker finished but gave no file.".into(),
        ));
    }
    let def = state.kinds.get(job.kind.as_str()).cloned();
    if let Some(d) = &def {
        for f in &files {
            let mime = sniff_mime(&f.bytes, &f.name);
            if !d.accepts_output(&mime) {
                return Err(JobError::Bad(format!(
                    "{}: a {mime} file is not a result {} can have (allowed: {}).",
                    f.name,
                    d.id,
                    d.outputs.join(", ")
                )));
            }
        }
    }
    let ids = store_results(state, &job, def.as_ref(), files, &meta).await?;
    let t = now();
    let line = format!("Done in {} s", t - job.started_at.unwrap_or(job.created_at));
    match state
        .db
        .finish_job(job_id, worker_id, &ids, &line, t)
        .await?
    {
        Some(done) => {
            state.emit(JobEvent::Job(done.clone()));
            state.touch_activity();
            state.poke();
            Ok(done)
        }
        // cancelled meanwhile: the pictures are in the library all the same
        None => Err(not_held(state, job_id).await),
    }
}

/// The job failed. Retryable failures go back in line until `worker_max_attempts`.
pub async fn fail(
    state: &Shared,
    worker_id: &str,
    job_id: &str,
    error: &str,
    retryable: bool,
) -> Result<Job, JobError> {
    let job = held_job(state, worker_id, job_id).await?;
    tracing::warn!("job {job_id} failed on {worker_id}: {error}");
    let short = artlab_core::ellipsize(error.trim_end_matches(['.', ' ']), 160);
    let t = now();
    let outcome = if retryable && job.attempts < state.cfg.worker_max_attempts {
        let line = format!("Failed on {worker_id}: {short}. Back in line for another try.");
        state.db.requeue_job(job_id, &line, Some(error)).await?
    } else {
        let line =
            format!("Failed: {short}. Try again; if it keeps failing, look at the engine log.");
        state
            .db
            .fail_job(job_id, worker_id, error, &line, t)
            .await?
    };
    match outcome {
        Some(j) => {
            state.emit(JobEvent::Job(j.clone()));
            state.touch_activity();
            state.poke();
            Ok(j)
        }
        None => Err(not_held(state, job_id).await),
    }
}

async fn held_job(state: &Shared, worker_id: &str, job_id: &str) -> Result<Job, JobError> {
    let job = state.db.job(job_id).await?.ok_or(JobError::NotFound)?;
    if job.status != JobStatus::Running || job.worker_id.as_deref() != Some(worker_id) {
        return Err(JobError::NotHeld(job.status));
    }
    Ok(job)
}

async fn not_held(state: &Shared, job_id: &str) -> JobError {
    match state.db.job(job_id).await {
        Ok(Some(j)) => JobError::NotHeld(j.status),
        Ok(None) => JobError::NotFound,
        Err(e) => JobError::Other(e),
    }
}

/// Stores the result files as assets: provenance (generated or derived),
/// licence from the kind, parents = the input pictures, character links.
async fn store_results(
    state: &Shared,
    job: &Job,
    def: Option<&JobKindDef>,
    files: Vec<ResultFile>,
    meta: &ResultMeta,
) -> Result<Vec<String>> {
    let p: JobParams = serde_json::from_str(&job.params_json).unwrap_or_default();
    let derived = def.is_some_and(|d| d.derived);
    let licence_text = def
        .and_then(|d| d.licence.clone())
        .unwrap_or_else(|| LICENCE_GENERATED.to_string());
    // the parents: every asset the kind's parameters name (the `refs` of the built-in kinds)
    let mut parents = Vec::new();
    for id in input_asset_ids(def, &job.params_json) {
        if state.db.asset(&id).await?.is_some() {
            parents.push(id);
        }
    }
    let model = meta
        .model
        .clone()
        .filter(|m| !m.is_empty())
        .or_else(|| {
            p.extra
                .get("upscale_model")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .or_else(|| {
            state
                .templates
                .get(&p.template)
                .and_then(|t| workflow::info(t).ok())
                .map(|i| i.model)
                .filter(|m| !m.is_empty())
        });
    let engine = meta
        .engine
        .clone()
        .filter(|e| !e.is_empty())
        .or_else(|| job.worker_id.clone());
    let note = meta
        .note
        .clone()
        .or_else(|| (!p.template.is_empty()).then(|| format!("template {}", p.template)));
    let mut ids = Vec::new();
    for f in files {
        let added = state
            .store
            .add(
                &state.db,
                &f.bytes,
                &f.name,
                Provenance {
                    asset_id: String::new(),
                    source_kind: if derived {
                        SourceKind::Derived
                    } else {
                        SourceKind::Generated
                    },
                    engine: engine.clone(),
                    model: model.clone(),
                    prompt: if derived || p.prompt.is_empty() {
                        None
                    } else {
                        Some(p.prompt.clone())
                    },
                    seed: if derived {
                        None
                    } else {
                        p.seed.map(|s| s as i64)
                    },
                    params_json: Some(job.params_json.clone()),
                    parent_asset_ids: parents.clone(),
                },
                Licence {
                    asset_id: String::new(),
                    text: licence_text.clone(),
                    commercial_ok: false,
                    note: note.clone(),
                },
                None,
            )
            .await?;
        if derived {
            if let Some(parent) = parents.first() {
                link_like_parent(state, &p, parent, &added.asset.id).await?;
            }
        } else if let Some(cid) = &p.character_id {
            let mut ca = CharacterAsset::new(cid, &added.asset.id, CharacterAssetRole::Generated);
            ca.step = p.step.clone();
            ca.label = p.label.clone();
            state.db.link_character_asset(&ca).await?;
        }
        ids.push(added.asset.id);
    }
    Ok(ids)
}

/// The assets a job's parameters name, as (parameter name, asset id), in the
/// order of the kind's asset parameters (`refs` when the kind is unknown).
pub fn input_assets(def: Option<&JobKindDef>, params_json: &str) -> Vec<(String, String)> {
    let params: Value = serde_json::from_str(params_json).unwrap_or(Value::Null);
    let names: Vec<(String, artlab_core::ParamType)> = match def {
        Some(d) => d
            .asset_params()
            .into_iter()
            .map(|(n, t)| (n.to_string(), t))
            .collect(),
        None => vec![("refs".to_string(), artlab_core::ParamType::Assets)],
    };
    let mut out = Vec::new();
    for (name, t) in names {
        match (t, params.get(&name)) {
            (artlab_core::ParamType::Asset, Some(Value::String(s))) if !s.is_empty() => {
                out.push((name, s.clone()))
            }
            (artlab_core::ParamType::Assets, Some(Value::Array(a))) => out.extend(
                a.iter()
                    .filter_map(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .map(|s| (name.clone(), s.to_string())),
            ),
            _ => {}
        }
    }
    out
}

/// Only the asset ids of [`input_assets`].
pub fn input_asset_ids(def: Option<&JobKindDef>, params_json: &str) -> Vec<String> {
    input_assets(def, params_json)
        .into_iter()
        .map(|(_, id)| id)
        .collect()
}

/// A derived picture joins the characters of its parent (or the job's character).
async fn link_like_parent(
    state: &Shared,
    p: &JobParams,
    parent_id: &str,
    new_id: &str,
) -> Result<()> {
    let mut linked = false;
    for l in state.db.asset_characters(parent_id).await? {
        let mut ca = CharacterAsset::new(&l.character_id, new_id, CharacterAssetRole::Generated);
        ca.step = l.step.clone();
        ca.label = l.label.clone();
        state.db.link_character_asset(&ca).await?;
        linked = true;
    }
    if !linked {
        if let Some(cid) = &p.character_id {
            state
                .db
                .link_character_asset(&CharacterAsset::new(
                    cid,
                    new_id,
                    CharacterAssetRole::Generated,
                ))
                .await?;
        }
    }
    Ok(())
}
