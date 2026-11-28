//! Shared server state.

use crate::assets::Store;
use crate::config::Config;
use artlab_core::{
    now, CardGate, ChatEngine, EngineControl, ImageEngine, JobEvent, JobKinds, VoiceEngine,
};
use artlab_db::Db;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, Notify};

pub struct AppState {
    pub cfg: Config,
    pub db: Db,
    pub store: Store,
    pub chat: Arc<dyn ChatEngine>,
    pub image: Arc<dyn ImageEngine>,
    /// The voice engine (Voice Lab).
    pub voice: Arc<dyn VoiceEngine>,
    /// The helper for CPU tools (rembg).
    pub tools: Arc<dyn EngineControl>,
    /// The job kinds the server knows.
    pub kinds: JobKinds,
    /// Who decides whether a card job may run now.
    pub gate: Arc<dyn CardGate>,
    /// Job and engine changes for the SSE stream.
    pub events: broadcast::Sender<JobEvent>,
    /// The Live room; None while `[live] enabled` is false.
    pub live: Option<Arc<crate::live::LiveState>>,
    /// Pokes the scheduler when something changed.
    pub wake: Notify,
    /// Wakes workers waiting for a job (long-poll claims, the built-in worker).
    pub claim_wake: Notify,
    /// Set by the scheduler while the next card job in line needs the other
    /// engine than the open one: no card job is claimed meanwhile, so the card
    /// can be handed over (first come, first served).
    pub handover_pending: AtomicBool,
    /// When a job last moved; the idle timer counts from here.
    pub last_activity: AtomicI64,
    pub templates: BTreeMap<String, Value>,
    /// Failed logins, for a small slow-down.
    pub login_failures: std::sync::Mutex<(u32, i64)>,
}

pub type Shared = Arc<AppState>;

pub const SETTING_ALWAYS_ALLOW: &str = "always_allow_pause";

impl AppState {
    pub fn emit(&self, ev: JobEvent) {
        let _ = self.events.send(ev);
    }

    /// Something changed in the queue: the scheduler and the waiting workers look again.
    pub fn poke(&self) {
        self.wake.notify_one();
        self.claim_wake.notify_waiters();
    }

    pub fn touch_activity(&self) {
        self.last_activity.store(now(), Ordering::SeqCst);
    }

    pub fn last_activity(&self) -> i64 {
        self.last_activity.load(Ordering::SeqCst)
    }

    pub async fn always_allow_pause(&self) -> bool {
        matches!(
            self.db.setting(SETTING_ALWAYS_ALLOW).await,
            Ok(Some(v)) if v == "1"
        )
    }
}

/// The templates built into the binary.
pub fn builtin_templates() -> BTreeMap<String, Value> {
    let mut m = BTreeMap::new();
    for (name, text) in [
        (
            "sdxl-text2img",
            include_str!("../../../workflows/sdxl-text2img.json"),
        ),
        (
            "klein-multiref",
            include_str!("../../../workflows/klein-multiref.json"),
        ),
        (
            "klein-text2img",
            include_str!("../../../workflows/klein-text2img.json"),
        ),
        (
            "zimage-text2img",
            include_str!("../../../workflows/zimage-text2img.json"),
        ),
        (
            "upscale-4x",
            include_str!("../../../workflows/upscale-4x.json"),
        ),
    ] {
        let v: Value = serde_json::from_str(text).expect("built-in template is valid JSON");
        m.insert(name.to_string(), v);
    }
    m
}
