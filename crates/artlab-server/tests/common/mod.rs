//! A fake obs-websocket v5 server: answers Hello, checks the Identify auth, answers requests from a
//! scripted map, can drop the connection, and records every request. No real OBS involved.
#![allow(dead_code, clippy::result_large_err)] // the callback type is tungstenite's

use artlab_server::live::obs::auth_string;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{broadcast, Notify};
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};
use tokio_tungstenite::tungstenite::Message;

pub struct FakeObs {
    pub addr: String,
    /// Every request `d` object received, in order.
    pub requests: Arc<Mutex<Vec<Value>>>,
    /// The `authentication` string of each Identify received (None when it sent none).
    pub identifies: Arc<Mutex<Vec<Option<String>>>>,
    /// requestType -> responseData. Missing types answer "no".
    pub answers: Arc<Mutex<HashMap<String, Value>>>,
    pub connections: Arc<AtomicUsize>,
    /// Input mutes: SetInputMute stores, GetInputMute reads (unknown inputs are open).
    pub mutes: Arc<Mutex<HashMap<String, bool>>>,
    kill: Arc<Notify>,
    push: broadcast::Sender<String>,
}

impl FakeObs {
    /// `password`: Some = ask for auth with this password.
    pub async fn start(password: Option<&str>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let me = Self {
            addr: listener.local_addr().unwrap().to_string(),
            requests: Default::default(),
            identifies: Default::default(),
            answers: Default::default(),
            connections: Default::default(),
            mutes: Default::default(),
            kill: Default::default(),
            push: broadcast::channel(16).0,
        };
        let mutes = me.mutes.clone();
        let (req, ids, ans, conns, kill, push) = (
            me.requests.clone(),
            me.identifies.clone(),
            me.answers.clone(),
            me.connections.clone(),
            me.kill.clone(),
            me.push.clone(),
        );
        let password = password.map(str::to_string);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (req, ids, ans, conns, kill, mut pushed) = (
                    req.clone(),
                    ids.clone(),
                    ans.clone(),
                    conns.clone(),
                    kill.clone(),
                    push.subscribe(),
                );
                let (password, mutes) = (password.clone(), mutes.clone());
                tokio::spawn(async move {
                    // OBS answers the sub-protocol the client asked for
                    let cb = |_: &Request, mut r: Response| {
                        r.headers_mut().insert(
                            "Sec-WebSocket-Protocol",
                            "obswebsocket.json".parse().unwrap(),
                        );
                        Ok(r)
                    };
                    let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(tcp, cb).await else {
                        return;
                    };
                    conns.fetch_add(1, Ordering::SeqCst);
                    let (salt, challenge) = ("c2FsdHNhbHQ=", "Y2hhbGxlbmdl");
                    let mut hello = json!({"obsWebSocketVersion": "5.5.0", "rpcVersion": 1});
                    if password.is_some() {
                        hello["authentication"] = json!({"salt": salt, "challenge": challenge});
                    }
                    ws.send(Message::text(json!({"op": 0, "d": hello}).to_string()))
                        .await
                        .unwrap();
                    let Some(Ok(Message::Text(t))) = ws.next().await else {
                        return;
                    };
                    let ident: Value = serde_json::from_str(t.as_str()).unwrap();
                    let got = ident["d"]["authentication"].as_str().map(str::to_string);
                    ids.lock().unwrap().push(got.clone());
                    let want = password.as_deref().map(|p| auth_string(p, salt, challenge));
                    if got != want {
                        let _ = ws.close(None).await;
                        return;
                    }
                    ws.send(Message::text(
                        json!({"op": 2, "d": {"negotiatedRpcVersion": 1}}).to_string(),
                    ))
                    .await
                    .unwrap();
                    let (late_tx, mut late_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                    loop {
                        tokio::select! {
                            _ = kill.notified() => return, // dropped without a close frame
                            Ok(p) = pushed.recv() => ws.send(Message::text(p)).await.unwrap(),
                            Some(s) = late_rx.recv() => ws.send(Message::text(s)).await.unwrap(),
                            m = ws.next() => {
                                let Some(Ok(Message::Text(t))) = m else { return };
                                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                                if v["op"] != 6 { continue }
                                let d = v["d"].clone();
                                req.lock().unwrap().push(d.clone());
                                let kind = d["requestType"].as_str().unwrap().to_string();
                                // "Type:target" (target = inputName or sceneName) beats "Type"
                                let rd = &d["requestData"];
                                let target = rd["inputName"].as_str().or(rd["sceneName"].as_str());
                                let name = rd["inputName"].as_str().unwrap_or_default().to_string();
                                let reply = if kind == "SetInputMute" {
                                    mutes.lock().unwrap().insert(name, rd["inputMuted"] == true);
                                    json!({"result": true, "code": 100, "data": {}})
                                } else if kind == "GetInputMute" {
                                    let m = mutes.lock().unwrap().get(&name).copied().unwrap_or(false);
                                    json!({"result": true, "code": 100, "data": {"inputMuted": m}})
                                } else {
                                    let ans = ans.lock().unwrap();
                                    let hit = target
                                        .and_then(|t| ans.get(&format!("{kind}:{t}")))
                                        .or(ans.get(&kind));
                                    match hit {
                                        // an answer may echo the request data
                                        Some(a) if a == "echo" => json!({"result": true, "code": 100, "echo": d["requestData"]}),
                                        Some(a) => json!({"result": true, "code": 100, "data": a}),
                                        None => json!({"result": false, "code": 600, "comment": "no such request"}),
                                    }
                                };
                                if kind == "Hang" { continue }
                                let mut out = json!({"op": 7, "d": {
                                    "requestType": kind, "requestId": d["requestId"],
                                    "requestStatus": {"result": reply["result"], "code": reply["code"], "comment": reply["comment"]},
                                }});
                                if reply["result"] == true {
                                    out["d"]["responseData"] = if reply["echo"].is_null() { reply["data"].clone() } else { reply["echo"].clone() };
                                }
                                // "delay_ms" in the request data answers late, so answers come out of order
                                let delay = d["requestData"]["delay_ms"].as_u64().unwrap_or(0);
                                let tx = late_tx.clone();
                                tokio::spawn(async move {
                                    tokio::time::sleep(Duration::from_millis(delay)).await;
                                    let _ = tx.send(out.to_string());
                                });
                            }
                        }
                    }
                });
            }
        });
        me
    }

    pub fn answer(&self, kind: &str, data: Value) {
        self.answers.lock().unwrap().insert(kind.into(), data);
    }

    /// Cuts every open connection without a close frame.
    pub fn drop_connections(&self) {
        self.kill.notify_waiters();
    }

    /// Sends a raw message (an event) to every open connection.
    pub fn push(&self, msg: Value) {
        let _ = self.push.send(msg.to_string());
    }

    /// The requestTypes received so far, in order.
    pub fn kinds(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .map(|r| r["requestType"].as_str().unwrap().to_string())
            .collect()
    }

    /// The requests of one type, in order.
    pub fn of(&self, kind: &str) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["requestType"] == kind)
            .cloned()
            .collect()
    }
}

use artlab_server::config::Config;
use artlab_server::live::cmd::{Output, RecordingRunner};
use artlab_server::live::{router, LiveState};
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;

pub struct Room {
    pub base: String,
    pub port: u16,
    pub runner: Arc<RecordingRunner>,
    /// What `pgrep -x obs` answers.
    pub alive: Arc<AtomicBool>,
    pub http: reqwest::Client,
    pub live: Arc<LiveState>,
    /// What other commands print: (command line prefix, stdout). Unlisted commands fail.
    pub script: Arc<Mutex<Vec<(String, String)>>>,
}

/// A server with the Live router only. `obs_ws` is where the client looks for OBS; `background`
/// starts the ticker and the loops too (off: only the connection, so the requests stay countable).
pub async fn room(obs_ws: &str, connect_info: bool, background: bool) -> Room {
    room_with(obs_ws, connect_info, background, |_| {}).await
}

/// `room` with a say over the config (paths, speaker, ...).
pub async fn room_with(
    obs_ws: &str,
    connect_info: bool,
    background: bool,
    tweak: impl FnOnce(&mut Config),
) -> Room {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut cfg = Config {
        listen: format!("127.0.0.1:{port}"),
        ..Config::default()
    };
    cfg.live.enabled = true;
    cfg.live.obs_ws = obs_ws.into();
    cfg.live.obs_password_file = "/nonexistent".into();
    cfg.live.obs_launcher = "/opt/obs".into();
    cfg.live.twitch_chat = String::new(); // no network in tests
                                          // never the user's real ~/.config/artlab/live (music.json, banners.json, drafts): a test reads or writes its own
    cfg.live.state_dir = tempfile::tempdir()
        .unwrap()
        .keep()
        .to_string_lossy()
        .into_owned();
    cfg.live.library_dir = tempfile::tempdir()
        .unwrap()
        .keep()
        .to_string_lossy()
        .into_owned();
    // the screens and stream setups the tests use; the shipped defaults have none and one
    cfg.live.screen_of = [("Game Screen", "DP-6"), ("Second Screen", "DP-1-4")]
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .into();
    cfg.live.screen_names = [("DP-6", "Main"), ("DP-1-4", "Side")]
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .into();
    cfg.live.setups = [
        (
            "chess",
            "♟️ Chess",
            "743",
            "Chess",
            "♟️ | Chess | Live | ♟️",
            "English, Chess",
        ),
        (
            "art",
            "🎨 Art",
            "509660",
            "Art",
            "🎨 | Drawing | Live | 🎨",
            "English, Art, Drawing",
        ),
        (
            "painting",
            "🖌️ Painting",
            "509660",
            "Art",
            "🖌️ | Painting | Live | 🖌️",
            "English, Art, Painting",
        ),
        (
            "music",
            "🎵 Music",
            "26936",
            "Music",
            "🎵 | Music | Live | 🎵",
            "English, Music",
        ),
        (
            "talk",
            "💬 Talk",
            "509658",
            "Just Chatting",
            "💬 | Talk | Live | 💬",
            "English, Talk",
        ),
        (
            "irl",
            "📍 IRL",
            "509672",
            "IRL",
            "📍 | Out and about | Live | 📍",
            "English, IRL",
        ),
    ]
    .map(|(key, name, game_id, game_name, title, tags)| {
        let setup = artlab_server::config::StreamSetup {
            name: name.into(),
            game_id: game_id.into(),
            game_name: game_name.into(),
            title: title.into(),
            tags: tags.into(),
        };
        (key.to_string(), setup)
    })
    .into();
    tweak(&mut cfg);
    let alive = Arc::new(AtomicBool::new(false));
    let a = alive.clone();
    let script: Arc<Mutex<Vec<(String, String)>>> = Default::default();
    let sc = script.clone();
    let runner = Arc::new(RecordingRunner::new(move |argv| {
        if argv[0] == "pgrep" {
            return Output {
                ok: a.load(Ordering::SeqCst),
                stdout: String::new(),
            };
        }
        let line = argv.join(" ");
        let hit = sc
            .lock()
            .unwrap()
            .iter()
            .find(|(p, _)| line.starts_with(p.as_str()))
            .cloned();
        hit.map(|(_, stdout)| Output { ok: true, stdout })
            .unwrap_or_default()
    }));
    let db = artlab_db::Db::open_memory().await.unwrap();
    let mut live = LiveState::build(&cfg, runner.clone()).with_db(db);
    live.quit_step = Duration::from_millis(1);
    live.profile_wait = Duration::from_millis(1);
    let live = Arc::new(live);
    if background {
        std::mem::forget(live.spawn());
    } else {
        tokio::spawn(
            live.obs
                .clone()
                .run(obs_ws.into(), "/nonexistent".into(), runner.clone()),
        );
    }
    let app = router(live.clone());
    if connect_info {
        tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            .unwrap()
        });
    } else {
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    }
    Room {
        base: format!("http://127.0.0.1:{port}"),
        port,
        runner,
        alive,
        http: reqwest::Client::new(),
        live,
        script,
    }
}

impl Room {
    /// Makes a command (by prefix of its command line) print `stdout`.
    pub fn say(&self, prefix: &str, stdout: &str) {
        let mut s = self.script.lock().unwrap();
        s.retain(|(p, _)| p != prefix);
        s.push((prefix.into(), stdout.into()));
    }

    pub async fn status(&self) -> Value {
        self.http
            .get(format!("{}/api/live/status", self.base))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap()
    }

    pub async fn wait_status(&self, want: &str) {
        for _ in 0..100 {
            if self.status().await["obs"] == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("status never became {want}: {}", self.status().await);
    }

    /// POST JSON; returns (status code, body).
    pub async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .http
            .post(format!("{}{path}", self.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}
