//! Art Lab server: axum app, scheduler, workers, engines.

pub mod api;
pub mod assets;
pub mod auth;
pub mod builtin;
pub mod card;
pub mod characters;
pub mod config;
pub mod control;
pub mod jobs;
pub mod keeper_gate;
pub mod live;
pub mod scheduler;
pub mod shelf;
pub mod state;
pub mod stock;
pub mod thumbs;
pub mod web;
pub mod workers_api;

use anyhow::{Context, Result};
use artlab_core::{ChatEngine, EngineControl, ImageEngine, JobKinds, VoiceEngine};
use artlab_db::Db;
use axum::Router;
use config::Config;
use state::{AppState, Shared};
use std::sync::Arc;

/// Builds the shared state with the given engines (real or fake) and no tools helper.
pub async fn build_state(
    cfg: Config,
    chat: Arc<dyn ChatEngine>,
    image: Arc<dyn ImageEngine>,
) -> Result<Shared> {
    build_state_with_tools(cfg, chat, image, Arc::new(control::NoControl)).await
}

/// The job kinds the config points at, or the six built-in ones.
pub fn load_kinds(cfg: &Config) -> Result<JobKinds> {
    match &cfg.jobkinds_file {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("read job kinds {}", path.display()))?;
            let kinds = JobKinds::from_toml(&text)
                .map_err(|e| anyhow::anyhow!("{e}"))
                .with_context(|| format!("job kinds file {}", path.display()))?;
            tracing::info!(
                "job kinds from {}: {}",
                path.display(),
                kinds
                    .all()
                    .iter()
                    .map(|k| k.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            Ok(kinds)
        }
        None => Ok(JobKinds::builtin()),
    }
}

/// Builds the shared state with the given engines and the tools helper (rembg),
/// and no voice engine.
pub async fn build_state_with_tools(
    cfg: Config,
    chat: Arc<dyn ChatEngine>,
    image: Arc<dyn ImageEngine>,
    tools: Arc<dyn EngineControl>,
) -> Result<Shared> {
    build_state_with_voice(cfg, chat, image, Arc::new(control::NoVoice), tools).await
}

/// Builds the shared state with all engines: chat, image, voice and the tools helper (rembg).
pub async fn build_state_with_voice(
    cfg: Config,
    chat: Arc<dyn ChatEngine>,
    image: Arc<dyn ImageEngine>,
    voice: Arc<dyn VoiceEngine>,
    tools: Arc<dyn EngineControl>,
) -> Result<Shared> {
    std::fs::create_dir_all(&cfg.data_dir)?;
    std::fs::create_dir_all(cfg.previews_dir())?;
    std::fs::create_dir_all(cfg.incoming_dir())?;
    let kinds = load_kinds(&cfg)?;
    let db = Db::open(&cfg.db_path()).await?;
    let store = assets::Store::new(&cfg.data_dir, &cfg.assets_dir())?;
    let (events, _) = tokio::sync::broadcast::channel(256);
    let lease = card::LeaseGate::new(
        db.clone(),
        chat.clone(),
        image.clone(),
        voice.clone(),
        kinds.clone(),
        events.clone(),
        cfg.lease_ttl_secs,
    );
    let gate = keeper_gate::build_gate(&cfg, lease, kinds.clone()).await;
    let live = cfg.live.enabled.then(|| {
        Arc::new(
            live::LiveState::build(&cfg, Arc::new(live::cmd::SystemRunner)).with_db(db.clone()),
        )
    });
    Ok(Arc::new(AppState {
        cfg,
        db,
        store,
        chat,
        image,
        voice,
        tools,
        kinds,
        gate,
        events,
        live,
        wake: tokio::sync::Notify::new(),
        claim_wake: tokio::sync::Notify::new(),
        handover_pending: std::sync::atomic::AtomicBool::new(false),
        last_activity: std::sync::atomic::AtomicI64::new(artlab_core::now()),
        templates: state::builtin_templates(),
        login_failures: std::sync::Mutex::new((0, 0)),
    }))
}

/// The real engines behind the helper, and the helper itself for tools.
pub struct RealEngines {
    pub chat: Arc<dyn ChatEngine>,
    pub image: Arc<dyn ImageEngine>,
    pub voice: Arc<dyn VoiceEngine>,
    pub tools: Arc<dyn EngineControl>,
}

pub fn real_engines(cfg: &Config) -> RealEngines {
    let control: Arc<dyn EngineControl> = match control::HelperControl::new(&cfg.engine_helper) {
        Some(h) => Arc::new(h),
        None => Arc::new(control::NoControl),
    };
    let chat = adapter_llamacpp::LlamaCpp::new(&cfg.heretic_url, control.clone());
    let comfy_url = if cfg.comfy_url.trim().is_empty() {
        None
    } else {
        Some(cfg.comfy_url.clone())
    };
    let image = adapter_comfyui::ComfyUi::new(comfy_url, control.clone());
    let voice = adapter_voicelab::VoiceLab::new(&cfg.voicelab_url, control.clone());
    RealEngines {
        chat: Arc::new(chat),
        image: Arc::new(image),
        voice: Arc::new(voice),
        tools: control,
    }
}

/// The whole app: API + worker contract + page.
pub fn app(state: Shared) -> Router {
    let live = state.live.clone().map(live::router);
    let app = api::router(state.clone()).merge(workers_api::router(state));
    match live {
        Some(l) => app.merge(l),
        None => app,
    }
    .merge(web::router())
    .layer(axum::middleware::from_fn(same_origin_mutations))
    .layer(axum::middleware::from_fn(security_headers))
}

async fn security_headers(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        axum::http::header::X_CONTENT_TYPE_OPTIONS,
        axum::http::HeaderValue::from_static("nosniff"),
    );
    h.insert(
        axum::http::header::REFERRER_POLICY,
        axum::http::HeaderValue::from_static("same-origin"),
    );
    // SAMEORIGIN lets the built-in /paint/ editor iframe work while blocking external clickjacking.
    h.insert(
        axum::http::header::X_FRAME_OPTIONS,
        axum::http::HeaderValue::from_static("SAMEORIGIN"),
    );
    res
}

fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    if let Some(rest) = authority.strip_prefix('[') {
        if let Some((host, tail)) = rest.split_once(']') {
            return (host, tail.strip_prefix(':'));
        }
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, Some(port)),
        _ => (authority, None),
    }
}

fn is_loopback_host(host: &str) -> bool {
    matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "::1"
    )
}

fn same_authority(origin: &str, host: &str) -> bool {
    let Some(after_scheme) = origin
        .strip_prefix("http://")
        .or_else(|| origin.strip_prefix("https://"))
    else {
        return false;
    };
    let origin_auth = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    if origin_auth.eq_ignore_ascii_case(host) {
        return true;
    }
    let (oh, op) = split_host_port(origin_auth);
    let (hh, hp) = split_host_port(host);
    is_loopback_host(oh) && is_loopback_host(hh) && op == hp
}

async fn same_origin_mutations(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    use axum::http::{header, Method, StatusCode};
    use axum::response::IntoResponse;

    if matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        let headers = req.headers();
        let cross_site = headers
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.eq_ignore_ascii_case("cross-site"));
        if cross_site {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(serde_json::json!({"error": "Cross-origin request rejected."})),
            )
                .into_response();
        }
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let host = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            if host.is_empty() || !same_authority(origin, host) {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(serde_json::json!({"error": "Cross-origin request rejected."})),
                )
                    .into_response();
            }
        }
    }
    next.run(req).await
}

/// The background tasks: the scheduler and, when switched on, the built-in worker.
pub struct Workers(Vec<tokio::task::JoinHandle<()>>);

impl Workers {
    pub fn abort(&self) {
        for h in &self.0 {
            h.abort();
        }
    }
}

/// Starts the scheduler and the built-in worker.
pub fn spawn_worker(state: Shared) -> Workers {
    let mut handles = vec![tokio::spawn(scheduler::run(state.clone()))];
    if state.cfg.builtin_worker {
        handles.push(tokio::spawn(builtin::run(state.clone())));
    }
    if let Some(live) = &state.live {
        handles.extend(live.spawn());
    }
    Workers(handles)
}

/// Makes thumbnails for pictures that have none yet (older imports), in the background.
pub fn spawn_thumb_catch_up(state: Shared) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let items = match state.db.assets(100_000).await {
            Ok(list) => list
                .into_iter()
                .map(|a| {
                    let full = state.store.full_path(&a);
                    (a, full)
                })
                .collect(),
            Err(e) => {
                tracing::warn!("thumbnail catch-up: {e}");
                return;
            }
        };
        let made = thumbs::catch_up(&state.cfg.data_dir, items).await;
        if made > 0 {
            tracing::info!("made {made} thumbnails for older pictures");
        }
    })
}
