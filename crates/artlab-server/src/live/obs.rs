//! One lasting obs-websocket v5 client: connect loop, sha256 auth, requests by id, levels, events.

use super::cmd::Runner;
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message;

/// General | Scenes | Outputs | InputVolumeMeters.
const SUBSCRIPTIONS: u64 = 1 | (1 << 2) | (1 << 6) | (1 << 16);
const STEP: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ObsError {
    #[error("OBS is not open")]
    NotOpen,
    #[error("OBS did not answer")]
    Timeout,
    #[error("OBS closed the connection")]
    Dropped,
    /// OBS answered "no"; the text is OBS's own reason.
    #[error("{0}")]
    Refused(String),
}

/// An event from OBS other than the volume meters.
#[derive(Debug, Clone)]
pub struct ObsEvent {
    pub kind: String,
    pub data: Value,
}

pub struct Obs {
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    waiting: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
    levels: Mutex<BTreeMap<String, f64>>,
    proc: AtomicBool,
    events: broadcast::Sender<ObsEvent>,
    /// How long a request waits for its answer.
    pub timeout: Duration,
    /// Pause before the next connect try after a drop.
    pub retry: Duration,
}

/// The `authentication` string of obs-websocket v5 (docs "Creating an authentication string").
pub fn auth_string(password: &str, salt: &str, challenge: &str) -> String {
    let b64 = base64::engine::general_purpose::STANDARD;
    let secret = b64.encode(Sha256::digest(format!("{password}{salt}")));
    b64.encode(Sha256::digest(format!("{secret}{challenge}")))
}

/// The password from obs-websocket's config.json (`server_password`), or a file holding only the password.
pub fn read_password(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => v["server_password"].as_str().map(str::to_string),
        Err(_) => Some(text.trim().to_string()),
    }
}

/// Peak of the loudest channel in dB, -100 for silence.
fn peak_db(channels: &Value) -> f64 {
    let peak = channels
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|ch| ch.get(1)?.as_f64())
        .fold(0.0, f64::max);
    if peak > 0.0 {
        (20.0 * peak.log10() * 10.0).round() / 10.0
    } else {
        -100.0
    }
}

impl Obs {
    pub fn new() -> Self {
        Self {
            out: Mutex::new(None),
            waiting: Mutex::new(HashMap::new()),
            next: AtomicU64::new(0),
            levels: Mutex::new(BTreeMap::new()),
            proc: AtomicBool::new(false),
            events: broadcast::channel(64).0,
            timeout: Duration::from_secs(6),
            retry: Duration::from_secs(1),
        }
    }

    /// Connected and identified.
    pub fn up(&self) -> bool {
        self.out.lock().unwrap().is_some()
    }

    /// An `obs` process exists (checked every 2 s by the connect loop).
    pub fn process_running(&self) -> bool {
        self.proc.load(Ordering::Relaxed)
    }

    pub fn levels(&self) -> BTreeMap<String, f64> {
        self.levels.lock().unwrap().clone()
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ObsEvent> {
        self.events.subscribe()
    }

    /// One request; the answer's `responseData` or OBS's reason.
    pub async fn call(&self, kind: &str, data: Value) -> Result<Value, ObsError> {
        let tx = self.out.lock().unwrap().clone().ok_or(ObsError::NotOpen)?;
        let id = (self.next.fetch_add(1, Ordering::Relaxed) + 1).to_string();
        let (done, answer) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id.clone(), done);
        let msg =
            json!({"op": 6, "d": {"requestType": kind, "requestId": id, "requestData": data}});
        let result = if tx.send(msg.to_string()).is_err() {
            Err(ObsError::NotOpen)
        } else {
            match tokio::time::timeout(self.timeout, answer).await {
                Err(_) => Err(ObsError::Timeout),
                Ok(Err(_)) => Err(ObsError::Dropped),
                Ok(Ok(d)) => Ok(d),
            }
        };
        self.waiting.lock().unwrap().remove(&id);
        let d = result?;
        let st = &d["requestStatus"];
        if st["result"].as_bool() == Some(true) {
            Ok(d.get("responseData").cloned().unwrap_or_else(|| json!({})))
        } else {
            Err(ObsError::Refused(match st["comment"].as_str() {
                Some(c) if !c.is_empty() => c.to_string(),
                _ => format!("OBS said no (code {})", st["code"]),
            }))
        }
    }

    /// `call` that turns any failure into None.
    pub async fn safe(&self, kind: &str, data: Value) -> Option<Value> {
        self.call(kind, data).await.ok()
    }

    /// The connect loop: while an `obs` process exists, keep one connection; start over after a drop.
    pub async fn run(
        self: Arc<Self>,
        addr: String,
        password_file: PathBuf,
        runner: Arc<dyn Runner>,
    ) {
        loop {
            let alive = runner.run(&["pgrep", "-x", "obs"]).await.ok;
            self.proc.store(alive, Ordering::Relaxed);
            if !alive {
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            match self.session(&addr, &password_file).await {
                Ok(()) => tracing::info!("live: OBS connection ended"),
                Err(e) => tracing::info!("live: OBS connection: {e}"),
            }
            self.out.lock().unwrap().take();
            self.levels.lock().unwrap().clear();
            self.waiting.lock().unwrap().clear(); // drops the senders: waiting calls fail
            tokio::time::sleep(self.retry).await;
        }
    }

    async fn session(&self, addr: &str, password_file: &Path) -> Result<(), String> {
        let mut req = format!("ws://{addr}/")
            .into_client_request()
            .map_err(|e| e.to_string())?;
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            "obswebsocket.json".parse().unwrap(),
        );
        let (mut ws, _) = tokio::time::timeout(STEP, tokio_tungstenite::connect_async(req))
            .await
            .map_err(|_| "connect timed out".to_string())?
            .map_err(|e| e.to_string())?;

        let hello = read_json(&mut ws).await?;
        let mut ident = json!({"rpcVersion": 1, "eventSubscriptions": SUBSCRIPTIONS});
        if let Some(a) = hello["d"].get("authentication") {
            let pw = read_password(password_file).ok_or("OBS needs a password and none is set")?;
            ident["authentication"] = auth_string(
                &pw,
                a["salt"].as_str().unwrap_or_default(),
                a["challenge"].as_str().unwrap_or_default(),
            )
            .into();
        }
        ws.send(Message::text(json!({"op": 1, "d": ident}).to_string()))
            .await
            .map_err(|e| e.to_string())?;
        if read_json(&mut ws).await?["op"] != 2 {
            return Err("OBS did not accept the password".into());
        }

        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        *self.out.lock().unwrap() = Some(tx);
        tracing::info!("live: OBS connected");
        loop {
            tokio::select! {
                msg = ws.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) { self.handle(v) }
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(()),
                    Some(Ok(_)) => {} // ping/pong are answered by the library
                    Some(Err(e)) => return Err(e.to_string()),
                },
                Some(s) = rx.recv() => ws.send(Message::text(s)).await.map_err(|e| e.to_string())?,
            }
        }
    }

    fn handle(&self, msg: Value) {
        let d = &msg["d"];
        match msg["op"].as_i64() {
            Some(7) => {
                let id = d["requestId"].as_str().unwrap_or_default();
                if let Some(w) = self.waiting.lock().unwrap().remove(id) {
                    let _ = w.send(d.clone());
                }
            }
            Some(5) if d["eventType"] == "InputVolumeMeters" => {
                let lv = d["eventData"]["inputs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| {
                        Some((
                            i["inputName"].as_str()?.to_string(),
                            peak_db(&i["inputLevelsMul"]),
                        ))
                    })
                    .collect();
                *self.levels.lock().unwrap() = lv;
            }
            Some(5) => {
                let _ = self.events.send(ObsEvent {
                    kind: d["eventType"].as_str().unwrap_or_default().to_string(),
                    data: d["eventData"].clone(),
                });
            }
            _ => {}
        }
    }
}

impl Default for Obs {
    fn default() -> Self {
        Self::new()
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn read_json(ws: &mut Ws) -> Result<Value, String> {
    loop {
        match tokio::time::timeout(STEP, ws.next()).await {
            Err(_) => return Err("OBS did not answer the handshake".into()),
            Ok(Some(Ok(Message::Text(t)))) => {
                return serde_json::from_str(t.as_str()).map_err(|e| e.to_string())
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
                return Err("closed during handshake".into())
            }
            Ok(Some(Err(e))) => return Err(e.to_string()),
            Ok(Some(Ok(_))) => {}
        }
    }
}

// ---- OBS helpers that belong to the connection ---------------------------------------------------

/// One screen in OBS's list: its number there, its connector and where it sits on the desktop.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ObsScreen {
    pub index: i64,
    pub connector: String,
    pub w: i64,
    pub h: i64,
    pub x: i64,
    pub y: i64,
}

/// `DP-6 (3440x1440 @ 0,0)` (an item name of OBS's screen list) -> (`DP-6`, [w, h, x, y]).
fn screen_item(item: &str) -> Option<(&str, [i64; 4])> {
    let (name, rest) = item.split_once(" (")?;
    let (size, at) = rest.strip_suffix(')')?.split_once(" @ ")?;
    let (w, h) = size.split_once('x')?;
    let (x, y) = at.split_once(',')?;
    let n = |v: &str| v.trim().parse::<i64>().ok();
    (!name.contains(' ')).then_some(())?;
    Some((name, [n(w)?, n(h)?, n(x)?, n(y)?]))
}

/// OBS's screen list.
pub async fn obs_screens(obs: &Obs) -> Result<Vec<ObsScreen>, ObsError> {
    let r = obs
        .call(
            "GetInputPropertiesListPropertyItems",
            json!({"inputName": "Area capture", "propertyName": "screen"}),
        )
        .await?;
    Ok(r["propertyItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|it| {
            let (c, [w, h, x, y]) = screen_item(it["itemName"].as_str()?)?;
            Some(ObsScreen {
                index: it["itemValue"].as_i64()?,
                connector: c.to_string(),
                w,
                h,
                x,
                y,
            })
        })
        .collect())
}

/// Points the fixed captures at their connectors. OBS renumbers the screens when a game starts, and the next
/// settings change would then aim the game capture at the second screen. Only a changed number is set: each set restarts
/// the capture. Returns what was set.
pub async fn pin_screens(
    obs: &Obs,
    screen_of: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, i64>, ObsError> {
    let index: HashMap<String, i64> = obs_screens(obs)
        .await?
        .into_iter()
        .map(|s| (s.connector, s.index))
        .collect();
    let mut moved = BTreeMap::new();
    for (input, conn) in screen_of {
        let Some(&want) = index.get(conn) else {
            continue;
        };
        let now = obs
            .call("GetInputSettings", json!({"inputName": input}))
            .await?["inputSettings"]["screen"]
            .as_i64()
            .unwrap_or(0);
        if now != want {
            obs.call(
                "SetInputSettings",
                json!({"inputName": input, "inputSettings": {"screen": want}}),
            )
            .await?;
            moved.insert(input.clone(), want);
        }
    }
    Ok(moved)
}

/// Fits every screen and window capture to the canvas (after a profile switch the canvas is 1920x1080 or
/// 2560x1440). Keeps each capture's crop.
pub async fn fit_captures(obs: &Obs) -> Result<(), ObsError> {
    let vs = obs.call("GetVideoSettings", json!({})).await?;
    let scenes = obs.call("GetSceneList", json!({})).await?;
    for sc in scenes["scenes"].as_array().into_iter().flatten() {
        let scene = &sc["sceneName"];
        let items = obs
            .call("GetSceneItemList", json!({"sceneName": scene}))
            .await?;
        for it in items["sceneItems"].as_array().into_iter().flatten() {
            if matches!(
                it["inputKind"].as_str(),
                Some("xshm_input" | "xcomposite_input")
            ) {
                obs.call(
                    "SetSceneItemTransform",
                    json!({"sceneName": scene, "sceneItemId": it["sceneItemId"], "sceneItemTransform": {
                        "positionX": 0, "positionY": 0, "alignment": 5,
                        "boundsType": "OBS_BOUNDS_SCALE_INNER", "boundsAlignment": 0,
                        "boundsWidth": vs["baseWidth"], "boundsHeight": vs["baseHeight"]}}),
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// Label -> id of the entries in a dbusmenu `GetLayout` answer (`(1, {'label': <'Exit'>, ...}, ...)`).
pub fn parse_menu(layout: &str) -> BTreeMap<String, i64> {
    layout
        .split('(')
        .filter_map(|seg| {
            let (id, rest) = seg.split_once(", {")?;
            let label = rest
                .split('}')
                .next()?
                .split("'label': <'")
                .nth(1)?
                .split("'>")
                .next()?;
            Some((label.to_string(), id.parse().ok()?))
        })
        .collect()
}

/// OBS's tray menu: (dbus name, label -> id), or None when OBS is not in the tray.
async fn tray_menu(runner: &dyn Runner) -> Option<(String, BTreeMap<String, i64>)> {
    let pid = runner.run(&["pgrep", "-x", "obs"]).await.stdout;
    let pid = pid.split_whitespace().next()?;
    let items = runner
        .run(&[
            "qdbus6",
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher.RegisteredStatusNotifierItems",
        ])
        .await
        .stdout;
    for item in items.split_whitespace() {
        let bus = item.split('/').next()?;
        let owner = runner
            .run(&[
                "qdbus6",
                "org.freedesktop.DBus",
                "/",
                "org.freedesktop.DBus.GetConnectionUnixProcessID",
                bus,
            ])
            .await
            .stdout;
        if owner.trim() == pid {
            let layout = runner
                .run(&[
                    "gdbus",
                    "call",
                    "--session",
                    "-d",
                    bus,
                    "-o",
                    "/MenuBar",
                    "-m",
                    "com.canonical.dbusmenu.GetLayout",
                    "--",
                    "0",
                    "-1",
                    "[\"label\"]",
                ])
                .await
                .stdout;
            return Some((bus.to_string(), parse_menu(&layout)));
        }
    }
    None
}

async fn click(runner: &dyn Runner, bus: &str, id: i64) {
    let id = id.to_string();
    runner
        .run(&[
            "gdbus",
            "call",
            "--session",
            "-d",
            bus,
            "-o",
            "/MenuBar",
            "-m",
            "com.canonical.dbusmenu.Event",
            "--",
            &id,
            "clicked",
            "<int32 0>",
            "0",
        ])
        .await;
}

/// Closes OBS properly. OBS 30.2 ignores Exit and Ctrl+C while it sits hidden in the tray since its start
/// so its window is shown for a moment first, then the tray menu's Exit runs (scenes are
/// saved, the voice chain stops with it). SIGINT only as the last try; never a kill. True when OBS is gone.
pub async fn quit_obs(runner: &dyn Runner, step: Duration) -> bool {
    match tray_menu(runner).await {
        Some((bus, ids)) if ids.contains_key("Exit") => {
            if let Some(&show) = ids.get("Show") {
                click(runner, &bus, show).await;
                tokio::time::sleep(step * 8 / 5).await;
            }
            click(runner, &bus, ids["Exit"]).await;
        }
        _ => {
            runner.run(&["pkill", "-INT", "-x", "obs"]).await;
        }
    }
    for _ in 0..20 {
        tokio::time::sleep(step).await;
        if !runner.run(&["pgrep", "-x", "obs"]).await.ok {
            return true;
        }
    }
    tracing::warn!("live: OBS did not close by itself; sent Ctrl+C");
    runner.run(&["pkill", "-INT", "-x", "obs"]).await;
    false
}

/// OBS closes this long after a live ended.
pub const CLOSE_AFTER_LIVE: Duration = Duration::from_secs(20);

/// Decides when to close OBS after a live. Never while recording; a new live within the wait keeps it open.
#[derive(Default)]
pub struct AfterLive {
    was: bool,
    ended: Option<Instant>,
}

impl AfterLive {
    /// Called every 5 s; true when OBS should close now.
    pub fn tick(&mut self, streaming: bool, recording: bool, now: Instant) -> bool {
        if streaming {
            self.was = true;
            self.ended = None;
        } else if self.was && !recording {
            let ended = *self.ended.get_or_insert(now);
            if now.duration_since(ended) >= CLOSE_AFTER_LIVE {
                self.was = false;
                self.ended = None;
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_string_matches_the_protocol_example() {
        // the obs-websocket protocol doc, "Creating an authentication string"
        assert_eq!(
            auth_string(
                "supersecretpassword",
                "lM1GncleQOaCu9lT1yeUZhFYnqhsLLP1G5lAGo3ixaI=",
                "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY="
            ),
            "1Ct943GAT+6YQUUX47Ia/ncufilbe6+oD6lY+5kaCu4="
        );
    }

    #[test]
    fn levels_are_db_of_the_loudest_channel() {
        assert_eq!(peak_db(&json!([[0.1, 0.1, 0.1], [0.5, 0.1, 0.1]])), -20.0);
        assert_eq!(peak_db(&json!([[0.0, 0.0, 0.0]])), -100.0);
        assert_eq!(peak_db(&json!([])), -100.0);
    }

    #[test]
    fn menu_labels_and_screen_names_parse() {
        let layout = "(uint32 4, (0, {'children-display': <'submenu'>}, [<(1, {'label': <'Hide'>}, @av [])>, <(7, {'label': <'Exit'>, 'x': <1>}, @av [])>]))";
        assert_eq!(
            parse_menu(layout),
            BTreeMap::from([("Hide".to_string(), 1), ("Exit".to_string(), 7)])
        );
        assert!(parse_menu("garbage").is_empty());
        assert_eq!(
            screen_item("DP-6 (3440x1440 @ 0,0)"),
            Some(("DP-6", [3440, 1440, 0, 0]))
        );
        assert_eq!(
            screen_item("DP-1-4 (2560x1440 @ -2560,0)"),
            Some(("DP-1-4", [2560, 1440, -2560, 0]))
        );
        assert_eq!(screen_item("Screen 1"), None);
        assert_eq!(screen_item("My screen (3440x1440 @ 0,0)"), None);
    }

    #[test]
    fn obs_closes_20_s_after_a_live_ended_never_while_recording() {
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let mut a = AfterLive::default();
        assert!(!a.tick(false, false, at(0))); // never was live
        assert!(!a.tick(true, false, at(1)));
        assert!(!a.tick(false, false, at(5))); // ended
        assert!(!a.tick(false, false, at(24))); // 19 s
        assert!(!a.tick(true, false, at(25))); // a new live within the wait keeps OBS open
        assert!(!a.tick(false, false, at(30)));
        assert!(!a.tick(false, true, at(60))); // recording: not now
        assert!(a.tick(false, false, at(60))); // recording over, wait over
        assert!(!a.tick(false, false, at(61))); // once only
        assert!(!a.tick(false, false, at(100)));
    }

    #[test]
    fn password_from_config_json_or_plain_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("config.json");
        std::fs::write(&a, r#"{"server_port":4455,"server_password":"abc"}"#).unwrap();
        assert_eq!(read_password(&a).as_deref(), Some("abc"));
        let b = dir.path().join("plain");
        std::fs::write(&b, "xyz\n").unwrap();
        assert_eq!(read_password(&b).as_deref(), Some("xyz"));
        assert_eq!(read_password(&dir.path().join("none")), None);
    }
}
