//! The Live room: OBS, stream, voice and calls.
//! Nothing here runs unless `[live] enabled` is true and the server runs.

pub mod audio;
pub mod banners;
pub mod calls;
pub mod chat;
pub mod cmd;
pub mod discord;
pub mod eleven;
pub mod keys;
pub mod layout;
pub mod library;
pub mod music;
pub mod obs;
pub mod reel;
pub mod scenes;
pub mod schedule;
pub mod status;
pub mod twitch;
pub mod voice;
pub mod voicefx;
pub mod x;
pub mod youtube;

use crate::api::ApiError;
use crate::config::{expand_home, Config};
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use cmd::Runner;
use futures_util::stream::Stream;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

/// One server-sent event for the page: `status`, `levels` (more names come with later slices).
#[derive(Clone)]
pub struct LiveEvent {
    pub name: &'static str,
    pub data: Value,
}

pub struct LiveState {
    pub obs: Arc<obs::Obs>,
    pub runner: Arc<dyn Runner>,
    pub events: broadcast::Sender<LiveEvent>,
    obs_ws: String,
    obs_password_file: std::path::PathBuf,
    obs_launcher: String,
    screen_of: std::collections::BTreeMap<String, String>,
    screen_names: std::collections::BTreeMap<String, String>,
    languages: std::collections::BTreeMap<String, String>,
    state_dir: std::path::PathBuf,
    /// Art Lab's data folder: a kept local voice line is copied from its assets.
    data_dir: std::path::PathBuf,
    library_dir: std::path::PathBuf,
    speaker: String,
    pub music: music::Music,
    pub twitch: twitch::Twitch,
    /// For the speech maker's history; set by `with_db`.
    pub db: Option<artlab_db::Db>,
    http: reqwest::Client,
    minimax_url: String,
    minimax_key_file: std::path::PathBuf,
    eleven_url: String,
    eleven_key_file: std::path::PathBuf,
    voice_studio_file: std::path::PathBuf,
    raw_mic: String,
    discord_hosts: Vec<String>,
    youtube_auth: String,
    youtube_token: String,
    youtube_api: String,
    youtube_upload: String,
    reels_dir: std::path::PathBuf,
    reel_python: std::path::PathBuf,
    recordings_dir: std::path::PathBuf,
    pub calls: Mutex<calls::CallsState>,
    /// Mutes the user's mics while a speech plays on the stream (slice 10 uses it).
    pub mic_muter: audio::MicMuter,
    cache: Mutex<status::Cache>,
    pub chat: chat::Chat,
    chat_addr: String,
    /// Pause between the checks while OBS closes (a test sets it short).
    pub quit_step: Duration,
    /// How long OBS gets to switch the canvas after a profile change.
    pub profile_wait: Duration,
    /// The port the page is served on; Host and Origin must name it.
    port: u16,
    last_warned: Mutex<HashMap<&'static str, Instant>>,
}

impl LiveState {
    pub fn new(cfg: &Config, runner: Arc<dyn Runner>) -> Arc<Self> {
        Arc::new(Self::build(cfg, runner))
    }

    pub fn with_db(mut self, db: artlab_db::Db) -> Self {
        self.db = Some(db);
        self
    }

    pub fn build(cfg: &Config, runner: Arc<dyn Runner>) -> Self {
        let port = cfg
            .listen
            .rsplit(':')
            .next()
            .and_then(|p| p.parse().ok())
            .unwrap_or(8642);
        let obs = Arc::new(obs::Obs::new());
        Self {
            obs: obs.clone(),
            runner,
            events: broadcast::channel(64).0,
            obs_ws: cfg.live.obs_ws.clone(),
            obs_password_file: expand_home(&cfg.live.obs_password_file),
            obs_launcher: expand_home(&cfg.live.obs_launcher)
                .to_string_lossy()
                .into_owned(),
            screen_of: cfg.live.screen_of.clone(),
            screen_names: cfg.live.screen_names.clone(),
            languages: cfg.live.languages.clone(),
            state_dir: expand_home(&cfg.live.state_dir),
            data_dir: cfg.data_dir.clone(),
            library_dir: expand_home(&cfg.live.library_dir),
            speaker: cfg.live.speaker.clone(),
            twitch: twitch::Twitch::new(&cfg.live),
            db: None,
            http: reqwest::Client::new(),
            minimax_url: cfg.live.minimax_url.clone(),
            minimax_key_file: expand_home(&cfg.live.minimax_key_file),
            eleven_url: cfg.live.eleven_url.trim_end_matches('/').to_string(),
            eleven_key_file: expand_home(&cfg.live.eleven_key_file),
            voice_studio_file: expand_home(&cfg.live.voice_studio_file),
            raw_mic: cfg.live.raw_mic.clone(),
            discord_hosts: cfg.live.discord_hosts.clone(),
            youtube_auth: cfg.live.youtube_auth.clone(),
            youtube_token: cfg.live.youtube_token.clone(),
            youtube_api: cfg.live.youtube_api.trim_end_matches('/').to_string(),
            youtube_upload: cfg.live.youtube_upload.trim_end_matches('/').to_string(),
            reels_dir: expand_home(&cfg.live.reels_dir),
            reel_python: expand_home(&cfg.live.reel_python),
            recordings_dir: expand_home(&cfg.live.recordings_dir),
            music: music::Music::new(
                &expand_home(&cfg.live.state_dir),
                expand_home(&cfg.live.music_dir),
            ),
            calls: Mutex::default(),
            mic_muter: audio::MicMuter::new(obs.clone()),
            cache: Mutex::default(),
            chat: chat::Chat::default(),
            chat_addr: cfg.live.twitch_chat.clone(),
            quit_step: Duration::from_millis(500),
            profile_wait: Duration::from_millis(500),
            port,
            last_warned: Mutex::new(HashMap::new()),
        }
    }

    /// Art Lab runs the background loops unless `state_dir/owner` names another program that runs them; then
    /// Art Lab only reads. A click from the page is always allowed.
    pub fn owns_loops(&self) -> bool {
        std::fs::read_to_string(self.state_dir.join("owner"))
            .map_or(true, |s| matches!(s.trim(), "" | "art_lab"))
    }

    /// The OBS connect loop and the ticker that feeds the page.
    pub fn spawn(self: &Arc<Self>) -> Vec<tokio::task::JoinHandle<()>> {
        let obs = tokio::spawn(self.obs.clone().run(
            self.obs_ws.clone(),
            self.obs_password_file.clone(),
            self.runner.clone(),
        ));
        let me = self.clone();
        let tick = tokio::spawn(async move {
            let mut last = None;
            let mut n = 0u64;
            loop {
                n += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
                let levels = me.obs.levels();
                if me.obs.up() && !levels.is_empty() {
                    let _ = me.events.send(LiveEvent {
                        name: "levels",
                        data: json!(levels),
                    });
                }
                if n.is_multiple_of(5) {
                    let s = status::collect(&me).await;
                    if last.as_ref() != Some(&s) {
                        let _ = me.events.send(LiveEvent {
                            name: "status",
                            data: json!(s),
                        });
                        last = Some(s);
                    }
                }
            }
        });
        let me = self.clone();
        let rounds = tokio::spawn(async move {
            let mut after = obs::AfterLive::default();
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if me.owns_loops() {
                    scenes::background_round(&me, &mut after).await;
                    music::round(&me).await;
                    twitch::round(&me).await;
                }
            }
        });
        // planned posts go out whoever owns the other loops: only Art Lab has a schedule, so nothing posts twice
        let mut tasks = vec![obs, tick, rounds, tokio::spawn(schedule::run(self.clone()))];
        if !self.chat_addr.is_empty() {
            tasks.push(tokio::spawn(chat::run(
                self.clone(),
                self.chat_addr.clone(),
            )));
        }
        tasks
    }

    fn warn_once(&self, why: &'static str, peer: Option<IpAddr>) {
        let mut seen = self.last_warned.lock().unwrap();
        if seen
            .get(why)
            .is_none_or(|t| t.elapsed() > Duration::from_secs(60))
        {
            seen.insert(why, Instant::now());
            tracing::warn!("live: refused a request ({why}) from {peer:?}");
        }
    }
}

/// Why a request to the Live room must be refused, or None. The peer must be this PC, Host stops DNS
/// rebinding, Origin and Sec-Fetch-Site stop other websites.
pub fn refuse(
    peer: Option<IpAddr>,
    host: Option<&str>,
    origin: Option<&str>,
    site: Option<&str>,
    port: u16,
) -> Option<&'static str> {
    if !peer.is_some_and(|ip| ip.to_canonical().is_loopback()) {
        return Some("peer");
    }
    let names = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.is_some_and(|h| names.iter().any(|n| n == h)) {
        return Some("host");
    }
    if origin.is_some_and(|o| !names.iter().any(|n| o == format!("http://{n}"))) {
        return Some("origin");
    }
    if matches!(site, Some("cross-site" | "same-site")) {
        return Some("site");
    }
    None
}

async fn guard(State(live): State<Arc<LiveState>>, req: Request, next: Next) -> Response {
    let (peer, why) = {
        // borrowed in a block: a &Request held across the await would make this future not Send
        let peer = req
            .extensions()
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let h = |n: &str| req.headers().get(n).and_then(|v| v.to_str().ok());
        (
            peer,
            refuse(peer, h("host"), h("origin"), h("sec-fetch-site"), live.port),
        )
    };
    if let Some(why) = why {
        live.warn_once(why, peer);
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "The Live room answers only on the Art Lab computer itself.",
        )
        .into_response();
    }
    next.run(req).await
}

pub fn router(live: Arc<LiveState>) -> Router {
    Router::new()
        .route("/api/live/status", get(get_status))
        .route("/api/live/events", get(events))
        .route("/api/live/obs", post(obs_action))
        .route("/api/live/stream", post(stream_action))
        .route("/api/live/scene", post(set_scene))
        .route("/api/live/preview", get(get_preview))
        .route("/api/live/chat", get(get_chat).post(chat_say))
        .route("/api/live/banners", get(get_banners))
        .route("/api/live/banner", post(set_banner))
        .route("/api/live/layout", get(get_layout).post(set_layout))
        .route("/api/live/piece", post(set_piece))
        .route("/api/live/windows", get(get_windows))
        .route("/api/live/window", post(set_window))
        .route("/api/live/screens", get(get_screens))
        .route("/api/live/screen", post(set_screen))
        .route("/api/live/profile", post(set_profile))
        .route("/api/live/key", post(set_key))
        .route("/api/live/mic", post(set_mic))
        .route("/api/live/music", get(get_music).patch(patch_music))
        .route("/api/live/music/next", post(next_music))
        .route("/api/live/twitch", get(get_twitch))
        .route("/api/live/twitch/drafts", post(add_draft))
        .route("/api/live/twitch/drafts/{game}", put(put_draft))
        .route("/api/live/twitch/sync", post(sync_twitch))
        .route(
            "/api/live/twitch/token",
            post(set_twitch_token).delete(delete_twitch_token),
        )
        .route("/api/live/speech/text", post(speech_text))
        .route("/api/live/speech/voices", get(speech_voices))
        .route("/api/live/speech/languages", get(speech_languages))
        .route("/api/live/voice", get(voice_view).post(voice_set))
        .route("/api/live/discord", get(discord_view).post(discord_set))
        .route("/api/live/discord/test", post(discord_test))
        .route("/api/live/x", get(x_view).post(x_set))
        .route("/api/live/x/check", post(x_check))
        .route("/api/live/x/post", post(x_post))
        .route("/api/live/schedule", get(schedule_view).post(schedule_add))
        .route("/api/live/schedule/{id}", delete(schedule_remove))
        .route("/api/live/keys", get(keys_view))
        .route("/api/live/keys/{platform}", post(keys_set))
        .route("/api/live/youtube", get(youtube_view).post(youtube_set))
        .route("/api/live/youtube/connect", post(youtube_connect))
        .route("/api/live/youtube/callback", post(youtube_callback))
        .route("/api/live/youtube/reels", get(youtube_reels))
        .route("/api/live/youtube/upload", post(youtube_upload))
        .route("/api/live/reel", get(reel_view).post(reel_build))
        .route(
            "/api/live/voice/check",
            get(voice_check_view).post(voice_check),
        )
        .route("/api/live/voice/check/play", post(voice_check_play))
        .route("/api/live/dictate", post(dictate))
        .route("/api/live/moments", get(moments))
        .route("/api/live/speech/eleven", post(speech_eleven))
        .route("/api/live/speech/history", get(speech_history))
        .route("/api/live/library", get(library_list))
        .route("/api/live/library/file", get(library_file))
        .route("/api/live/library/keep", post(library_keep))
        .route("/api/live/library/music", post(library_music))
        .route("/api/live/library/move", post(library_move))
        .route("/api/live/library/open", post(library_open))
        .route("/api/live/calls", post(set_calls))
        .route("/api/live/calls/private", post(set_private))
        .layer(middleware::from_fn_with_state(live.clone(), guard))
        // the work board's steps are on stream anyway and nothing changes through this route, so another PC's
        // browser may read it; everything else stays on this PC only
        .route("/api/live/work", get(work_board))
        .with_state(live)
}

async fn get_status(State(live): State<Arc<LiveState>>) -> Json<status::Status> {
    Json(status::collect(&live).await)
}

/// Open pages (the Live room, the work board) reload themselves when this differs from what they saw before, so a
/// deploy never needs a window reopened.
// shortcut: the server's start time stands for the build, so any restart reloads open pages once; fine while restarts are deploys
static BUILD: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    t.as_millis().to_string()
});

async fn events(
    State(live): State<Arc<LiveState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let first = Event::default()
        .event("status")
        .json_data(status::collect(&live).await)
        .expect("status is JSON");
    let rest = BroadcastStream::new(live.events.subscribe()).filter_map(|item| {
        let ev = item.ok()?; // lagged: the next tick sends the whole state again
        Event::default()
            .event(ev.name)
            .json_data(&ev.data)
            .ok()
            .map(Ok)
    });
    let hello = Event::default().event("hello").data(BUILD.as_str());
    Sse::new(tokio_stream::iter([Ok(hello), Ok(first)]).chain(rest))
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[derive(Deserialize)]
struct ActionBody {
    action: String,
}

async fn obs_action(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<ActionBody>,
) -> Result<Json<Value>, ApiError> {
    match body.action.as_str() {
        "start" => Ok(Json(json!({"text": scenes::start_obs(&live).await}))),
        "window" => {
            scenes::obs_window(&live);
            Ok(Json(json!({})))
        }
        "close" => Ok(Json(json!({"text": scenes::close_obs(&live).await?}))),
        _ => Err(ApiError::bad("Unknown action.")),
    }
}

async fn stream_action(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<ActionBody>,
) -> Result<Json<Value>, ApiError> {
    let text = scenes::stream(&live, &body.action).await?;
    if body.action == "end_live" {
        tokio::spawn(scenes::close_after_end(live.clone()));
    }
    Ok(Json(json!({ "text": text })))
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

async fn set_scene(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<NameBody>,
) -> Result<Json<Value>, ApiError> {
    scenes::scene(&live, &body.name).await?;
    Ok(Json(json!({})))
}

/// What the stream shows now, as a small JPEG data URL: the board's picture, asked every 2 s while the page shows.
async fn get_preview(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    let cur = live
        .obs
        .call("GetCurrentProgramScene", json!({}))
        .await
        .map_err(scenes::obs_err)?;
    let shot = live
        .obs
        .call(
            "GetSourceScreenshot",
            json!({"sourceName": cur["currentProgramSceneName"], "imageFormat": "jpg",
                "imageWidth": 960, "imageCompressionQuality": 70}),
        )
        .await
        .map_err(scenes::obs_err)?;
    Ok(Json(json!({"img": shot["imageData"]})))
}

async fn get_chat(State(live): State<Arc<LiveState>>) -> Json<Vec<chat::Line>> {
    Json(live.chat.recent())
}

async fn get_banners(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(banners::view(&live).await)
}

async fn set_banner(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<banners::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(banners::set(&live, body).await?))
}

async fn get_layout(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(layout::view(&live).await?))
}

async fn set_layout(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<layout::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(layout::set(&live, body).await?))
}

async fn set_piece(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<layout::PieceReq>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(layout::piece(&live, body).await?))
}

async fn get_windows(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(scenes::windows(&live).await?))
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

async fn set_window(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<IdBody>,
) -> Result<Json<Value>, ApiError> {
    scenes::show_window(&live, &body.id).await?;
    Ok(Json(json!({})))
}

async fn get_screens(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(scenes::screens(&live).await?))
}

#[derive(Deserialize)]
struct ScreenBody {
    connector: String,
}

async fn set_screen(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<ScreenBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"text": scenes::set_screen(&live, &body.connector).await?}),
    ))
}

async fn set_profile(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<NameBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"text": scenes::profile(&live, &body.name).await?}),
    ))
}

/// The body is read as plain JSON, not into a typed struct: a wrong type would put the key into
/// the rejection text.
async fn set_key(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let key = body["key"].as_str().unwrap_or_default();
    Ok(Json(json!({"service": scenes::key(&live, key).await?})))
}

#[derive(Deserialize)]
struct MicBody {
    mode: String,
}

/// `normal`, `effect` or `mute`. A hand pick ends a private talk.
async fn set_mic(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<MicBody>,
) -> Result<Json<Value>, ApiError> {
    let mode = match body.mode.as_str() {
        "normal" => audio::MicMode::Normal,
        "effect" => audio::MicMode::Effect,
        "mute" => audio::MicMode::Muted,
        _ => return Err(ApiError::bad("The mic can be normal, effect or mute.")),
    };
    calls::set_mic(&live, mode).await?;
    Ok(Json(json!({})))
}

async fn get_music(State(live): State<Arc<LiveState>>) -> Json<Value> {
    let files: Vec<String> = live
        .music
        .files()
        .iter()
        .filter_map(|f| Some(f.file_stem()?.to_string_lossy().into_owned()))
        .collect();
    let mut v = json!(live.music.view());
    v["files"] = json!(files);
    Json(v)
}

async fn patch_music(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<music::Patch>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(music::patch(&live, body).await?)))
}

async fn next_music(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    music::next(&live)?;
    Ok(Json(json!({})))
}

async fn get_twitch(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(live.twitch.view_full().await)
}

#[derive(Deserialize)]
struct DraftBody {
    #[serde(default)]
    title: String,
    #[serde(default)]
    tags: String,
    #[serde(default)]
    reset: bool,
    name: Option<String>,
}

#[derive(Deserialize)]
struct AddBody {
    name: String,
    /// The setup whose game, title and tags the new one starts with.
    from: String,
}

async fn add_draft(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<AddBody>,
) -> Result<Json<Value>, ApiError> {
    let change = twitch::DraftChange::Add {
        name: b.name,
        from: b.from,
    };
    Ok(Json(live.twitch.save_draft("", change)?))
}

async fn put_draft(
    State(live): State<Arc<LiveState>>,
    Path(game): Path<String>,
    Json(b): Json<DraftBody>,
) -> Result<Json<Value>, ApiError> {
    let change = if b.reset {
        twitch::DraftChange::Reset
    } else {
        twitch::DraftChange::Set {
            title: b.title,
            tags: b.tags,
            name: b.name,
        }
    };
    Ok(Json(live.twitch.save_draft(&game, change)?))
}

#[derive(Deserialize)]
struct SyncBody {
    game: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    tags: String,
    /// The game detector asks; a manual Sync always sends.
    #[serde(default)]
    auto: bool,
}

async fn sync_twitch(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<SyncBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        live.twitch.sync(&b.game, &b.title, &b.tags, b.auto).await?,
    ))
}

/// Plain JSON, not a typed struct: a wrong type would put the token into the rejection text.
async fn set_twitch_token(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    let login = live
        .twitch
        .connect(body["token"].as_str().unwrap_or_default())
        .await?;
    Ok(Json(json!({"login": login})))
}

async fn delete_twitch_token(State(live): State<Arc<LiveState>>) -> Json<Value> {
    live.twitch.disconnect();
    Json(json!({}))
}

#[derive(Deserialize)]
struct SpeechTextBody {
    mode: String,
    text: String,
    lang: String,
}

async fn speech_text(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<SpeechTextBody>,
) -> Result<Json<Value>, ApiError> {
    let (text, usd) = voice::speech_text(&live, &b.mode, &b.text, &b.lang).await?;
    Ok(Json(json!({"text": text, "usd": usd})))
}

async fn voice_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(voicefx::view(&live).await)
}

async fn voice_set(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<voicefx::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(voicefx::set(&live, b).await?))
}

#[derive(serde::Deserialize)]
struct CheckBody {
    label: String,
}

#[derive(serde::Deserialize)]
struct PlayBody {
    src: String,
}

async fn voice_check_play(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<PlayBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(voicefx::check_play(&live, &b.src).await?))
}

#[derive(serde::Deserialize)]
struct DictateBody {
    action: String,
}

async fn dictate(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<DictateBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(voicefx::dictate(&live, &b.action).await?))
}

/// Good moments of the user's recordings for the Reel Builder: `<state>/moments.json`, written by the content catalogue
/// (a list of {id, recording, start, end, title, why}); an empty list when there is none yet.
async fn moments(State(live): State<Arc<LiveState>>) -> Json<Value> {
    let list: Value = std::fs::read_to_string(live.state_dir.join("moments.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .filter(|v: &Value| v.is_array())
        .unwrap_or_else(|| json!([]));
    Json(list)
}

async fn voice_check_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(voicefx::check_view(&live))
}

async fn voice_check(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<CheckBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(voicefx::check(&live, &b.label).await?))
}

#[derive(serde::Deserialize)]
struct SayBody {
    text: String,
}

async fn discord_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(discord::view(&live))
}

async fn discord_set(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<discord::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(discord::set(&live, b)?))
}

async fn discord_test(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(discord::test(&live).await?))
}

async fn x_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(x::view(&live))
}

async fn x_set(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<x::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(x::set(&live, b)?))
}

async fn x_check(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(x::check(&live).await?))
}

async fn x_post(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<x::Post>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(x::post(&live, b).await?))
}

async fn schedule_view(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(schedule::view(&live)?))
}

async fn schedule_add(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<schedule::Add>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(schedule::add(&live, b)?))
}

async fn schedule_remove(
    State(live): State<Arc<LiveState>>,
    Path(id): Path<u64>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(schedule::remove(&live, id)?))
}

async fn keys_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(keys::view(&live))
}

async fn keys_set(
    State(live): State<Arc<LiveState>>,
    axum::extract::Path(platform): axum::extract::Path<String>,
    Json(b): Json<serde_json::Map<String, Value>>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(keys::set(&live, &platform, b)?))
}

async fn youtube_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(youtube::view(&live))
}

async fn youtube_set(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<youtube::Set>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(youtube::set(&live, b)?))
}

async fn youtube_connect(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(youtube::connect(&live)?))
}

async fn youtube_callback(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<youtube::Back>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(youtube::callback(&live, b).await?))
}

async fn youtube_reels(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(youtube::reels(&live))
}

async fn youtube_upload(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<youtube::Upload>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(youtube::upload(&live, b).await?))
}

async fn reel_view(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(reel::view(&live).await)
}

async fn reel_build(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<reel::Build>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(reel::build(&live, b).await?))
}

async fn chat_say(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<SayBody>,
) -> Result<Json<Value>, ApiError> {
    live.twitch.say(&b.text).await?;
    Ok(Json(json!({"ok": true})))
}

/// The work board's lanes (/work.html): one JSON file per agent in <state>/work/, written by work-step.
async fn work_board(State(live): State<Arc<LiveState>>) -> impl axum::response::IntoResponse {
    let mut lanes: Vec<Value> = std::fs::read_dir(live.state_dir.join("work"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    lanes.sort_by(|a, b| a["agent"].as_str().cmp(&b["agent"].as_str()));
    ([("x-artlab-build", BUILD.as_str())], Json(json!(lanes)))
}

async fn speech_languages(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(json!(live.languages.iter().collect::<Vec<_>>()))
}

async fn speech_voices(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(eleven::voices(&live).await?))
}

#[derive(Deserialize)]
struct ElevenBody {
    text: String,
    voice: String,
    /// The Voice folder of the library the line goes to ("" = General).
    #[serde(default)]
    folder: String,
    /// A short name for the line's file ("" = its first words).
    #[serde(default)]
    name: String,
}

async fn speech_eleven(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<ElevenBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        eleven::say(&live, &b.text, &b.voice, &b.folder, &b.name).await?,
    ))
}

async fn library_list(State(live): State<Arc<LiveState>>) -> Json<Value> {
    Json(library::list(&live))
}

/// The library folder in the file manager, for the user to drag songs and sounds in.
async fn library_open(State(live): State<Arc<LiveState>>) -> Json<Value> {
    library::list(&live);
    live.runner
        .spawn(&["xdg-open", &live.library_dir.to_string_lossy()]);
    Json(json!({}))
}

#[derive(Deserialize)]
struct LibraryPath {
    path: String,
}

async fn library_file(
    State(live): State<Arc<LiveState>>,
    axum::extract::Query(q): axum::extract::Query<LibraryPath>,
) -> Result<Response, ApiError> {
    let (mime, data) = library::file(&live, &q.path)?;
    Ok(([(axum::http::header::CONTENT_TYPE, mime)], data).into_response())
}

#[derive(Deserialize)]
struct MoveBody {
    path: String,
    /// The Voice area the line goes to; a new name makes the area.
    folder: String,
}

async fn library_move(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<MoveBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"path": library::move_line(&live.library_dir, &b.path, &b.folder)?}),
    ))
}

async fn library_music(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<LibraryPath>,
) -> Result<Json<music::MusicView>, ApiError> {
    let song = library::song(&live, &b.path)?;
    Ok(Json(music::play_song(&live, song).await?))
}

#[derive(Deserialize)]
struct KeepBody {
    asset: String,
    #[serde(default)]
    folder: String,
    #[serde(default)]
    text: String,
}

async fn library_keep(
    State(live): State<Arc<LiveState>>,
    Json(b): Json<KeepBody>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        library::keep(&live, &b.asset, &b.folder, &b.text).await?,
    ))
}

async fn speech_history(State(live): State<Arc<LiveState>>) -> Result<Json<Value>, ApiError> {
    let db = live
        .db
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "No database."))?;
    Ok(Json(json!(db.prompt_history(20).await?)))
}

#[derive(Deserialize)]
struct OnBody {
    #[serde(alias = "on_stream")]
    on: bool,
}

async fn set_calls(State(live): State<Arc<LiveState>>, Json(body): Json<OnBody>) -> Json<Value> {
    calls::set_on_stream(&live, body.on).await;
    Json(json!({"calls": live.calls.lock().unwrap().view()}))
}

async fn set_private(
    State(live): State<Arc<LiveState>>,
    Json(body): Json<OnBody>,
) -> Result<Json<Value>, ApiError> {
    calls::private_talk(&live, body.on).await?;
    Ok(Json(json!({"calls": live.calls.lock().unwrap().view()})))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LO: Option<IpAddr> = Some(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    const H: Option<&str> = Some("127.0.0.1:8642");
    const O: Option<&str> = Some("http://127.0.0.1:8642");

    #[test]
    fn guard_matrix() {
        let lan: Option<IpAddr> = Some("192.168.1.7".parse().unwrap());
        let nb: Option<IpAddr> = Some("100.64.0.7".parse().unwrap());
        let v6: Option<IpAddr> = Some("::1".parse().unwrap());
        let mapped: Option<IpAddr> = Some("::ffff:127.0.0.1".parse().unwrap());
        assert_eq!(refuse(LO, H, None, Some("none"), 8642), None);
        assert_eq!(refuse(LO, H, O, Some("same-origin"), 8642), None);
        assert_eq!(
            refuse(
                LO,
                Some("localhost:8642"),
                Some("http://localhost:8642"),
                None,
                8642
            ),
            None
        );
        assert_eq!(refuse(v6, H, None, None, 8642), None);
        assert_eq!(refuse(mapped, H, None, None, 8642), None);
        assert_eq!(refuse(lan, H, None, None, 8642), Some("peer"));
        assert_eq!(refuse(nb, H, O, None, 8642), Some("peer"));
        assert_eq!(refuse(None, H, None, None, 8642), Some("peer"));
        assert_eq!(
            refuse(LO, Some("evil.com:8642"), None, None, 8642),
            Some("host")
        );
        assert_eq!(
            refuse(LO, Some("192.168.1.20:8642"), None, None, 8642),
            Some("host")
        );
        assert_eq!(
            refuse(LO, Some("127.0.0.1:9999"), None, None, 8642),
            Some("host")
        );
        assert_eq!(refuse(LO, None, None, None, 8642), Some("host"));
        assert_eq!(
            refuse(LO, H, Some("https://evil.com"), None, 8642),
            Some("origin")
        );
        assert_eq!(refuse(LO, H, Some("null"), None, 8642), Some("origin"));
        assert_eq!(
            refuse(LO, H, Some("http://127.0.0.1:1"), None, 8642),
            Some("origin")
        );
        assert_eq!(refuse(LO, H, O, Some("cross-site"), 8642), Some("site"));
        assert_eq!(refuse(LO, H, O, Some("same-site"), 8642), Some("site"));
    }
}
