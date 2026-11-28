//! The HTTP API.

use crate::auth;
use crate::characters;
use crate::jobs::{self, JobParams};
use crate::state::{Shared, SETTING_ALWAYS_ALLOW};
use crate::workers_api;
use artlab_core::kinds;
use artlab_core::{
    now, prompts, workflow, CharacterAsset, CharacterAssetRole, ChatState, JobEvent, JobStatus,
};
use axum::extract::{Multipart, Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{middleware, Json, Router};
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::convert::Infallible;
use std::path::PathBuf;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

pub struct ApiError(StatusCode, String);

impl ApiError {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        ApiError(status, msg.into())
    }

    pub fn bad(msg: impl Into<String>) -> Self {
        ApiError(StatusCode::BAD_REQUEST, msg.into())
    }

    pub fn message(&self) -> &str {
        &self.1
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        tracing::warn!("api: {e:#}");
        ApiError(StatusCode::BAD_REQUEST, format!("{e:#}"))
    }
}

fn bad(msg: impl Into<String>) -> ApiError {
    ApiError::bad(msg)
}

fn not_found(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, msg.into())
}

type ApiResult = Result<Json<Value>, ApiError>;

pub fn router(state: Shared) -> Router {
    let open = Router::new()
        .route("/api/health", get(health))
        .route("/api/login", post(login))
        .route("/api/logout", post(logout))
        .route("/api/me", get(me));
    let private = Router::new()
        .route("/api/status", get(status))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/templates", get(templates))
        .route("/api/characters", get(list_characters))
        .route("/api/shelf/{studio}", get(crate::shelf::list))
        .route("/api/stock/search", get(crate::stock::search))
        .route("/api/stock/save", post(crate::stock::save))
        .route("/api/shelf/{studio}/file", get(crate::shelf::file))
        .route("/paint/", get(crate::shelf::paint_page))
        .route("/paint/{*path}", get(crate::shelf::paint))
        .route("/api/characters/import", post(import_character))
        .route("/api/characters/{slug}", get(get_character))
        .route("/api/characters/{slug}/face", post(face_closeup))
        .route("/api/characters/{slug}/canon", post(set_canon))
        .route("/api/characters/{slug}/look", put(put_look))
        .route("/api/characters/{slug}/body", post(body_sheet))
        .route("/api/characters/{slug}/poses", post(poses))
        .route("/api/characters/{slug}/choose", post(choose))
        .route("/api/characters/{slug}/model", post(import_model))
        .route("/api/make", get(make_models).post(make))
        .route("/api/upload", post(upload))
        .route("/api/assets/{id}/bigger", post(make_bigger))
        .route("/api/assets/{id}/remove-bg", post(remove_bg))
        .route("/api/assets/{id}/archive", post(archive))
        .route("/api/assets/{id}/restore", post(restore))
        .route("/api/jobs", get(list_jobs).post(create_job))
        .route("/api/jobs/{id}", get(get_job))
        .route("/api/jobs/{id}/ok", post(ok_job))
        .route("/api/jobs/{id}/cancel", post(cancel_job))
        .route("/api/jobs/{id}/preview", get(job_preview))
        .route("/api/kinds", get(list_kinds))
        .route("/api/workers", get(list_workers).post(add_worker))
        .route("/api/workers/{id}/revoke", post(revoke_worker))
        .route("/api/assets", get(list_assets))
        .route("/api/assets/{id}", get(get_asset))
        .route("/api/events", get(events))
        .route("/files/{id}", get(file))
        .route("/thumbs/{id}", get(thumb))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_session,
        ))
        .layer(axum::extract::DefaultBodyLimit::max(200 * 1024 * 1024));
    open.merge(private).with_state(state)
}

// ---- auth -------------------------------------------------------------------

#[derive(Deserialize)]
struct LoginBody {
    password: String,
}

async fn login(
    State(state): State<Shared>,
    Json(body): Json<LoginBody>,
) -> Result<Response, ApiError> {
    // small slow-down after failures
    let (fails, last) = *state
        .login_failures
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if fails >= 5 && now() - last < 30 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many tries. Wait half a minute and try again.".into(),
        ));
    }
    if state.cfg.password_hash.is_empty() {
        return Err(bad(
            "No password is set on this server yet. Run: artlab-server init-password",
        ));
    }
    let hash = state.cfg.password_hash.clone();
    let pw = body.password.clone();
    let ok = tokio::task::spawn_blocking(move || auth::verify_password(&hash, &pw))
        .await
        .unwrap_or(false);
    if !ok {
        let mut f = state
            .login_failures
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        f.0 += 1;
        f.1 = now();
        return Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "Wrong password. Check PASSWORD.txt on the server and try again.".into(),
        ));
    }
    *state
        .login_failures
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = (0, 0);
    let (token, id) = auth::new_session_token();
    let ttl = state.cfg.session_days * 86_400;
    state.db.insert_session(&id, now(), now() + ttl).await?;
    let _ = state.db.purge_sessions(now()).await;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::set_cookie_header(&token, ttl))
            .map_err(|e| bad(e.to_string()))?,
    );
    Ok((headers, Json(json!({"ok": true}))).into_response())
}

async fn logout(State(state): State<Shared>, headers: HeaderMap) -> Result<Response, ApiError> {
    if let Some(token) = auth::cookie_value(&headers) {
        state.db.delete_session(&auth::session_id(&token)).await?;
    }
    let mut out = HeaderMap::new();
    out.insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&auth::clear_cookie_header()).map_err(|e| bad(e.to_string()))?,
    );
    Ok((out, Json(json!({"ok": true}))).into_response())
}

async fn me(State(state): State<Shared>, headers: HeaderMap) -> ApiResult {
    let logged_in = state.cfg.password_hash.is_empty()
        || match auth::cookie_value(&headers) {
            Some(t) => state.db.session_valid(&auth::session_id(&t), now()).await?,
            None => false,
        };
    Ok(Json(
        json!({"logged_in": logged_in, "open": state.cfg.password_hash.is_empty()}),
    ))
}

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

// ---- status + settings ------------------------------------------------------

async fn status(State(state): State<Shared>) -> ApiResult {
    let (heretic, comfy_up) = tokio::join!(state.chat.state(), state.image.is_up());
    // the config names no chat model: the loaded one, else the id "default".
    // shortcut: an idle gate shows its "default" entry, read the real default once the gate status names it
    let model_id = match &heretic {
        ChatState::Loaded { model: Some(m) } => m.as_str(),
        _ => "default",
    };
    let heretic_name = state.chat.describe(model_id).await;
    let heretic_up = heretic.holds_card();
    let lease = state.db.lease().await?;
    let queued = state.db.jobs_with_status(JobStatus::Queued).await?.len();
    let waiting = state.db.jobs_with_status(JobStatus::WaitingOk).await?.len();
    let running = state.db.jobs_with_status(JobStatus::Running).await?.len();
    let sentence = match (comfy_up, heretic_up, running, waiting) {
        (_, _, r, _) if r > 0 => "The image engine is making a picture.".to_string(),
        (_, _, _, w) if w > 0 => "A job is waiting for your OK to pause the local model.".to_string(),
        (true, _, _, _) => format!(
            "The image engine is awake and idle; it goes to sleep after {} minutes.",
            state.cfg.idle_secs / 60
        ),
        (false, true, _, _) => {
            "The local model has the card. A picture job will ask to pause it.".to_string()
        }
        (false, false, _, _) => match heretic {
            ChatState::Asleep { .. } => "Both engines are asleep. The local model loads on its first request. The next job starts the image engine.".to_string(),
            _ => "The local model does not answer and the image engine is asleep. The next job starts the image engine.".to_string(),
        },
    };
    Ok(Json(json!({
        "heretic_up": heretic_up,
        "heretic_state": heretic.as_str(),
        "heretic_text": heretic.label(),
        "heretic_name": heretic_name,
        "comfy_up": comfy_up,
        "lease": lease,
        "queued": queued,
        "waiting_ok": waiting,
        "running": running,
        "idle_secs": state.cfg.idle_secs,
        "always_allow_pause": state.always_allow_pause().await,
        "sentence": sentence,
    })))
}

async fn get_settings(State(state): State<Shared>) -> ApiResult {
    Ok(Json(
        json!({"always_allow_pause": state.always_allow_pause().await}),
    ))
}

#[derive(Deserialize)]
struct SettingsBody {
    always_allow_pause: bool,
}

async fn put_settings(State(state): State<Shared>, Json(b): Json<SettingsBody>) -> ApiResult {
    state
        .db
        .set_setting(
            SETTING_ALWAYS_ALLOW,
            if b.always_allow_pause { "1" } else { "0" },
        )
        .await?;
    state.wake.notify_one();
    Ok(Json(json!({"always_allow_pause": b.always_allow_pause})))
}

async fn templates(State(state): State<Shared>) -> ApiResult {
    let list: Vec<Value> = state
        .templates
        .iter()
        .filter_map(|(k, v)| {
            let i = workflow::info(v).ok()?;
            let title = v
                .get("_artlab")
                .and_then(|m| m.get("title"))
                .and_then(Value::as_str)
                .unwrap_or(k);
            Some(json!({"name": k, "title": title, "model": i.model, "max_refs": i.max_refs, "defaults": i.defaults}))
        })
        .collect();
    Ok(Json(json!(list)))
}

// ---- characters -------------------------------------------------------------

async fn character_json(state: &Shared, c: &artlab_core::Character) -> Result<Value, ApiError> {
    let assets = state.db.character_assets(&c.id).await?;
    let refs = assets
        .iter()
        .filter(|(_, l)| l.role == CharacterAssetRole::Reference)
        .count();
    let made = assets
        .iter()
        .filter(|(_, l)| {
            l.role != CharacterAssetRole::Reference && l.role != CharacterAssetRole::Model3d
        })
        .count();
    let canon = assets
        .iter()
        .find(|(_, l)| l.role == CharacterAssetRole::CanonFace)
        .map(|(a, _)| a.id.clone());
    let cover = canon.clone().or_else(|| {
        assets
            .iter()
            .find(|(a, _)| a.mime.starts_with("image/"))
            .map(|(a, _)| a.id.clone())
    });
    let model3d = assets
        .iter()
        .rev()
        .find(|(a, l)| l.role == CharacterAssetRole::Model3d && a.mime == "model/gltf-binary")
        .map(|(a, _)| a.id.clone());
    let chosen = |step: &str, label: &str| {
        assets
            .iter()
            .find(|(_, l)| {
                l.chosen && l.step.as_deref() == Some(step) && l.label.as_deref() == Some(label)
            })
            .map(|(a, _)| a.id.clone())
    };
    let body: serde_json::Map<String, Value> = prompts::BODY_VIEWS
        .iter()
        .map(|v| (v.to_string(), json!(chosen("body", v))))
        .collect();
    let pose: serde_json::Map<String, Value> = prompts::POSES
        .iter()
        .map(|v| (v.to_string(), json!(chosen("pose", v))))
        .collect();
    let look = c.look.as_deref();
    Ok(json!({
        "id": c.id, "slug": c.slug, "name": c.name, "notes": c.notes, "look": c.look,
        "created_at": c.created_at,
        "references": refs, "generated": made, "canon_face": canon, "cover": cover,
        "model3d": model3d,
        "steps": {"face": canon, "body": body, "pose": pose},
        "prompts": {
            "face": prompts::face_prompt(&c.name, look),
            "body": prompts::BODY_VIEWS.iter().map(|v| (v.to_string(), json!(prompts::body_prompt(&c.name, look, v)))).collect::<serde_json::Map<_, _>>(),
            "pose": prompts::POSES.iter().map(|v| (v.to_string(), json!(prompts::pose_prompt(&c.name, look, v)))).collect::<serde_json::Map<_, _>>(),
        },
        "assets": assets.iter().map(|(a, l)| json!({
            "id": a.id, "role": l.role, "step": l.step, "label": l.label, "chosen": l.chosen,
            "width": a.width, "height": a.height, "created_at": a.created_at, "mime": a.mime, "kind": a.kind
        })).collect::<Vec<_>>()
    }))
}

/// The character behind a slug, or a 404.
async fn find_character(state: &Shared, slug: &str) -> Result<artlab_core::Character, ApiError> {
    state
        .db
        .character_by_slug(slug)
        .await?
        .ok_or_else(|| not_found("No character with that name."))
}

/// All picked ids must be pictures of this character.
fn own_pictures(
    assets: &[(artlab_core::Asset, CharacterAsset)],
    ids: &[String],
) -> Result<(), ApiError> {
    for r in ids {
        match assets.iter().find(|(a, _)| &a.id == r) {
            None => {
                return Err(bad(
                    "One of the picked pictures does not belong to this character.",
                ))
            }
            Some((a, _)) if !a.mime.starts_with("image/") => {
                return Err(bad("One of the picked items is not a picture."))
            }
            _ => {}
        }
    }
    Ok(())
}

async fn list_characters(State(state): State<Shared>) -> ApiResult {
    let mut out = Vec::new();
    for c in state.db.characters().await? {
        let mut v = character_json(&state, &c).await?;
        v.as_object_mut().unwrap().remove("assets");
        out.push(v);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct ImportBody {
    path: String,
    name: Option<String>,
}

async fn import_character(State(state): State<Shared>, Json(b): Json<ImportBody>) -> ApiResult {
    let report = characters::import_folder(&state, &PathBuf::from(&b.path), b.name).await?;
    let c = character_json(&state, &report.character).await?;
    Ok(Json(json!({
        "character": c, "added": report.added, "already_there": report.already_there,
        "skipped_files": report.skipped_files
    })))
}

async fn get_character(State(state): State<Shared>, Path(slug): Path<String>) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let mut v = character_json(&state, &c).await?;
    // the jobs of this character, newest first
    let jobs: Vec<Value> = state
        .db
        .jobs(200)
        .await?
        .into_iter()
        .filter(|j| {
            serde_json::from_str::<JobParams>(&j.params_json)
                .map(|p| p.character_id.as_deref() == Some(c.id.as_str()))
                .unwrap_or(false)
        })
        .map(|j| serde_json::to_value(j).unwrap_or(Value::Null))
        .collect();
    v["jobs"] = json!(jobs);
    v["face_prompt"] = v["prompts"]["face"].clone();
    Ok(Json(v))
}

#[derive(Deserialize)]
struct FaceBody {
    refs: Vec<String>,
    prompt: Option<String>,
    seed: Option<u64>,
    steps: Option<u32>,
    cfg: Option<f64>,
}

async fn face_closeup(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<FaceBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    if b.refs.is_empty() || b.refs.len() > 4 {
        return Err(bad("Pick 1 to 4 reference pictures."));
    }
    let assets = state.db.character_assets(&c.id).await?;
    own_pictures(&assets, &b.refs)?;
    let prompt = b
        .prompt
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| prompts::face_prompt(&c.name, c.look.as_deref()));
    let params = JobParams {
        template: "klein-multiref".into(),
        prompt,
        seed: b.seed,
        steps: b.steps,
        cfg: b.cfg,
        width: Some(1024),
        height: Some(1024),
        refs: b.refs,
        character_id: Some(c.id.clone()),
        step: Some("face".into()),
        ..Default::default()
    };
    let job = jobs::submit(&state, kinds::FACE_CLOSEUP, params).await?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

#[derive(Deserialize)]
struct LookBody {
    look: String,
}

async fn put_look(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<LookBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let look = b.look.trim();
    if look.chars().count() > 2000 {
        return Err(bad("Keep the look notes under 2000 characters."));
    }
    state
        .db
        .set_character_look(&c.id, if look.is_empty() { None } else { Some(look) })
        .await?;
    let c = find_character(&state, &slug).await?;
    Ok(Json(character_json(&state, &c).await?))
}

/// The main face, or a clear error telling what to do first.
fn canon_face_id(assets: &[(artlab_core::Asset, CharacterAsset)]) -> Result<String, ApiError> {
    assets
        .iter()
        .find(|(_, l)| l.role == CharacterAssetRole::CanonFace)
        .map(|(a, _)| a.id.clone())
        .ok_or_else(|| {
            bad("Pick a main face first (step 2): make a face close-up and press \"Use as main face\".")
        })
}

/// Full-body reference pictures, by their original file names ("full-front" first).
async fn full_body_refs(
    state: &Shared,
    assets: &[(artlab_core::Asset, CharacterAsset)],
) -> Result<Vec<String>, ApiError> {
    let refs: Vec<String> = assets
        .iter()
        .filter(|(_, l)| l.role == CharacterAssetRole::Reference)
        .map(|(a, _)| a.id.clone())
        .collect();
    {
        let mut named: Vec<(i32, String)> = Vec::new();
        for id in refs {
            let name = state
                .db
                .provenance(&id)
                .await?
                .and_then(|p| p.params_json)
                .and_then(|j| serde_json::from_str::<Value>(&j).ok())
                .and_then(|v| {
                    v.get("original_name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.contains("full") {
                let rank = if name.contains("front") {
                    0
                } else if name.contains("side") {
                    1
                } else if name.contains("back") {
                    2
                } else {
                    3
                };
                named.push((rank, id));
            }
        }
        named.sort();
        Ok(named.into_iter().map(|(_, id)| id).collect())
    }
}

#[derive(Deserialize)]
struct BodyBody {
    /// Full-body references to use besides the main face (at most 3); empty = pick by name.
    #[serde(default)]
    refs: Vec<String>,
    /// Which views to make; empty = all three.
    #[serde(default)]
    views: Vec<String>,
    seed: Option<u64>,
}

async fn body_sheet(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<BodyBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let assets = state.db.character_assets(&c.id).await?;
    let canon = canon_face_id(&assets)?;
    let mut refs = if b.refs.is_empty() {
        full_body_refs(&state, &assets).await?
    } else {
        own_pictures(&assets, &b.refs)?;
        b.refs
    };
    refs.retain(|r| r != &canon);
    refs.truncate(3);
    if refs.is_empty() {
        return Err(bad(
            "Pick 1 to 3 full-body reference pictures for the body sheet.",
        ));
    }
    let mut all_refs = vec![canon];
    all_refs.extend(refs);
    let views: Vec<String> = if b.views.is_empty() {
        prompts::BODY_VIEWS.iter().map(|v| v.to_string()).collect()
    } else {
        b.views
    };
    let mut jobs = Vec::new();
    for v in views {
        if !prompts::BODY_VIEWS.contains(&v.as_str()) {
            return Err(bad("Views are front, side and back."));
        }
        let params = JobParams {
            template: "klein-multiref".into(),
            prompt: prompts::body_prompt(&c.name, c.look.as_deref(), &v),
            seed: b.seed,
            width: Some(832),
            height: Some(1216),
            refs: all_refs.clone(),
            character_id: Some(c.id.clone()),
            step: Some("body".into()),
            label: Some(v),
            ..Default::default()
        };
        jobs.push(jobs::submit(&state, kinds::BODY_VIEW, params).await?);
    }
    Ok(Json(json!(jobs)))
}

#[derive(Deserialize)]
struct PosesBody {
    #[serde(default)]
    poses: Vec<String>,
    seed: Option<u64>,
}

async fn poses(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<PosesBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let assets = state.db.character_assets(&c.id).await?;
    let canon = canon_face_id(&assets)?;
    let chosen_body: Vec<String> = ["front", "side", "back"]
        .iter()
        .filter_map(|v| {
            assets
                .iter()
                .find(|(_, l)| {
                    l.chosen && l.step.as_deref() == Some("body") && l.label.as_deref() == Some(v)
                })
                .map(|(a, _)| a.id.clone())
        })
        .collect();
    if chosen_body.is_empty() {
        return Err(bad(
            "Choose at least the front view of the body sheet first (step 3).",
        ));
    }
    let mut all_refs = vec![canon];
    all_refs.extend(chosen_body.into_iter().take(3));
    let poses: Vec<String> = if b.poses.is_empty() {
        prompts::POSES.iter().map(|v| v.to_string()).collect()
    } else {
        b.poses
    };
    let mut jobs = Vec::new();
    for pose in poses {
        if !prompts::POSES.contains(&pose.as_str()) {
            return Err(bad("Poses are standing, walking, action and sitting."));
        }
        let params = JobParams {
            template: "klein-multiref".into(),
            prompt: prompts::pose_prompt(&c.name, c.look.as_deref(), &pose),
            seed: b.seed,
            width: Some(832),
            height: Some(1216),
            refs: all_refs.clone(),
            character_id: Some(c.id.clone()),
            step: Some("pose".into()),
            label: Some(pose),
            ..Default::default()
        };
        jobs.push(jobs::submit(&state, kinds::POSE, params).await?);
    }
    Ok(Json(json!(jobs)))
}

async fn choose(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<CanonBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let assets = state.db.character_assets(&c.id).await?;
    match assets.iter().find(|(a, _)| a.id == b.asset_id) {
        None => return Err(bad("That picture does not belong to this character.")),
        Some((_, l)) if l.step.is_none() => {
            return Err(bad("Only a picture made in a builder step can be chosen."))
        }
        Some((_, l)) if l.step.as_deref() == Some("face") => {
            state.db.set_canon_face(&c.id, &b.asset_id).await?;
            return Ok(Json(character_json(&state, &c).await?));
        }
        _ => {}
    }
    state.db.choose_for_step(&c.id, &b.asset_id).await?;
    Ok(Json(character_json(&state, &c).await?))
}

async fn import_model(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<ImportBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let asset = characters::import_model(&state, &c, &PathBuf::from(&b.path)).await?;
    let mut v = character_json(&state, &c).await?;
    v["model_asset"] = json!(asset.id);
    Ok(Json(v))
}

#[derive(Deserialize)]
struct CanonBody {
    asset_id: String,
}

async fn set_canon(
    State(state): State<Shared>,
    Path(slug): Path<String>,
    Json(b): Json<CanonBody>,
) -> ApiResult {
    let c = find_character(&state, &slug).await?;
    let assets = state.db.character_assets(&c.id).await?;
    match assets.iter().find(|(a, _)| a.id == b.asset_id) {
        None => return Err(bad("That picture does not belong to this character.")),
        Some((_, l)) if l.role == CharacterAssetRole::Reference => {
            return Err(bad(
                "Only a made picture can be the main face, not a reference.",
            ))
        }
        _ => {}
    }
    state.db.set_canon_face(&c.id, &b.asset_id).await?;
    Ok(Json(character_json(&state, &c).await?))
}

// ---- jobs -------------------------------------------------------------------

async fn list_jobs(State(state): State<Shared>) -> ApiResult {
    let jobs = state.db.jobs(100).await?;
    Ok(Json(
        serde_json::to_value(jobs).map_err(|e| bad(e.to_string()))?,
    ))
}

/// `{"prompt": ...}` makes an SDXL picture as before. Any other kind from the
/// registry goes as `{"kind": "...", "params": {...}}` and is checked against
/// the kind's schema; unknown kinds are refused with the list of known ones.
#[derive(Deserialize)]
struct CreateJobBody {
    kind: Option<String>,
    params: Option<Value>,
    #[serde(default)]
    prompt: String,
    negative: Option<String>,
    seed: Option<u64>,
    steps: Option<u32>,
    cfg: Option<f64>,
}

async fn create_job(State(state): State<Shared>, Json(b): Json<CreateJobBody>) -> ApiResult {
    let kind = b.kind.as_deref().unwrap_or(kinds::TEXT2IMG);
    if let Some(params) = b.params {
        let job = jobs::submit_value(&state, kind, params).await?;
        return Ok(Json(
            serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
        ));
    }
    if kind != kinds::TEXT2IMG {
        // a clear error for an unknown kind, else the hint about the character page
        state.kinds.require(kind).map_err(|e| bad(e.to_string()))?;
        return Err(bad(format!(
            "{kind} jobs need their parameters: send {{\"kind\": \"{kind}\", \"params\": {{...}}}} (faces go through the character page)."
        )));
    }
    if b.prompt.trim().is_empty() {
        return Err(bad("Write what the picture should show."));
    }
    let params = JobParams {
        template: "sdxl-text2img".into(),
        prompt: b.prompt,
        negative: b.negative,
        seed: b.seed,
        steps: b.steps,
        cfg: b.cfg,
        ..Default::default()
    };
    let job = jobs::submit(&state, kinds::TEXT2IMG, params).await?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

async fn list_kinds(State(state): State<Shared>) -> ApiResult {
    Ok(Json(
        serde_json::to_value(state.kinds.all()).map_err(|e| bad(e.to_string()))?,
    ))
}

/// The newest progress preview a worker sent for this job.
async fn job_preview(
    State(state): State<Shared>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(not_found("No such job."));
    }
    let (path, mime) =
        workers_api::find_preview(&state, &id).ok_or_else(|| not_found("No preview yet."))?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| not_found(format!("preview missing: {e}")))?;
    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok((headers, bytes).into_response())
}

// ---- workers (admin) ----------------------------------------------------------

async fn list_workers(State(state): State<Shared>) -> ApiResult {
    let running = state.db.jobs_with_status(JobStatus::Running).await?;
    let mut out = Vec::new();
    if state.cfg.builtin_worker {
        out.push(json!({
            "id": jobs::BUILTIN_WORKER, "name": "Built-in worker (ComfyUI, rembg)",
            "classes": crate::builtin::CLASSES, "capacity": 1, "last_seen": now(),
            "disabled": false, "builtin": true,
            "running": running.iter().filter(|j| j.worker_id.as_deref() == Some(jobs::BUILTIN_WORKER)).count(),
        }));
    }
    for w in state.db.workers().await? {
        let mut v = serde_json::to_value(&w).map_err(|e| bad(e.to_string()))?;
        v["builtin"] = json!(false);
        v["running"] = json!(running
            .iter()
            .filter(|j| j.worker_id.as_deref() == Some(w.id.as_str()))
            .count());
        out.push(v);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct AddWorkerBody {
    id: String,
    #[serde(default)]
    name: String,
}

/// Makes a worker and answers with its token, the only time it is shown.
async fn add_worker(State(state): State<Shared>, Json(b): Json<AddWorkerBody>) -> ApiResult {
    let (w, token) = workers_api::create_worker(&state, b.id.trim(), b.name.trim()).await?;
    Ok(Json(json!({"id": w.id, "name": w.name, "token": token})))
}

async fn revoke_worker(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    if !state.db.disable_worker(&id).await? {
        return Err(not_found("No such worker."));
    }
    Ok(Json(json!({"id": id, "disabled": true})))
}

async fn get_job(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let job = state
        .db
        .job(&id)
        .await?
        .ok_or_else(|| not_found("No such job."))?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

async fn ok_job(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let job = jobs::approve(&state, &id)
        .await?
        .ok_or_else(|| not_found("No such job."))?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

async fn cancel_job(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let job = jobs::cancel(&state, &id)
        .await?
        .ok_or_else(|| not_found("No such job."))?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

// ---- make page ----------------------------------------------------------------

/// The models the Make page offers: template name, label, whether it is heavy.
pub const MAKE_MODELS: [(&str, &str, bool); 3] = [
    ("sdxl-text2img", "SDXL Juggernaut", false),
    ("klein-text2img", "FLUX.2 klein", false),
    ("zimage-text2img", "Z-Image Turbo (heavy)", true),
];

/// Picture sizes by name.
pub fn size_for(name: &str) -> Option<(u32, u32)> {
    match name {
        "square" => Some((1024, 1024)),
        "portrait" => Some((832, 1216)),
        "landscape" => Some((1216, 832)),
        _ => None,
    }
}

#[derive(Deserialize)]
struct MakeBody {
    words: String,
    #[serde(default)]
    preset: String,
    model: Option<String>,
    size: Option<String>,
    seed: Option<u64>,
    #[serde(default)]
    side_view: bool,
}

async fn make(State(state): State<Shared>, Json(b): Json<MakeBody>) -> ApiResult {
    let preset = b.preset.trim().to_string();
    if !preset.is_empty() && !prompts::PRESETS.contains(&preset.as_str()) {
        return Err(bad("Unknown preset."));
    }
    if b.words.trim().is_empty() && preset.is_empty() {
        return Err(bad("Write what the picture should show, or pick a preset."));
    }
    let model = b.model.unwrap_or_else(|| "sdxl-text2img".into());
    if !MAKE_MODELS.iter().any(|(t, _, _)| *t == model) {
        return Err(bad("Pick one of the listed models."));
    }
    let (w, h) = size_for(b.size.as_deref().unwrap_or("square"))
        .ok_or_else(|| bad("Sizes are square, portrait and landscape."))?;
    let mut jobs = Vec::new();
    let seed = b.seed.unwrap_or_else(jobs::random_seed);
    let variants: Vec<bool> = if b.side_view && preset == "print3d" {
        vec![false, true]
    } else {
        vec![false]
    };
    for side in variants {
        let params = JobParams {
            template: model.clone(),
            prompt: prompts::make_prompt(&b.words, &preset, side),
            seed: Some(seed),
            width: Some(w),
            height: Some(h),
            label: if preset.is_empty() {
                None
            } else {
                Some(format!("{preset}{}", if side { "-side" } else { "" }))
            },
            ..Default::default()
        };
        jobs.push(jobs::submit(&state, kinds::TEXT2IMG, params).await?);
    }
    Ok(Json(json!(jobs)))
}

async fn make_models(State(state): State<Shared>) -> ApiResult {
    let list: Vec<Value> = MAKE_MODELS
        .iter()
        .filter(|(t, _, _)| state.templates.contains_key(*t))
        .map(|(t, label, heavy)| json!({"template": t, "label": label, "heavy": heavy}))
        .collect();
    Ok(Json(json!({
        "models": list,
        "upscale_models": UPSCALE_MODELS,
        "sizes": ["square", "portrait", "landscape"],
        "presets": prompts::PRESETS.iter().map(|p| json!({"id": p, "name": prompts::preset_name(p)})).collect::<Vec<_>>(),
    })))
}

// ---- edit tools -------------------------------------------------------------------

/// The upscale models mounted in the engine container.
pub const UPSCALE_MODELS: [&str; 2] =
    ["4x-UltraSharp.safetensors", "RealESRGAN_x4plus.safetensors"];

#[derive(Deserialize)]
struct BiggerBody {
    model: Option<String>,
}

async fn picture_or_404(state: &Shared, id: &str) -> Result<artlab_core::Asset, ApiError> {
    let a = state
        .db
        .asset(id)
        .await?
        .ok_or_else(|| not_found("No such picture."))?;
    if !a.mime.starts_with("image/") {
        return Err(bad("This only works on pictures."));
    }
    Ok(a)
}

async fn make_bigger(
    State(state): State<Shared>,
    Path(id): Path<String>,
    Json(b): Json<BiggerBody>,
) -> ApiResult {
    let a = picture_or_404(&state, &id).await?;
    let model = b.model.unwrap_or_else(|| UPSCALE_MODELS[0].into());
    if !UPSCALE_MODELS.contains(&model.as_str()) {
        return Err(bad("Pick 4x-UltraSharp or Real-ESRGAN."));
    }
    if a.width.unwrap_or(0) * a.height.unwrap_or(0) > 2_200_000 {
        return Err(bad(
            "This picture is already large; 4x would be too big for the card.",
        ));
    }
    let cid = state
        .db
        .asset_characters(&a.id)
        .await?
        .first()
        .map(|l| l.character_id.clone());
    let mut extra = serde_json::Map::new();
    extra.insert("upscale_model".into(), json!(model));
    let params = JobParams {
        template: "upscale-4x".into(),
        prompt: String::new(),
        refs: vec![a.id.clone()],
        character_id: cid,
        extra,
        ..Default::default()
    };
    let job = jobs::submit(&state, kinds::UPSCALE, params).await?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

async fn remove_bg(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let a = picture_or_404(&state, &id).await?;
    let cid = state
        .db
        .asset_characters(&a.id)
        .await?
        .first()
        .map(|l| l.character_id.clone());
    let params = JobParams {
        template: String::new(),
        prompt: String::new(),
        refs: vec![a.id.clone()],
        character_id: cid,
        ..Default::default()
    };
    let job = jobs::submit(&state, kinds::REMOVE_BG, params).await?;
    Ok(Json(
        serde_json::to_value(job).map_err(|e| bad(e.to_string()))?,
    ))
}

// ---- upload + archive -----------------------------------------------------------

/// Pictures from the phone: fields `character` (slug, optional) and one or more `file` parts.
async fn upload(State(state): State<Shared>, mut form: Multipart) -> ApiResult {
    let mut character: Option<artlab_core::Character> = None;
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    while let Some(field) = form
        .next_field()
        .await
        .map_err(|e| bad(format!("upload: {e}")))?
    {
        let name = field.name().unwrap_or("").to_string();
        if name == "character" {
            let slug = field.text().await.map_err(|e| bad(e.to_string()))?;
            if !slug.trim().is_empty() {
                character = Some(find_character(&state, slug.trim()).await?);
            }
        } else if name == "file" {
            let file_name = field.file_name().unwrap_or("picture").to_string();
            let bytes = field
                .bytes()
                .await
                .map_err(|e| bad(format!("upload: {e}")))?;
            if bytes.len() > 40 * 1024 * 1024 {
                return Err(bad("One picture is over 40 MB; make it smaller first."));
            }
            files.push((file_name, bytes.to_vec()));
        }
    }
    if files.is_empty() {
        return Err(bad("Pick at least one picture to upload."));
    }
    let mut out = Vec::new();
    for (file_name, bytes) in files {
        let mime = crate::assets::sniff_mime(&bytes, &file_name);
        if !mime.starts_with("image/") {
            return Err(bad(format!(
                "{file_name} is not a PNG, JPEG, WebP or GIF picture."
            )));
        }
        let added =
            characters::add_uploaded_picture(&state, character.as_ref(), &bytes, &file_name)
                .await?;
        out.push(json!({"id": added.id, "existed": false}));
    }
    Ok(Json(
        json!({"added": out, "character": character.map(|c| c.slug)}),
    ))
}

async fn archive(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    if !state.db.set_archived(&id, Some(now())).await? {
        return Err(not_found("No such picture."));
    }
    Ok(Json(json!({"id": id, "archived": true})))
}

async fn restore(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    if !state.db.set_archived(&id, None).await? {
        return Err(not_found("No such picture."));
    }
    Ok(Json(json!({"id": id, "archived": false})))
}

// ---- assets -----------------------------------------------------------------

#[derive(Deserialize)]
struct ListQuery {
    limit: Option<i64>,
    /// "1" or "true" lists the archive instead of the live pictures.
    archived: Option<String>,
}

async fn list_assets(State(state): State<Shared>, Query(q): Query<ListQuery>) -> ApiResult {
    let limit = q.limit.unwrap_or(200).clamp(1, 1000);
    let archived = matches!(q.archived.as_deref(), Some("1") | Some("true"));
    let assets = if archived {
        state.db.archived_assets(limit).await?
    } else {
        state.db.assets(limit).await?
    };
    let mut out = Vec::with_capacity(assets.len());
    for a in assets {
        let p = state.db.provenance(&a.id).await?;
        out.push(json!({
            "id": a.id, "kind": a.kind, "mime": a.mime, "width": a.width, "height": a.height,
            "created_at": a.created_at, "archived_at": a.archived_at,
            "source_kind": p.as_ref().map(|p| p.source_kind),
            "model": p.as_ref().and_then(|p| p.model.clone()),
            "prompt": p.as_ref().and_then(|p| p.prompt.clone()),
            "parents": p.as_ref().map(|p| p.parent_asset_ids.len()).unwrap_or(0),
        }));
    }
    Ok(Json(json!(out)))
}

async fn get_asset(State(state): State<Shared>, Path(id): Path<String>) -> ApiResult {
    let a = state
        .db
        .asset(&id)
        .await?
        .ok_or_else(|| not_found("No such picture."))?;
    let p = state.db.provenance(&id).await?;
    let l = state.db.licence(&id).await?;
    let mut chars = Vec::new();
    for l in state.db.asset_characters(&id).await? {
        if let Some(c) = state.db.character(&l.character_id).await? {
            chars.push(json!({"slug": c.slug, "name": c.name, "role": l.role, "step": l.step, "label": l.label, "chosen": l.chosen}));
        }
    }
    Ok(Json(json!({
        "asset": a, "provenance": p, "licence": l, "characters": chars
    })))
}

fn safe_serve_mime(mime: &str) -> (&str, bool) {
    let base = mime.split(';').next().unwrap_or("").trim();
    if [
        "text/html",
        "application/xhtml+xml",
        "image/svg+xml",
        "text/javascript",
        "application/javascript",
        "application/ecmascript",
        "text/xml",
        "application/xml",
    ]
    .iter()
    .any(|bad| base.eq_ignore_ascii_case(bad))
    {
        ("application/octet-stream", true)
    } else {
        (mime, false)
    }
}

fn asset_response(bytes: Vec<u8>, raw_mime: &str, fallback: &'static str) -> Response {
    let (served_mime, attachment) = safe_serve_mime(raw_mime);
    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(served_mime).unwrap_or(HeaderValue::from_static(fallback)),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=31536000, immutable"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    if attachment {
        headers.insert(
            header::CONTENT_DISPOSITION,
            HeaderValue::from_static("attachment"),
        );
    }
    (headers, bytes).into_response()
}

async fn file(State(state): State<Shared>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let a = state
        .db
        .asset(&id)
        .await?
        .ok_or_else(|| not_found("No such picture."))?;
    let bytes = tokio::fs::read(state.store.full_path(&a))
        .await
        .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("file missing: {e}")))?;
    Ok(asset_response(bytes, &a.mime, "application/octet-stream"))
}

async fn thumb(State(state): State<Shared>, Path(id): Path<String>) -> Result<Response, ApiError> {
    let a = state
        .db
        .asset(&id)
        .await?
        .ok_or_else(|| not_found("No such picture."))?;
    // a picture the thumbnailer cannot read is served as it is
    let (bytes, mime) = match state.store.thumb(&a).await {
        Ok(b) => (b, "image/webp".to_string()),
        Err(e) => {
            tracing::debug!("thumbnail for {id}: {e:#}; serving the full picture");
            let full = tokio::fs::read(state.store.full_path(&a))
                .await
                .map_err(|e| ApiError(StatusCode::NOT_FOUND, format!("file missing: {e}")))?;
            (full, a.mime.clone())
        }
    };
    Ok(asset_response(bytes, &mime, "image/webp"))
}

// ---- events -----------------------------------------------------------------

async fn events(State(state): State<Shared>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.events.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(|item| match item {
        Ok(ev) => {
            let name = match &ev {
                JobEvent::Job(_) => "job",
                JobEvent::Engines { .. } => "engines",
            };
            Event::default().event(name).json_data(&ev).ok().map(Ok)
        }
        Err(_) => None, // lagged: the page re-fetches on its own
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
}
