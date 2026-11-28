//! Voice Lab adapter (Chatterbox, Seed-VC, MMAudio, port 8190).
//! The engine is up when `GET /health` answers 200 (no token needed there).
//! Start and stop go through the root helper (`voicelab-start`, `voicelab-stop`:
//! the systemd unit `voicelab.service`); Voice Lab has no unload
//! route, so stopping the unit is how it gives the card back.

use artlab_core::{EngineControl, EngineError, EngineResult, EngineVerb, VoiceEngine};
use async_trait::async_trait;
use std::sync::Arc;
use std::time::Duration;

pub struct VoiceLab {
    base_url: String,
    http: reqwest::Client,
    control: Arc<dyn EngineControl>,
    /// How long `start` waits for `/health` (the models load on start).
    pub start_timeout: Duration,
    /// How long `stop` waits for `/health` to go away.
    pub stop_timeout: Duration,
    pub poll_every: Duration,
}

impl VoiceLab {
    pub fn new(base_url: &str, control: Arc<dyn EngineControl>) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(3))
                .build()
                .expect("reqwest client"),
            control,
            start_timeout: Duration::from_secs(240),
            stop_timeout: Duration::from_secs(30),
            poll_every: Duration::from_secs(2),
        }
    }
}

#[async_trait]
impl VoiceEngine for VoiceLab {
    async fn is_up(&self) -> bool {
        matches!(
            self.http.get(format!("{}/health", self.base_url)).send().await,
            Ok(r) if r.status().as_u16() == 200
        )
    }

    async fn start(&self) -> EngineResult<()> {
        self.control.run(EngineVerb::VoicelabStart).await?;
        let deadline = tokio::time::Instant::now() + self.start_timeout;
        while tokio::time::Instant::now() < deadline {
            if self.is_up().await {
                return Ok(());
            }
            tokio::time::sleep(self.poll_every).await;
        }
        Err(EngineError::Timeout)
    }

    async fn stop(&self) -> EngineResult<()> {
        self.control.run(EngineVerb::VoicelabStop).await?;
        let deadline = tokio::time::Instant::now() + self.stop_timeout;
        while tokio::time::Instant::now() < deadline {
            if !self.is_up().await {
                return Ok(());
            }
            tokio::time::sleep(self.poll_every.min(Duration::from_millis(500))).await;
        }
        Err(EngineError::Failed(
            "the voice engine still answers after the stop command".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::Router;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    /// The helper's verbs flip the fake Voice Lab's `/health` (after `start_delay` checks).
    struct FakeControl {
        up: Arc<AtomicBool>,
        verbs: Mutex<Vec<EngineVerb>>,
        stop_works: bool,
    }
    #[async_trait]
    impl EngineControl for FakeControl {
        async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
            self.verbs.lock().unwrap().push(verb);
            match verb {
                EngineVerb::VoicelabStart => self.up.store(true, Ordering::SeqCst),
                EngineVerb::VoicelabStop if self.stop_works => {
                    self.up.store(false, Ordering::SeqCst)
                }
                _ => {}
            }
            Ok(String::new())
        }
    }

    async fn rig(stop_works: bool) -> (VoiceLab, Arc<FakeControl>, Arc<AtomicBool>) {
        let up = Arc::new(AtomicBool::new(false));
        let flag = up.clone();
        let app = Router::new().route(
            "/health",
            get(move || {
                let up = flag.clone();
                async move {
                    if up.load(Ordering::SeqCst) {
                        StatusCode::OK
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE
                    }
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let control = Arc::new(FakeControl {
            up: up.clone(),
            verbs: Mutex::new(vec![]),
            stop_works,
        });
        let mut v = VoiceLab::new(&format!("http://{addr}/"), control.clone());
        v.poll_every = Duration::from_millis(20);
        v.start_timeout = Duration::from_secs(3);
        v.stop_timeout = Duration::from_secs(1);
        (v, control, up)
    }

    #[tokio::test]
    async fn up_means_health_answers_200() {
        let (v, _, up) = rig(true).await;
        assert!(!v.is_up().await);
        up.store(true, Ordering::SeqCst);
        assert!(v.is_up().await);
    }

    #[tokio::test]
    async fn nothing_listening_is_down() {
        let control = Arc::new(FakeControl {
            up: Arc::new(AtomicBool::new(false)),
            verbs: Mutex::new(vec![]),
            stop_works: true,
        });
        let v = VoiceLab::new("http://127.0.0.1:9", control);
        assert!(!v.is_up().await);
    }

    #[tokio::test]
    async fn start_and_stop_go_through_the_helper_and_wait_for_health() {
        let (v, control, up) = rig(true).await;
        v.start().await.unwrap();
        assert!(up.load(Ordering::SeqCst));
        v.stop().await.unwrap();
        assert!(!v.is_up().await);
        assert_eq!(
            control.verbs.lock().unwrap().as_slice(),
            &[EngineVerb::VoicelabStart, EngineVerb::VoicelabStop]
        );
    }

    #[tokio::test]
    async fn a_stop_that_does_not_take_is_an_error() {
        let (v, _, up) = rig(false).await;
        up.store(true, Ordering::SeqCst);
        assert!(matches!(v.stop().await, Err(EngineError::Failed(_))));
    }

    #[tokio::test]
    async fn a_start_that_never_answers_times_out() {
        struct NoStart;
        #[async_trait]
        impl EngineControl for NoStart {
            async fn run(&self, _: EngineVerb) -> EngineResult<String> {
                Ok(String::new())
            }
        }
        let mut v = VoiceLab::new("http://127.0.0.1:9", Arc::new(NoStart));
        v.poll_every = Duration::from_millis(20);
        v.start_timeout = Duration::from_millis(200);
        assert!(matches!(v.start().await, Err(EngineError::Timeout)));
    }
}
