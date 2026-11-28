//! Heretic adapter. Heretic sits behind the on-demand gate
//! (`/usr/local/sbin/heretic-gate`, port 8080): the gate always answers, the
//! llama.cpp model behind it loads on the first request and sleeps after idle.
//! So the status comes from `GET /gate/status`, not from `/health` (the gate
//! answers 200 on `/health` while the model sleeps). Start and stop go through
//! the root helper (`EngineControl`).
//! A plain `llama-server` on the same port (no gate) still works: `/health` is
//! the fallback.

use artlab_core::{ChatEngine, ChatState, EngineControl, EngineError, EngineResult, EngineVerb};
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

pub struct LlamaCpp {
    base_url: String,
    http: reqwest::Client,
    control: Arc<dyn EngineControl>,
    /// How long `start` waits for the gate to answer.
    pub start_timeout: Duration,
}

impl LlamaCpp {
    pub fn new(base_url: &str, control: Arc<dyn EngineControl>) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()
                .expect("reqwest client"),
            control,
            start_timeout: Duration::from_secs(150),
        }
    }

    /// Asks the gate what is going on. Connection refused or timeout: `Down`.
    /// A server that answers but is no gate (no `/gate/status`) is checked with
    /// `/health`, the old way.
    pub async fn gate_state(&self) -> ChatState {
        let reply = match self
            .http
            .get(format!("{}/gate/status", self.base_url))
            .send()
            .await
        {
            Ok(r) => r,
            Err(_) => return ChatState::Down,
        };
        if reply.status().is_success() {
            if let Ok(v) = reply.json::<serde_json::Value>().await {
                if let Some(state) = parse_gate_status(&v) {
                    return state;
                }
            }
        }
        match self
            .http
            .get(format!("{}/health", self.base_url))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => ChatState::Loaded { model: None },
            _ => ChatState::Down,
        }
    }

    /// The model names the server lists (`/v1/models`).
    pub async fn models(&self) -> EngineResult<Vec<String>> {
        let v: serde_json::Value = self
            .http
            .get(format!("{}/v1/models", self.base_url))
            .send()
            .await
            .map_err(|e| EngineError::Unreachable(e.to_string()))?
            .json()
            .await
            .map_err(|e| EngineError::Failed(e.to_string()))?;
        let list = v
            .get("data")
            .or_else(|| v.get("models"))
            .and_then(|d| d.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|m| m.get("id").or_else(|| m.get("name")))
                    .filter_map(|s| s.as_str())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        Ok(list)
    }
}

/// Reads the answer of the gate's `GET /gate/status`. The gate sends (among
/// other fields) `loaded` (the model answers), `model`, `held` (card lent out,
/// `/run/heretic-hold`) and `inflight` (requests the gate is handling now).
/// Returns `None` when the JSON is not a gate answer (no boolean `loaded`).
pub fn parse_gate_status(v: &serde_json::Value) -> Option<ChatState> {
    let loaded = v.get("loaded")?.as_bool()?;
    let held = v.get("held").and_then(|h| h.as_bool()).unwrap_or(false);
    let inflight = v.get("inflight").and_then(|n| n.as_u64()).unwrap_or(0);
    Some(if loaded {
        ChatState::Loaded {
            model: v
                .get("model")
                .and_then(|m| m.as_str())
                .filter(|m| !m.is_empty())
                .map(str::to_string),
        }
    } else if inflight > 0 && !held {
        // a request is in the gate and no model answers yet: it is loading
        ChatState::Loading
    } else {
        ChatState::Asleep { held }
    })
}

/// The description the gate's `GET /v1/models` gives model `id` (a gate in front of llama.cpp may add one per model), else the id.
pub fn model_description(v: &serde_json::Value, id: &str) -> String {
    v.get("data")
        .and_then(|d| d.as_array())
        .and_then(|a| {
            a.iter()
                .find(|m| m.get("id").and_then(|i| i.as_str()) == Some(id))
        })
        .and_then(|m| m.get("description"))
        .and_then(|d| d.as_str())
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .unwrap_or(id)
        .to_string()
}

#[async_trait]
impl ChatEngine for LlamaCpp {
    async fn is_up(&self) -> bool {
        self.gate_state().await.holds_card()
    }

    async fn state(&self) -> ChatState {
        self.gate_state().await
    }

    /// `stop-ai`: unloads the model and holds the gate (requests are refused
    /// until `start`). The gate itself stays up.
    async fn stop(&self) -> EngineResult<()> {
        self.control.run(EngineVerb::HereticStop).await?;
        // wait until the model has really let go of the card
        for _ in 0..30 {
            if !self.is_up().await {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        Err(EngineError::Failed(
            "The local model still holds the card after the stop command".into(),
        ))
    }

    /// `run-heretic`: lifts the hold and makes sure the gate runs. It does not
    /// load the model: that happens on the first chat request (about 10 s).
    async fn start(&self) -> EngineResult<()> {
        self.control.run(EngineVerb::HereticStart).await?;
        let deadline = tokio::time::Instant::now() + self.start_timeout;
        while tokio::time::Instant::now() < deadline {
            if self.gate_state().await.is_available() {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
        Err(EngineError::Timeout)
    }

    /// The gate lists its models without loading one or touching its idle clock.
    async fn describe(&self, id: &str) -> Option<String> {
        let reply = self
            .http
            .get(format!("{}/v1/models", self.base_url))
            .send()
            .await
            .ok()?;
        let v: serde_json::Value = reply.error_for_status().ok()?.json().await.ok()?;
        Some(model_description(&v, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Json, Router};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    struct FakeControl {
        up: Arc<AtomicBool>,
        verbs: Mutex<Vec<EngineVerb>>,
    }
    #[async_trait]
    impl EngineControl for FakeControl {
        async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
            self.verbs.lock().unwrap().push(verb);
            match verb {
                EngineVerb::HereticStop => self.up.store(false, Ordering::SeqCst),
                EngineVerb::HereticStart => self.up.store(true, Ordering::SeqCst),
                _ => {}
            }
            Ok(String::new())
        }
    }

    async fn mock_server(up: Arc<AtomicBool>) -> String {
        let u1 = up.clone();
        let app = Router::new()
            .route(
                "/health",
                get(move || {
                    let up = u1.clone();
                    async move {
                        if up.load(Ordering::SeqCst) {
                            (axum::http::StatusCode::OK, "ok")
                        } else {
                            (axum::http::StatusCode::SERVICE_UNAVAILABLE, "down")
                        }
                    }
                }),
            )
            .route(
                "/v1/models",
                get(|| async {
                    Json(serde_json::json!({"data": [{"id": "local-heretic", "object": "model"}]}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn health_stop_start_against_mock() {
        let up = Arc::new(AtomicBool::new(true));
        let url = mock_server(up.clone()).await;
        let control = Arc::new(FakeControl {
            up: up.clone(),
            verbs: Mutex::new(vec![]),
        });
        let engine = LlamaCpp::new(&url, control.clone());
        assert!(engine.is_up().await);
        assert_eq!(engine.models().await.unwrap(), vec!["local-heretic"]);
        engine.stop().await.unwrap();
        assert!(!engine.is_up().await);
        engine.start().await.unwrap();
        assert!(engine.is_up().await);
        assert_eq!(
            *control.verbs.lock().unwrap(),
            vec![EngineVerb::HereticStop, EngineVerb::HereticStart]
        );
    }

    // ---- the gate ----------------------------------------------------------

    use serde_json::json;

    /// The answer of `GET /gate/status` as heretic-gate builds it.
    fn gate_json(
        loaded: bool,
        model: Option<&str>,
        held: bool,
        inflight: u64,
    ) -> serde_json::Value {
        json!({
            "loaded": loaded, "model": model, "held": held, "busy_requests": 0,
            "inflight": inflight, "active_sessions": 0, "sessions": [],
            "idle_seconds": 12, "unload_after": 600,
            "models": ["local-general", "local-fast", "local-quality"],
        })
    }

    #[test]
    fn parses_loaded_asleep_held_and_loading() {
        let loaded = parse_gate_status(&gate_json(true, Some("local-fast"), false, 0));
        assert_eq!(
            loaded,
            Some(ChatState::Loaded {
                model: Some("local-fast".into())
            })
        );
        let asleep = parse_gate_status(&gate_json(false, None, false, 0));
        assert_eq!(asleep, Some(ChatState::Asleep { held: false }));
        let held = parse_gate_status(&gate_json(false, None, true, 0));
        assert_eq!(held, Some(ChatState::Asleep { held: true }));
        // a request is inside the gate and nothing answers yet: loading
        let loading = parse_gate_status(&gate_json(false, None, false, 1));
        assert_eq!(loading, Some(ChatState::Loading));
        // refused because of the hold: not loading
        let refused = parse_gate_status(&gate_json(false, None, true, 1));
        assert_eq!(refused, Some(ChatState::Asleep { held: true }));
    }

    #[test]
    fn model_name_is_optional_and_junk_is_not_a_gate_answer() {
        assert_eq!(
            parse_gate_status(&json!({"loaded": true})),
            Some(ChatState::Loaded { model: None })
        );
        assert_eq!(parse_gate_status(&json!({"status": "ok"})), None);
        assert_eq!(parse_gate_status(&json!({"loaded": "yes"})), None);
        assert_eq!(parse_gate_status(&json!([1, 2])), None);
    }

    #[test]
    fn describes_a_model_from_the_gate_listing() {
        let v = json!({"object": "list", "data": [
            {"id": "local-general", "description": "General model", "status": "sleeping"},
            {"id": "local-fast", "description": "Fast local model with tools", "status": "sleeping"},
            {"id": "plain", "status": "sleeping"},
            {"id": "blank", "description": "  "}]});
        assert_eq!(
            model_description(&v, "local-fast"),
            "Fast local model with tools"
        );
        // no description, an empty one, an unknown id or no list at all: the id itself
        assert_eq!(model_description(&v, "plain"), "plain");
        assert_eq!(model_description(&v, "blank"), "blank");
        assert_eq!(model_description(&v, "gone"), "gone");
        assert_eq!(
            model_description(&json!({"error": "x"}), "local-fast"),
            "local-fast"
        );
    }

    #[test]
    fn labels_say_what_the_gate_does() {
        assert_eq!(ChatState::Down.label(), "gate down");
        assert_eq!(
            ChatState::Asleep { held: false }.label(),
            "gate up, model asleep (loads on first request, ~10 s)"
        );
        assert_eq!(
            ChatState::Loaded { model: None }.label(),
            "gate up, model loaded"
        );
        assert!(ChatState::Loading.holds_card());
        assert!(!ChatState::Asleep { held: false }.holds_card());
        assert!(!ChatState::Down.holds_card());
        assert!(ChatState::Asleep { held: false }.is_available());
        assert!(!ChatState::Asleep { held: true }.is_available());
        assert!(!ChatState::Down.is_available());
    }

    /// A fake gate: `/gate/status` from a shared value, `/health` answers 200
    /// "sleeping" like the real gate does when no model is loaded.
    async fn gate_server(status: Arc<Mutex<serde_json::Value>>) -> String {
        let st = status.clone();
        let app = Router::new()
            .route(
                "/gate/status",
                get(move || {
                    let st = st.clone();
                    async move { Json(st.lock().unwrap().clone()) }
                }),
            )
            .route(
                "/health",
                get(|| async {
                    Json(json!({"status": "ok", "model": "sleeping, loads on first request"}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{addr}")
    }

    /// Plays stop-ai (hold, unload) and run-heretic (lift the hold).
    struct GateControl {
        status: Arc<Mutex<serde_json::Value>>,
        verbs: Mutex<Vec<EngineVerb>>,
    }
    #[async_trait]
    impl EngineControl for GateControl {
        async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
            self.verbs.lock().unwrap().push(verb);
            match verb {
                EngineVerb::HereticStop => {
                    *self.status.lock().unwrap() = gate_json(false, None, true, 0)
                }
                EngineVerb::HereticStart => {
                    *self.status.lock().unwrap() = gate_json(false, None, false, 0)
                }
                _ => {}
            }
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn sleeping_gate_is_not_up_even_though_health_says_200() {
        let status = Arc::new(Mutex::new(gate_json(false, None, false, 0)));
        let url = gate_server(status.clone()).await;
        let control = Arc::new(GateControl {
            status: status.clone(),
            verbs: Mutex::new(vec![]),
        });
        let engine = LlamaCpp::new(&url, control);
        assert!(!engine.is_up().await);
        assert_eq!(engine.state().await, ChatState::Asleep { held: false });

        *status.lock().unwrap() = gate_json(true, Some("local-fast"), false, 0);
        assert!(engine.is_up().await);
        assert_eq!(engine.state().await.label(), "gate up, model loaded");

        *status.lock().unwrap() = gate_json(false, None, false, 1);
        assert!(engine.is_up().await, "a loading model already holds memory");
    }

    #[tokio::test]
    async fn stop_holds_the_gate_and_start_lifts_it() {
        let status = Arc::new(Mutex::new(gate_json(true, Some("local-fast"), false, 0)));
        let url = gate_server(status.clone()).await;
        let control = Arc::new(GateControl {
            status: status.clone(),
            verbs: Mutex::new(vec![]),
        });
        let engine = LlamaCpp::new(&url, control.clone());
        engine.stop().await.unwrap();
        assert_eq!(engine.state().await, ChatState::Asleep { held: true });
        engine.start().await.unwrap();
        assert_eq!(engine.state().await, ChatState::Asleep { held: false });
        assert_eq!(
            *control.verbs.lock().unwrap(),
            vec![EngineVerb::HereticStop, EngineVerb::HereticStart]
        );
    }

    #[tokio::test]
    async fn server_without_gate_status_falls_back_to_health() {
        // 404 on /gate/status, /health 200: a plain llama-server
        let app = Router::new().route("/health", get(|| async { "ok" }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let control = Arc::new(FakeControl {
            up: Arc::new(AtomicBool::new(true)),
            verbs: Mutex::new(vec![]),
        });
        let engine = LlamaCpp::new(&format!("http://{addr}"), control);
        assert_eq!(engine.state().await, ChatState::Loaded { model: None });
        assert!(engine.is_up().await);
    }

    #[tokio::test]
    async fn unreachable_server_is_down() {
        let control = Arc::new(FakeControl {
            up: Arc::new(AtomicBool::new(false)),
            verbs: Mutex::new(vec![]),
        });
        let engine = LlamaCpp::new("http://127.0.0.1:9", control);
        assert!(!engine.is_up().await);
        assert_eq!(engine.state().await, ChatState::Down);
        assert!(engine.models().await.is_err());
    }
}
