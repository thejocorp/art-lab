//! What the user does on the stream: start and close OBS, go live, record, switch scene or profile, set the key.

use super::obs::{self, ObsError};
use super::LiveState;
use crate::api::ApiError;
use axum::http::StatusCode;
use serde_json::json;

/// OBS's answer as a sentence for the page.
pub fn obs_err(e: ObsError) -> ApiError {
    match e {
        ObsError::NotOpen => {
            ApiError::new(StatusCode::CONFLICT, "OBS is not open. Start OBS first.")
        }
        e => ApiError::bad(e.to_string()),
    }
}

pub async fn obs_running(live: &LiveState) -> bool {
    live.runner.run(&["pgrep", "-x", "obs"]).await.ok
}

pub async fn start_obs(live: &LiveState) -> &'static str {
    if !obs_running(live).await {
        live.runner
            .spawn(&[&live.obs_launcher, "--minimize-to-tray"]);
    }
    "OBS is starting in the tray."
}

pub fn obs_window(live: &LiveState) {
    live.runner.spawn(&[&live.obs_launcher]);
}

pub async fn is_live(live: &LiveState) -> bool {
    let s = live.obs.safe("GetStreamStatus", json!({})).await;
    s.is_some_and(|s| s["outputActive"].as_bool() == Some(true))
}

/// Closes OBS in the background; refused while live.
pub async fn close_obs(live: &std::sync::Arc<LiveState>) -> Result<&'static str, ApiError> {
    if is_live(live).await {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "You are live. End the live first.",
        ));
    }
    let me = live.clone();
    tokio::spawn(async move { obs::quit_obs(me.runner.as_ref(), me.quit_step).await });
    Ok("OBS is closing.")
}

/// After the user's own End: OBS closes as soon as the stream has stopped, unless it records ("it used to work
/// perfectly when I close it obs closed also super fast"). An end made inside OBS still waits CLOSE_AFTER_LIVE.
pub async fn close_after_end(live: std::sync::Arc<LiveState>) {
    for _ in 0..20 {
        tokio::time::sleep(live.quit_step).await;
        let st = live.obs.safe("GetStreamStatus", json!({})).await;
        if st.is_some_and(|s| s["outputActive"].as_bool() == Some(true)) {
            continue;
        }
        let rec = live.obs.safe("GetRecordStatus", json!({})).await;
        if rec.is_some_and(|r| r["outputActive"].as_bool() == Some(true))
            || !obs_running(&live).await
        {
            return;
        }
        tracing::info!("live: ended by the user, closing OBS");
        obs::quit_obs(live.runner.as_ref(), live.quit_step).await;
        return;
    }
}

/// `go_live`, `end_live`, `rec_on`, `rec_off`.
pub async fn stream(live: &LiveState, action: &str) -> Result<&'static str, ApiError> {
    let (request, text) = match action {
        "go_live" => ("StartStream", "Going live..."),
        "end_live" => ("StopStream", "Live ended."),
        "rec_on" => ("StartRecord", "Recording started."),
        "rec_off" => ("StopRecord", "Recording saved in Videos/OBS."),
        _ => return Err(ApiError::bad("Unknown action.")),
    };
    live.obs.call(request, json!({})).await.map_err(obs_err)?;
    if matches!(action, "go_live" | "end_live") {
        live.chat.clear();
    }
    Ok(text)
}

pub async fn scene(live: &LiveState, name: &str) -> Result<(), ApiError> {
    if name.trim().is_empty() {
        return Err(ApiError::bad("Which scene?"));
    }
    live.obs
        .call("SetCurrentProgramScene", json!({"sceneName": name}))
        .await
        .map_err(obs_err)?;
    Ok(())
}

/// Switches the OBS profile (the canvas changes size) and fits the captures to it. Refused while live.
pub async fn profile(live: &LiveState, name: &str) -> Result<String, ApiError> {
    if name.trim().is_empty() {
        return Err(ApiError::bad("Which profile?"));
    }
    if is_live(live).await {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "You are live. End the live first.",
        ));
    }
    live.obs
        .call("SetCurrentProfile", json!({"profileName": name}))
        .await
        .map_err(obs_err)?;
    tokio::time::sleep(live.profile_wait).await; // OBS needs a moment to switch the canvas size
    live.cache.lock().unwrap().forget();
    obs::fit_captures(&live.obs).await.map_err(obs_err)?;
    super::layout::reapply(live).await; // the fit above stretched the layout's captures too
    Ok(format!("Switched profile to {name}."))
}

/// Saves the stream key in OBS (Twitch or YouTube) and returns the service name.
/// The key goes to OBS only: not into a response, not into a log.
pub async fn key(live: &LiveState, key: &str) -> Result<&'static str, ApiError> {
    let key = key.trim();
    if key.len() < 10 {
        return Err(ApiError::bad("That does not look like a stream key."));
    }
    let now = live.obs.safe("GetStreamServiceSettings", json!({})).await;
    let current = now
        .as_ref()
        .and_then(|s| s["streamServiceSettings"]["service"].as_str());
    let twitch =
        current.is_some_and(|s| s.to_lowercase().contains("twitch")) || key.starts_with("live_");
    let (service, name, server) = if twitch {
        (
            "Twitch",
            "Twitch",
            "rtmp://ingest.global-contribute.live-video.net/app",
        )
    } else {
        (
            "YouTube",
            "YouTube - RTMPS",
            "rtmps://a.rtmps.youtube.com:443/live2",
        )
    };
    live.obs
        .call(
            "SetStreamServiceSettings",
            json!({"streamServiceType": "rtmp_common",
                   "streamServiceSettings": {"service": name, "server": server, "key": key}}),
        )
        .await
        .map_err(obs_err)?;
    live.cache.lock().unwrap().forget();
    Ok(service)
}

// ---- Stream and Window ----------------

/// The scene that shows one window, and its window capture.
pub const WINDOW_SCENE: &str = "Show window";
const WINDOW_INPUT: &str = "Shown window";
/// The screen capture that is the game screen in "Stream"; Screen setup points it at another monitor.
const STREAM_SCREEN: &str = "Game Screen";
/// Remembers the monitor the user picked, so the pinning does not turn it back.
const SCREEN_FILE: &str = "stream_screen";

/// An open window: X id as `wmctrl` prints it (`0x04a00007`), program, title.
#[derive(Debug, PartialEq, serde::Serialize)]
pub struct Win {
    pub id: String,
    pub app: String,
    pub title: String,
}

/// `wmctrl -lx` lines: id, desktop, `instance.class`, host, title. Windows on every desktop (-1: panels, the
/// desktop itself) and OBS are left out.
pub fn parse_windows(out: &str) -> Vec<Win> {
    let field = |s: &str| -> (String, String) {
        let s = s.trim_start();
        let (a, b) = s.split_once(char::is_whitespace).unwrap_or((s, ""));
        (a.to_string(), b.to_string())
    };
    out.lines()
        .filter_map(|line| {
            let (id, rest) = field(line);
            let (desk, rest) = field(&rest);
            let (class, rest) = field(&rest);
            let (_host, title) = field(&rest);
            let app = class.rsplit_once('.').map_or(class.as_str(), |(_, c)| c);
            let skip = desk == "-1" || app.eq_ignore_ascii_case("obs") || app == "plasmashell";
            (id.starts_with("0x") && !skip).then(|| Win {
                id: id.clone(),
                app: app.to_string(),
                title: title.trim().to_string(),
            })
        })
        .collect()
}

pub(super) async fn list_windows(live: &LiveState) -> Result<Vec<Win>, ApiError> {
    let out = live.runner.run(&["wmctrl", "-lx"]).await;
    if !out.ok {
        return Err(ApiError::bad("Cannot list the windows."));
    }
    Ok(parse_windows(&out.stdout))
}

/// The open windows and the one the Window scene shows now.
pub async fn windows(live: &LiveState) -> Result<serde_json::Value, ApiError> {
    let wins = list_windows(live).await?;
    let now = live
        .obs
        .safe("GetInputSettings", json!({"inputName": WINDOW_INPUT}))
        .await;
    // OBS keeps `<decimal id>\r\n<title>\r\n<class>`
    let shown = now
        .as_ref()
        .and_then(|r| r["inputSettings"]["capture_window"].as_str())
        .and_then(|c| c.split("\r\n").next()?.parse::<u64>().ok())
        .map(|n| format!("0x{n:08x}"));
    Ok(json!({"windows": wins, "shown": shown}))
}

/// Shows window `id` in the Window scene and puts that scene on air.
pub async fn show_window(live: &LiveState, id: &str) -> Result<(), ApiError> {
    let want = id
        .strip_prefix("0x")
        .and_then(|h| u64::from_str_radix(h, 16).ok());
    let wins = list_windows(live).await?;
    let (Some(n), Some(w)) = (want, wins.iter().find(|w| w.id == id)) else {
        return Err(ApiError::bad("That window is closed."));
    };
    // Okular's toolbar stays off the stream
    let cut_top = if w.app.eq_ignore_ascii_case("okular") {
        76
    } else {
        0
    };
    live.obs
        .call(
            "SetInputSettings",
            json!({"inputName": WINDOW_INPUT, "inputSettings": {
                "capture_window": format!("{n}\r\n{}\r\n{}", w.title, w.app), "cut_top": cut_top}}),
        )
        .await
        .map_err(obs_err)?;
    scene(live, WINDOW_SCENE).await
}

/// The pinning map with the user's monitor choice in it.
pub fn screen_map(live: &LiveState) -> std::collections::BTreeMap<String, String> {
    let mut map = live.screen_of.clone();
    if let Ok(c) = std::fs::read_to_string(live.state_dir.join(SCREEN_FILE)) {
        if !c.trim().is_empty() {
            map.insert(STREAM_SCREEN.into(), c.trim().into());
        }
    }
    map
}

/// The monitors, with a short name each, and the one that is streamed.
pub async fn screens(live: &LiveState) -> Result<serde_json::Value, ApiError> {
    let list = obs::obs_screens(&live.obs).await.map_err(obs_err)?;
    let streamed = screen_map(live).remove(STREAM_SCREEN);
    let screens: Vec<_> = list
        .iter()
        .map(|s| {
            let name = live.screen_names.get(&s.connector).unwrap_or(&s.connector);
            json!({"connector": s.connector, "name": name, "w": s.w, "h": s.h, "x": s.x, "y": s.y})
        })
        .collect();
    Ok(json!({"screens": screens, "streamed": streamed}))
}

/// Streams monitor `connector`: points the game screen capture at it, shows all of it and puts Stream on air.
pub async fn set_screen(live: &LiveState, connector: &str) -> Result<String, ApiError> {
    let list = obs::obs_screens(&live.obs).await.map_err(obs_err)?;
    let Some(s) = list.iter().find(|s| s.connector == connector) else {
        return Err(ApiError::bad("That screen is not connected."));
    };
    // shortcut: no side crop, add one here when a wide game needs its sides cut
    live.obs
        .call(
            "SetInputSettings",
            json!({"inputName": STREAM_SCREEN, "inputSettings": {"screen": s.index, "cut_left": 0, "cut_right": 0}}),
        )
        .await
        .map_err(obs_err)?;
    std::fs::create_dir_all(&live.state_dir)
        .and_then(|_| std::fs::write(live.state_dir.join(SCREEN_FILE), connector))
        .map_err(|e| ApiError::bad(format!("Cannot keep the choice: {e}")))?;
    scene(live, "Stream").await?;
    let name = live
        .screen_names
        .get(connector)
        .map_or(connector, |n| n.as_str());
    Ok(format!("Streaming the {name} screen."))
}

/// The 5 s loop's share (only when Art Lab owns the loops): route calls, pin the screens, close OBS after a live.
pub async fn background_round(live: &std::sync::Arc<LiveState>, after: &mut obs::AfterLive) {
    super::calls::route(live).await; // also with OBS closed: the callers belong on the speaker then
    if !live.obs.up() {
        *after = obs::AfterLive::default(); // an OBS the user opens later must not be closed for an old live
    } else {
        match obs::pin_screens(&live.obs, &screen_map(live)).await {
            Ok(moved) if !moved.is_empty() => tracing::info!("live: OBS screens pinned: {moved:?}"),
            Ok(_) => {}
            Err(e) => tracing::debug!("live: pin screens: {e}"),
        }
        let st = live.obs.safe("GetStreamStatus", json!({})).await;
        let streaming = st
            .as_ref()
            .is_some_and(|s| s["outputActive"].as_bool() == Some(true));
        if streaming {
            let ms = st
                .as_ref()
                .and_then(|s| s["outputDuration"].as_u64())
                .unwrap_or(0);
            super::discord::went_live(live, ms);
            super::x::went_live(live, ms);
        }
        let rec = live.obs.safe("GetRecordStatus", json!({})).await;
        let recording = rec.is_some_and(|r| r["outputActive"].as_bool() == Some(true));
        if after.tick(streaming, recording, std::time::Instant::now()) && obs_running(live).await {
            tracing::info!("live: ended, closing OBS");
            let me = live.clone();
            tokio::spawn(async move { obs::quit_obs(me.runner.as_ref(), me.quit_step).await });
        }
    }
}
