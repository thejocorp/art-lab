//! ComfyUI adapter: HTTP API + WebSocket progress, with `/history` polling as
//! the fallback and finish check. Start and stop go through the root helper.

use artlab_core::{
    EngineControl, EngineError, EngineResult, EngineVerb, ImageEngine, OutputImage, Progress,
};
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;

pub struct ComfyUi {
    /// Fixed base URL, or none: then the helper's `comfy-addr` gives the host.
    fixed_url: Option<String>,
    cached_url: Mutex<Option<String>>,
    http: reqwest::Client,
    control: Arc<dyn EngineControl>,
    pub start_timeout: Duration,
    /// Give up on one job after this long.
    pub job_timeout: Duration,
    pub poll_every: Duration,
    /// How long `stop` waits for the port to go away.
    pub stop_timeout: Duration,
}

fn err_unreach(e: reqwest::Error) -> EngineError {
    EngineError::Unreachable(e.to_string())
}

impl ComfyUi {
    pub fn new(fixed_url: Option<String>, control: Arc<dyn EngineControl>) -> Self {
        Self {
            fixed_url: fixed_url.map(|u| u.trim_end_matches('/').to_string()),
            cached_url: Mutex::new(None),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .build()
                .expect("reqwest client"),
            control,
            start_timeout: Duration::from_secs(240),
            job_timeout: Duration::from_secs(1800),
            poll_every: Duration::from_secs(2),
            stop_timeout: Duration::from_secs(30),
        }
    }

    /// The base URL (http://host:port), asking the helper once when not fixed.
    pub async fn url(&self) -> EngineResult<String> {
        if let Some(u) = &self.fixed_url {
            return Ok(u.clone());
        }
        let mut cached = self.cached_url.lock().await;
        if let Some(u) = cached.as_ref() {
            return Ok(u.clone());
        }
        let addr = self.control.run(EngineVerb::ComfyAddr).await?;
        let addr = addr.trim();
        if addr.is_empty() {
            return Err(EngineError::Other(
                "the helper gave no address for the image engine".into(),
            ));
        }
        let u = if addr.starts_with("http") {
            addr.trim_end_matches('/').to_string()
        } else {
            format!("http://{addr}")
        };
        *cached = Some(u.clone());
        Ok(u)
    }

    async fn forget_url(&self) {
        if self.fixed_url.is_none() {
            *self.cached_url.lock().await = None;
        }
    }

    pub async fn system_stats(&self) -> EngineResult<Value> {
        let url = self.url().await?;
        self.http
            .get(format!("{url}/system_stats"))
            .timeout(Duration::from_secs(5))
            .send()
            .await
            .map_err(err_unreach)?
            .error_for_status()
            .map_err(|e| EngineError::Failed(e.to_string()))?
            .json()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))
    }

    /// Queues a graph; returns the prompt id.
    pub async fn queue(&self, graph: &Value, client_id: &str) -> EngineResult<String> {
        let url = self.url().await?;
        let r = self
            .http
            .post(format!("{url}/prompt"))
            .json(&json!({"prompt": graph, "client_id": client_id}))
            .send()
            .await
            .map_err(err_unreach)?;
        let status = r.status();
        let body: Value = r
            .json()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        if !status.is_success() {
            let msg = body
                .get("error")
                .and_then(|e| e.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("the engine refused the graph");
            let details = body
                .get("node_errors")
                .map(|n| n.to_string())
                .unwrap_or_default();
            return Err(EngineError::Failed(format!("{msg} {details}")));
        }
        body.get("prompt_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| EngineError::Failed("no prompt_id in the answer".into()))
    }

    pub async fn history(&self, prompt_id: &str) -> EngineResult<Option<Value>> {
        let url = self.url().await?;
        let v: Value = self
            .http
            .get(format!("{url}/history/{prompt_id}"))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(err_unreach)?
            .json()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(v.get(prompt_id).cloned())
    }

    pub async fn view(&self, filename: &str, subfolder: &str, kind: &str) -> EngineResult<Vec<u8>> {
        let url = self.url().await?;
        let bytes = self
            .http
            .get(format!("{url}/view"))
            .query(&[
                ("filename", filename),
                ("subfolder", subfolder),
                ("type", kind),
            ])
            .send()
            .await
            .map_err(err_unreach)?
            .error_for_status()
            .map_err(|e| EngineError::Failed(e.to_string()))?
            .bytes()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(bytes.to_vec())
    }

    /// Reads the finished pictures out of a history entry.
    pub async fn collect_outputs(&self, entry: &Value) -> EngineResult<Vec<OutputImage>> {
        let mut out = Vec::new();
        if let Some(nodes) = entry.get("outputs").and_then(Value::as_object) {
            for node in nodes.values() {
                let Some(images) = node.get("images").and_then(Value::as_array) else {
                    continue;
                };
                for img in images {
                    if img.get("type").and_then(Value::as_str) != Some("output") {
                        continue;
                    }
                    let filename = img.get("filename").and_then(Value::as_str).unwrap_or("");
                    let subfolder = img.get("subfolder").and_then(Value::as_str).unwrap_or("");
                    if filename.is_empty() {
                        continue;
                    }
                    let bytes = self.view(filename, subfolder, "output").await?;
                    out.push(OutputImage {
                        filename: filename.to_string(),
                        bytes,
                    });
                }
            }
        }
        Ok(out)
    }

    /// Finished or failed? `Some(Ok(entry))` when done, `Some(Err)` on an
    /// engine error, `None` while still running.
    fn history_state(entry: &Value) -> Option<EngineResult<Value>> {
        let status = entry.get("status");
        if status
            .and_then(|s| s.get("status_str"))
            .and_then(Value::as_str)
            == Some("error")
        {
            let msg = status
                .and_then(|s| s.get("messages"))
                .and_then(Value::as_array)
                .and_then(|m| {
                    m.iter().find_map(|x| {
                        let a = x.as_array()?;
                        if a.first()?.as_str()? == "execution_error" {
                            let d = a.get(1)?;
                            Some(format!(
                                "{}: {}",
                                d.get("node_type").and_then(Value::as_str).unwrap_or("node"),
                                d.get("exception_message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("error")
                            ))
                        } else {
                            None
                        }
                    })
                })
                .unwrap_or_else(|| "the engine reported an error".into());
            return Some(Err(EngineError::Failed(msg)));
        }
        let completed = status
            .and_then(|s| s.get("completed"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let has_outputs = entry
            .get("outputs")
            .and_then(Value::as_object)
            .map(|o| !o.is_empty())
            .unwrap_or(false);
        if completed || has_outputs {
            return Some(Ok(entry.clone()));
        }
        None
    }

    async fn wait_up(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        while tokio::time::Instant::now() < deadline {
            if self.is_up().await {
                return true;
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        false
    }
}

#[async_trait]
impl ImageEngine for ComfyUi {
    async fn is_up(&self) -> bool {
        self.system_stats().await.is_ok()
    }

    async fn start(&self) -> EngineResult<()> {
        self.forget_url().await;
        self.control.run(EngineVerb::ComfyStart).await?;
        if self.wait_up(self.start_timeout).await {
            Ok(())
        } else {
            Err(EngineError::Timeout)
        }
    }

    async fn stop(&self) -> EngineResult<()> {
        self.control.run(EngineVerb::ComfyStop).await?;
        let deadline = tokio::time::Instant::now() + self.stop_timeout;
        while tokio::time::Instant::now() < deadline {
            if !self.is_up().await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(EngineError::Failed(
            "the image engine still answers after the stop command".into(),
        ))
    }

    async fn upload_image(&self, name: &str, bytes: Vec<u8>) -> EngineResult<String> {
        let url = self.url().await?;
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(name.to_string())
            .mime_str("image/png")
            .map_err(|e| EngineError::Other(e.to_string()))?;
        let form = reqwest::multipart::Form::new()
            .part("image", part)
            .text("overwrite", "true")
            .text("type", "input");
        let v: Value = self
            .http
            .post(format!("{url}/upload/image"))
            .multipart(form)
            .send()
            .await
            .map_err(err_unreach)?
            .error_for_status()
            .map_err(|e| EngineError::Failed(format!("upload refused: {e}")))?
            .json()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        let stored = v.get("name").and_then(Value::as_str).unwrap_or(name);
        let sub = v.get("subfolder").and_then(Value::as_str).unwrap_or("");
        Ok(if sub.is_empty() {
            stored.to_string()
        } else {
            format!("{sub}/{stored}")
        })
    }

    async fn run(
        &self,
        graph: Value,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>> {
        let url = self.url().await?;
        let client_id = uuid::Uuid::new_v4().to_string();
        let ws_url = format!("{}/ws?clientId={client_id}", url.replacen("http", "ws", 1));
        // open the socket first so no event is missed; without it we only poll
        let mut ws = match tokio_tungstenite::connect_async(&ws_url).await {
            Ok((s, _)) => Some(s),
            Err(e) => {
                tracing::warn!("no websocket to the image engine ({e}); polling only");
                None
            }
        };
        let prompt_id = self.queue(&graph, &client_id).await?;
        let deadline = tokio::time::Instant::now() + self.job_timeout;
        let mut ticker = tokio::time::interval(self.poll_every);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            if tokio::time::Instant::now() > deadline {
                let _ = self.interrupt().await;
                return Err(EngineError::Timeout);
            }
            let msg = match ws.as_mut() {
                Some(s) => tokio::select! {
                    m = s.next() => Some(m),
                    _ = ticker.tick() => None,
                },
                None => {
                    ticker.tick().await;
                    None
                }
            };
            match msg {
                Some(Some(Ok(Message::Text(t)))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        let data = v.get("data").cloned().unwrap_or(Value::Null);
                        let for_us =
                            data.get("prompt_id").and_then(Value::as_str) == Some(&prompt_id);
                        match v.get("type").and_then(Value::as_str) {
                            Some("progress") if for_us => {
                                let step = data.get("value").and_then(Value::as_u64).unwrap_or(0);
                                let total = data.get("max").and_then(Value::as_u64).unwrap_or(0);
                                progress(Progress::Step {
                                    step: step as u32,
                                    total: total as u32,
                                });
                            }
                            Some("executing") if for_us => match data.get("node") {
                                Some(Value::String(n)) => progress(Progress::Node(n.clone())),
                                _ => {
                                    // node null = finished; confirm through history
                                    if let Some(e) = self.history(&prompt_id).await? {
                                        if let Some(r) = Self::history_state(&e) {
                                            return self.collect_outputs(&r?).await;
                                        }
                                    }
                                }
                            },
                            Some("execution_error") if for_us => {
                                let msg = data
                                    .get("exception_message")
                                    .and_then(Value::as_str)
                                    .unwrap_or("error");
                                let node = data
                                    .get("node_type")
                                    .and_then(Value::as_str)
                                    .unwrap_or("node");
                                return Err(EngineError::Failed(format!("{node}: {msg}")));
                            }
                            Some("execution_interrupted") if for_us => {
                                return Err(EngineError::Failed("the job was interrupted".into()));
                            }
                            _ => {}
                        }
                    }
                }
                Some(Some(Ok(_))) => {} // binary previews, pings
                Some(Some(Err(e))) => {
                    tracing::warn!("websocket error ({e}); polling only");
                    ws = None;
                }
                Some(None) => {
                    tracing::warn!("websocket closed; polling only");
                    ws = None;
                }
                None => {
                    // poll tick
                    if let Some(e) = self.history(&prompt_id).await? {
                        if let Some(r) = Self::history_state(&e) {
                            return self.collect_outputs(&r?).await;
                        }
                    }
                }
            }
        }
    }

    async fn unload(&self) -> EngineResult<()> {
        let url = self.url().await?;
        self.http
            .post(format!("{url}/free"))
            .json(&json!({"unload_models": true, "free_memory": true}))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(err_unreach)?
            .error_for_status()
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        Ok(())
    }

    async fn interrupt(&self) -> EngineResult<()> {
        let url = self.url().await?;
        self.http
            .post(format!("{url}/interrupt"))
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(err_unreach)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::ws::{WebSocket, WebSocketUpgrade};
    use axum::extract::{Path, Query, State};
    use axum::routing::{get, post};
    use axum::{Json, Router};
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex as StdMutex;

    struct FakeControl {
        verbs: StdMutex<Vec<EngineVerb>>,
        addr: String,
    }
    #[async_trait]
    impl EngineControl for FakeControl {
        async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
            self.verbs.lock().unwrap().push(verb);
            Ok(match verb {
                EngineVerb::ComfyAddr => self.addr.clone(),
                _ => String::new(),
            })
        }
    }

    #[derive(Clone)]
    struct Mock {
        history_calls: Arc<AtomicUsize>,
        queued: Arc<StdMutex<Vec<Value>>>,
        freed: Arc<AtomicUsize>,
        ws_done: Arc<std::sync::atomic::AtomicBool>,
        with_ws: bool,
        fail: bool,
    }

    async fn ws_handler(ws: WebSocketUpgrade, State(m): State<Mock>) -> axum::response::Response {
        ws.on_upgrade(move |socket| ws_talk(socket, m))
    }

    async fn ws_talk(mut socket: WebSocket, m: Mock) {
        // wait until the graph is queued (poll the shared list), then send progress
        tokio::time::sleep(Duration::from_millis(50)).await;
        for (i, total) in [(1, 4), (2, 4), (3, 4), (4, 4)] {
            let msg = json!({"type":"progress","data":{"value":i,"max":total,"prompt_id":"p1"}});
            if socket
                .send(axum::extract::ws::Message::Text(msg.to_string().into()))
                .await
                .is_err()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        m.ws_done.store(true, Ordering::SeqCst);
        let _ = socket
            .send(axum::extract::ws::Message::Text(
                json!({"type":"executing","data":{"node":null,"prompt_id":"p1"}})
                    .to_string()
                    .into(),
            ))
            .await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    }

    async fn mock_server(with_ws: bool, fail: bool) -> (String, Mock) {
        let m = Mock {
            history_calls: Arc::new(AtomicUsize::new(0)),
            queued: Arc::new(StdMutex::new(vec![])),
            freed: Arc::new(AtomicUsize::new(0)),
            ws_done: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            with_ws,
            fail,
        };
        let mut app = Router::new()
            .route(
                "/system_stats",
                get(|| async { Json(json!({"system": {"os": "test"}, "devices": []})) }),
            )
            .route(
                "/upload/image",
                post(|body: axum::body::Bytes| async move {
                    assert!(body.len() > 10);
                    Json(json!({"name": "stored.png", "subfolder": "", "type": "input"}))
                }),
            )
            .route(
                "/prompt",
                post(|State(m): State<Mock>, Json(v): Json<Value>| async move {
                    m.queued.lock().unwrap().push(v);
                    Json(json!({"prompt_id": "p1", "number": 1}))
                }),
            )
            .route(
                "/history/{id}",
                get(|State(m): State<Mock>, Path(id): Path<String>| async move {
                    let n = m.history_calls.fetch_add(1, Ordering::SeqCst);
                    if m.fail {
                        return Json(json!({id: {"status": {"status_str": "error", "completed": false,
                            "messages": [["execution_error", {"node_type": "VAEDecode", "exception_message": "boom"}]]}}}));
                    }
                    // polling only: first poll still running; with a socket: done
                    // only after the socket sent its events
                    if (n == 0 && !m.with_ws) || (m.with_ws && !m.ws_done.load(Ordering::SeqCst)) {
                        return Json(json!({}));
                    }
                    Json(json!({id: {"status": {"status_str": "success", "completed": true},
                        "outputs": {"save": {"images": [{"filename": "out.png", "subfolder": "", "type": "output"},
                                                        {"filename": "tmp.png", "subfolder": "", "type": "temp"}]}}}}))
                }),
            )
            .route(
                "/view",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q["filename"], "out.png");
                    assert_eq!(q["type"], "output");
                    axum::body::Bytes::from_static(b"PNGDATA")
                }),
            )
            .route(
                "/free",
                post(|State(m): State<Mock>, Json(v): Json<Value>| async move {
                    assert_eq!(v["unload_models"], json!(true));
                    m.freed.fetch_add(1, Ordering::SeqCst);
                    "ok"
                }),
            )
            .route("/interrupt", post(|| async { "ok" }));
        if with_ws {
            app = app.route("/ws", get(ws_handler));
        }
        let app = app.with_state(m.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (addr.to_string(), m)
    }

    fn engine(addr: &str, fixed: bool) -> (ComfyUi, Arc<FakeControl>) {
        let control = Arc::new(FakeControl {
            verbs: StdMutex::new(vec![]),
            addr: addr.to_string(),
        });
        let mut e = ComfyUi::new(
            if fixed {
                Some(format!("http://{addr}"))
            } else {
                None
            },
            control.clone(),
        );
        e.poll_every = Duration::from_millis(100);
        e.job_timeout = Duration::from_secs(10);
        e.stop_timeout = Duration::from_millis(600);
        (e, control)
    }

    #[tokio::test]
    async fn full_job_with_websocket_progress() {
        let (addr, m) = mock_server(true, false).await;
        let (e, control) = engine(&addr, false);
        assert!(e.is_up().await);
        assert_eq!(
            control.verbs.lock().unwrap().as_slice(),
            &[EngineVerb::ComfyAddr]
        );
        let name = e.upload_image("ref.png", vec![1u8; 100]).await.unwrap();
        assert_eq!(name, "stored.png");
        let seen = Arc::new(StdMutex::new(vec![]));
        let s2 = seen.clone();
        let out = e
            .run(json!({"a": {"class_type": "X", "inputs": {}}}), &move |p| {
                s2.lock().unwrap().push(p)
            })
            .await
            .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].filename, "out.png");
        assert_eq!(out[0].bytes, b"PNGDATA");
        assert!(seen
            .lock()
            .unwrap()
            .contains(&Progress::Step { step: 4, total: 4 }));
        let first = m.queued.lock().unwrap()[0].clone();
        assert_eq!(first["prompt"]["a"]["class_type"], json!("X"));
        assert!(first["client_id"].as_str().unwrap().len() > 10);
        e.unload().await.unwrap();
        assert_eq!(m.freed.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn job_without_websocket_polls_history() {
        let (addr, m) = mock_server(false, false).await;
        let (e, _) = engine(&addr, true);
        let out = e.run(json!({}), &|_| {}).await.unwrap();
        assert_eq!(out.len(), 1);
        assert!(m.history_calls.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn engine_error_is_reported_with_the_node() {
        let (addr, _) = mock_server(false, true).await;
        let (e, _) = engine(&addr, true);
        let err = e.run(json!({}), &|_| {}).await.unwrap_err();
        assert!(err.to_string().contains("VAEDecode: boom"), "{err}");
    }

    #[tokio::test]
    async fn start_and_stop_go_through_the_helper() {
        let (addr, _) = mock_server(false, false).await;
        let (mut e, control) = engine(&addr, true);
        e.start_timeout = Duration::from_secs(5);
        e.start().await.unwrap();
        // the mock never goes down, so stop reports it is still up
        assert!(e.stop().await.is_err());
        assert_eq!(
            control.verbs.lock().unwrap().as_slice(),
            &[EngineVerb::ComfyStart, EngineVerb::ComfyStop]
        );
    }

    #[tokio::test]
    async fn down_engine() {
        let (e, _) = engine("127.0.0.1:9", true);
        assert!(!e.is_up().await);
        assert!(matches!(
            e.queue(&json!({}), "c").await,
            Err(EngineError::Unreachable(_))
        ));
    }
}
