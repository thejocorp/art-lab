//! The worker contract over HTTP: /api/v1/workers (see docs/WORKER-CONTRACT.md).
//!
//! Workers authenticate with their own token (`Authorization: Bearer <token>`),
//! never with the page password. Only the blake3 hash of a token is stored; the
//! token is shown once when the worker is made (API or `artlab-server add-worker`).

use crate::api::ApiError;
use crate::jobs::{self, JobError, ResultFile, ResultMeta};
use crate::state::Shared;
use artlab_core::{now, Job, JobKindDef, Worker};
use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Path, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use rand::distr::Alphanumeric;
use rand::Rng;
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Component, Path as FsPath, PathBuf};
use std::time::{Duration, Instant};

/// Version of this contract; workers check it in the register answer.
pub const CONTRACT: u32 = 1;
/// The longest a claim call may wait for a job.
pub const MAX_WAIT_SECS: u64 = 30;
/// A progress preview may be this big.
const MAX_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// A fresh worker token; shown once.
pub fn new_token() -> String {
    let secret: String = rand::rng()
        .sample_iter(Alphanumeric)
        .take(48)
        .map(char::from)
        .collect();
    format!("alw_{secret}")
}

/// What the database keeps of a token.
pub fn token_hash(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// Worker ids: short, lowercase, file-name safe.
pub fn valid_worker_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Makes a worker row and returns the token (the only time it is seen).
pub async fn create_worker(
    state: &Shared,
    id: &str,
    name: &str,
) -> Result<(Worker, String), ApiError> {
    if !valid_worker_id(id) {
        return Err(ApiError::bad(
            "A worker id is 1-40 lowercase letters, digits, - or _.",
        ));
    }
    if state.db.worker(id).await?.is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "A worker with this id exists. Revoke it first or pick another id.",
        ));
    }
    let token = new_token();
    let w = Worker {
        id: id.to_string(),
        name: name.to_string(),
        token_hash: token_hash(&token),
        classes: vec![],
        capacity: 1,
        last_seen: None,
        created_at: now(),
        disabled: false,
    };
    state.db.insert_worker(&w).await?;
    Ok((w, token))
}

/// The worker behind the request (set by `require_worker`).
#[derive(Clone)]
pub struct WorkerAuth(pub Worker);

/// Rejects requests without a valid, live worker token.
pub async fn require_worker(State(state): State<Shared>, mut req: Request, next: Next) -> Response {
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty());
    let worker = match token {
        Some(t) => state
            .db
            .worker_by_token_hash(&token_hash(t))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    match worker {
        Some(w) if !w.disabled => {
            // every call says the worker is alive (the scheduler counts a worker
            // as connected for two lease times after its last call)
            let _ = state.db.worker_seen(&w.id, now()).await;
            req.extensions_mut().insert(WorkerAuth(w));
            next.run(req).await
        }
        _ => (
            StatusCode::UNAUTHORIZED,
            Json(json!({"error": "Worker token not valid. Make a worker with POST /api/workers or artlab-server add-worker."})),
        )
            .into_response(),
    }
}

pub fn router(state: Shared) -> Router {
    Router::new()
        .route("/api/v1/workers/register", post(register))
        .route("/api/v1/workers/heartbeat", post(heartbeat))
        .route("/api/v1/workers/claim", post(claim))
        .route("/api/v1/workers/kinds", get(kinds))
        .route("/api/v1/workers/jobs/{id}", get(job_status))
        .route("/api/v1/workers/jobs/{id}/progress", post(progress))
        .route("/api/v1/workers/jobs/{id}/result", post(result))
        .route("/api/v1/workers/jobs/{id}/fail", post(fail))
        .route("/api/v1/workers/files/{id}", get(file))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_worker,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(500 * 1024 * 1024))
        .with_state(state)
}

impl From<JobError> for ApiError {
    fn from(e: JobError) -> Self {
        match e {
            JobError::NotFound => ApiError::new(StatusCode::NOT_FOUND, e.to_string()),
            JobError::NotHeld(_) => ApiError::new(StatusCode::CONFLICT, e.to_string()),
            JobError::Bad(m) => ApiError::bad(m),
            JobError::Other(e) => ApiError::from(e),
        }
    }
}

fn kind_json(d: &JobKindDef) -> Value {
    serde_json::to_value(d).unwrap_or(Value::Null)
}

fn job_json(job: &Job) -> Value {
    serde_json::to_value(job).unwrap_or(Value::Null)
}

/// The job as a worker sees it: parameters parsed, input files resolved.
async fn worker_job_json(state: &Shared, job: &Job) -> Result<Value, ApiError> {
    let params: Value = serde_json::from_str(&job.params_json).unwrap_or(json!({}));
    let def = state.kinds.get(job.kind.as_str());
    let mut inputs = Vec::new();
    for (name, id) in jobs::input_assets(def, &job.params_json) {
        if let Some(a) = state.db.asset(&id).await? {
            inputs.push(json!({
                "param": name, "asset_id": a.id, "path": a.path,
                "url": format!("/api/v1/workers/files/{}", a.id),
                "mime": a.mime, "width": a.width, "height": a.height,
            }));
        }
    }
    Ok(json!({
        "id": job.id,
        "kind": job.kind,
        "attempt": job.attempts,
        "claimed_at": job.claimed_at,
        "lease_until": job.lease_until,
        "lease_secs": state.cfg.worker_lease_secs,
        "params": params,
        "inputs": inputs,
        "kind_def": def.map(kind_json),
    }))
}

// ---- register, heartbeat, claim ---------------------------------------------------

#[derive(Deserialize)]
struct RegisterBody {
    #[serde(default)]
    classes: Vec<String>,
    capacity: Option<i64>,
}

async fn register(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    Json(b): Json<RegisterBody>,
) -> Result<Json<Value>, ApiError> {
    if b.classes.is_empty() {
        return Err(ApiError::bad(
            "Say which worker classes you serve, e.g. {\"classes\": [\"comfyui\"]}.",
        ));
    }
    if b.classes.iter().any(|c| !valid_worker_id(c)) {
        return Err(ApiError::bad(
            "A worker class is 1-40 lowercase letters, digits, - or _.",
        ));
    }
    let capacity = b.capacity.unwrap_or(1).clamp(1, 16);
    state
        .db
        .register_worker(&w.id, &b.classes, capacity, now())
        .await?;
    state.poke();
    let kinds: Vec<Value> = state
        .kinds
        .for_classes(&b.classes)
        .into_iter()
        .map(kind_json)
        .collect();
    Ok(Json(json!({
        "worker_id": w.id,
        "contract": CONTRACT,
        "lease_secs": state.cfg.worker_lease_secs,
        "heartbeat_secs": (state.cfg.worker_lease_secs / 3).max(1),
        "poll_max_secs": MAX_WAIT_SECS,
        "data_dir": state.cfg.data_dir,
        "kinds": kinds,
    })))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct HeartbeatBody {
    /// Job ids the worker believes it is running.
    running: Vec<String>,
}

async fn heartbeat(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    body: Option<Json<HeartbeatBody>>,
) -> Result<Json<Value>, ApiError> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let running = jobs::heartbeat(&state, &w.id).await?;
    let held: Vec<&str> = running.iter().map(|j| j.id.as_str()).collect();
    // jobs the worker thinks it runs but the server took away (cancelled, requeued)
    let gone: Vec<&String> = b
        .running
        .iter()
        .filter(|id| !held.contains(&id.as_str()))
        .collect();
    Ok(Json(json!({
        "ok": true,
        "lease_secs": state.cfg.worker_lease_secs,
        "jobs": running.iter().map(|j| json!({"id": j.id, "status": j.status, "lease_until": j.lease_until})).collect::<Vec<_>>(),
        "stop": gone,
    })))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClaimBody {
    /// Wait up to this long (seconds, at most 30) for a job before answering 204.
    wait_secs: u64,
}

async fn claim(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    body: Option<Json<ClaimBody>>,
) -> Result<Response, ApiError> {
    let b = body.map(|Json(b)| b).unwrap_or_default();
    let w = state.db.worker(&w.id).await?.unwrap_or(w);
    if w.classes.is_empty() {
        return Err(ApiError::bad(
            "Register first (POST /api/v1/workers/register) so the server knows which kinds you take.",
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(b.wait_secs.min(MAX_WAIT_SECS));
    let line = format!("Running on {}", w.id);
    loop {
        let notified = state.claim_wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if let Some(job) = jobs::claim(&state, &w.id, &w.classes, w.capacity, &line).await? {
            return Ok(Json(worker_job_json(&state, &job).await?).into_response());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        tokio::select! {
            _ = notified => {}
            _ = tokio::time::sleep(left) => return Ok(StatusCode::NO_CONTENT.into_response()),
        }
    }
}

async fn kinds(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
) -> Result<Json<Value>, ApiError> {
    let w = state.db.worker(&w.id).await?.unwrap_or(w);
    let list: Vec<Value> = state
        .kinds
        .for_classes(&w.classes)
        .into_iter()
        .map(kind_json)
        .collect();
    Ok(Json(json!(list)))
}

// ---- progress, result, fail -------------------------------------------------------

/// The job, as long as this worker holds or held it.
async fn job_status(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let job = state
        .db
        .job(&id)
        .await?
        .filter(|j| j.worker_id.as_deref() == Some(w.id.as_str()))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "No such job of yours."))?;
    Ok(Json(job_json(&job)))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ProgressBody {
    percent: Option<i64>,
    stage: Option<String>,
}

fn is_multipart(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.starts_with("multipart/form-data"))
}

/// JSON `{percent, stage}`, or multipart with fields `percent`, `stage` and a
/// `preview` picture (kept as data/previews/<job id>.<ext>).
async fn progress(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    Path(id): Path<String>,
    req: Request,
) -> Result<Json<Value>, ApiError> {
    let mut body = ProgressBody::default();
    let mut preview: Option<(String, Bytes)> = None;
    if is_multipart(req.headers()) {
        let mut form = Multipart::from_request(req, &state)
            .await
            .map_err(|e| ApiError::bad(format!("progress: {e}")))?;
        while let Some(field) = form
            .next_field()
            .await
            .map_err(|e| ApiError::bad(format!("progress: {e}")))?
        {
            match field.name().unwrap_or("") {
                "percent" => {
                    let t = field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad(e.to_string()))?;
                    body.percent = t.trim().parse().ok();
                }
                "stage" => {
                    body.stage = Some(
                        field
                            .text()
                            .await
                            .map_err(|e| ApiError::bad(e.to_string()))?,
                    )
                }
                "preview" => {
                    let name = field.file_name().unwrap_or("preview.png").to_string();
                    let bytes = field
                        .bytes()
                        .await
                        .map_err(|e| ApiError::bad(format!("progress: {e}")))?;
                    if bytes.len() > MAX_PREVIEW_BYTES {
                        return Err(ApiError::bad(
                            "The preview is over 2 MB; send a smaller one.",
                        ));
                    }
                    preview = Some((name, bytes));
                }
                _ => {}
            }
        }
    } else {
        body = Json::<ProgressBody>::from_request(req, &state)
            .await
            .map(|Json(b)| b)
            .map_err(|e| ApiError::bad(format!("progress: {e}")))?;
    }
    let stage = body
        .stage
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| artlab_core::ellipsize(s, 200));
    let job = jobs::progress(&state, &w.id, &id, body.percent, stage.as_deref()).await?;
    if let Some((name, bytes)) = preview {
        let mime = crate::assets::sniff_mime(&bytes, &name);
        if !mime.starts_with("image/") {
            return Err(ApiError::bad("The preview must be a picture."));
        }
        let path = preview_path(&state, &id, &mime);
        tokio::fs::write(&path, &bytes)
            .await
            .map_err(|e| ApiError::bad(format!("preview: {e}")))?;
    }
    Ok(Json(json!({
        "status": job.status,
        "percent": job.percent,
        "lease_until": job.lease_until,
    })))
}

fn preview_path(state: &Shared, job_id: &str, mime: &str) -> PathBuf {
    let ext = match mime {
        "image/jpeg" => "jpg",
        "image/webp" => "webp",
        "image/gif" => "gif",
        _ => "png",
    };
    state.cfg.previews_dir().join(format!("{job_id}.{ext}"))
}

/// The newest preview file of a job, if any.
pub fn find_preview(state: &Shared, job_id: &str) -> Option<(PathBuf, &'static str)> {
    for (ext, mime) in [
        ("png", "image/png"),
        ("jpg", "image/jpeg"),
        ("webp", "image/webp"),
        ("gif", "image/gif"),
    ] {
        let p = state.cfg.previews_dir().join(format!("{job_id}.{ext}"));
        if p.is_file() {
            return Some((p, mime));
        }
    }
    None
}

#[derive(Deserialize)]
struct PathFile {
    path: String,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ResultBody {
    files: Vec<PathFile>,
    meta: ResultMeta,
}

/// A path a worker names must sit inside data/incoming (no `..`, not absolute).
fn incoming_file(state: &Shared, rel: &str) -> Result<PathBuf, ApiError> {
    let p = FsPath::new(rel);
    let plain = p.components().all(|c| matches!(c, Component::Normal(_)));
    if !plain || p.components().count() < 2 {
        return Err(ApiError::bad(format!(
            "{rel}: result paths are relative to the data folder and must sit under incoming/."
        )));
    }
    let full = state.cfg.data_dir.join(p);
    if !full.starts_with(state.cfg.incoming_dir()) {
        return Err(ApiError::bad(format!(
            "{rel}: result paths must sit under incoming/."
        )));
    }
    Ok(full)
}

/// Multipart (`file` parts, optional `meta` JSON part), or JSON
/// `{"files": [{"path": "incoming/x.png"}], "meta": {...}}` for files a worker
/// on the same machine dropped into data/incoming.
async fn result(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    Path(id): Path<String>,
    req: Request,
) -> Result<Json<Value>, ApiError> {
    let mut files: Vec<ResultFile> = Vec::new();
    let mut meta = ResultMeta::default();
    let mut drop_after: Vec<PathBuf> = Vec::new();
    if is_multipart(req.headers()) {
        let mut form = Multipart::from_request(req, &state)
            .await
            .map_err(|e| ApiError::bad(format!("result: {e}")))?;
        while let Some(field) = form
            .next_field()
            .await
            .map_err(|e| ApiError::bad(format!("result: {e}")))?
        {
            match field.name().unwrap_or("") {
                "file" => {
                    let name = field.file_name().unwrap_or("result").to_string();
                    let bytes = field
                        .bytes()
                        .await
                        .map_err(|e| ApiError::bad(format!("result: {e}")))?;
                    files.push(ResultFile {
                        name,
                        bytes: bytes.to_vec(),
                    });
                }
                "meta" => {
                    let text = field
                        .text()
                        .await
                        .map_err(|e| ApiError::bad(e.to_string()))?;
                    meta = serde_json::from_str(&text)
                        .map_err(|e| ApiError::bad(format!("meta is not valid JSON: {e}")))?;
                }
                _ => {}
            }
        }
    } else {
        let Json(b) = Json::<ResultBody>::from_request(req, &state)
            .await
            .map_err(|e| ApiError::bad(format!("result: {e}")))?;
        meta = b.meta;
        for f in b.files {
            let full = incoming_file(&state, &f.path)?;
            let bytes = tokio::fs::read(&full)
                .await
                .map_err(|e| ApiError::bad(format!("{}: cannot read it: {e}", f.path)))?;
            let name = f.name.unwrap_or_else(|| {
                full.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("result")
                    .to_string()
            });
            files.push(ResultFile { name, bytes });
            drop_after.push(full);
        }
    }
    let job = jobs::finish(&state, &w.id, &id, files, meta).await?;
    for p in drop_after {
        if let Err(e) = tokio::fs::remove_file(&p).await {
            tracing::debug!("incoming file {} not removed: {e}", p.display());
        }
    }
    Ok(Json(job_json(&job)))
}

#[derive(Deserialize)]
struct FailBody {
    error: String,
    #[serde(default)]
    retryable: bool,
}

async fn fail(
    State(state): State<Shared>,
    Extension(WorkerAuth(w)): Extension<WorkerAuth>,
    Path(id): Path<String>,
    Json(b): Json<FailBody>,
) -> Result<Json<Value>, ApiError> {
    let error = b.error.trim();
    let error = if error.is_empty() {
        "The worker gave no reason."
    } else {
        error
    };
    let job = jobs::fail(&state, &w.id, &id, error, b.retryable).await?;
    Ok(Json(job_json(&job)))
}

/// An input file for the worker (the same bytes the page gets from /files/{id}).
async fn file(State(state): State<Shared>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let a = state
        .db
        .asset(&id)
        .await?
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "No such file."))?;
    let bytes = tokio::fs::read(state.store.full_path(&a))
        .await
        .map_err(|e| ApiError::new(StatusCode::NOT_FOUND, format!("file missing: {e}")))?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&a.mime)
            .unwrap_or(HeaderValue::from_static("application/octet-stream")),
    );
    Ok((headers, bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_ids() {
        let t = new_token();
        assert!(t.starts_with("alw_"));
        assert_eq!(t.len(), 52);
        assert_ne!(t, new_token());
        assert_eq!(token_hash("a").len(), 64);
        assert_ne!(token_hash("a"), token_hash("b"));
        assert!(valid_worker_id("comfy-1"));
        assert!(valid_worker_id("voice_lab2"));
        assert!(!valid_worker_id(""));
        assert!(!valid_worker_id("Comfy"));
        assert!(!valid_worker_id("a b"));
        assert!(!valid_worker_id(&"x".repeat(41)));
    }
}
