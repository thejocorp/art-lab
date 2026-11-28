//! The GPU lease: Heretic (chat) and ComfyUI (images) cannot share the card.
//!
//! The decisions are pure functions over the lease row and a few flags, so
//! they are easy to test. The moves that touch engines (`acquire`, `release`,
//! `recover`) only go through the traits, so they are tested with fakes.

use crate::engines::{CardEngine, ChatEngine, EngineError, EngineResult, ImageEngine, VoiceEngine};
use crate::types::GpuLease;

pub const HOLDER: &str = "artlab";

/// A snapshot of what the scheduler knows when it looks at a GPU job.
#[derive(Debug, Clone, Copy)]
pub struct LeaseState {
    /// The lease row, if any.
    pub lease_valid: bool,
    pub heretic_up: bool,
    /// The user clicked "Pause Heretic for this job".
    pub pause_ok: bool,
    /// The "always allow" setting (default off).
    pub always_allow: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseDecision {
    /// We hold the card already: run the job.
    Ready,
    /// Heretic is up and nobody said yes: the job waits for the button.
    NeedOk,
    /// Take the card now. `pause_heretic` says whether Heretic must be stopped first.
    Acquire { pause_heretic: bool },
}

/// What to do with a GPU job that is next in line.
pub fn decide(s: LeaseState) -> LeaseDecision {
    if s.lease_valid {
        return LeaseDecision::Ready;
    }
    if s.heretic_up && !(s.pause_ok || s.always_allow) {
        return LeaseDecision::NeedOk;
    }
    LeaseDecision::Acquire {
        pause_heretic: s.heretic_up,
    }
}

/// True when the lease row belongs to us and has not run out.
pub fn lease_is_valid(lease: Option<&GpuLease>, now: i64) -> bool {
    matches!(lease, Some(l) if l.holder == HOLDER && l.expires_at > now)
}

/// True when the lease ran out while no job is running: the watchdog clears it.
pub fn lease_is_stale(lease: Option<&GpuLease>, running_job: bool, now: i64) -> bool {
    matches!(lease, Some(l) if l.expires_at <= now && !running_job)
}

/// True when the queue has been empty long enough to give the card back.
pub fn should_release_idle(
    lease: Option<&GpuLease>,
    queue_busy: bool,
    last_activity: i64,
    idle_secs: i64,
    now: i64,
) -> bool {
    lease.is_some() && !queue_busy && now - last_activity >= idle_secs
}

/// The three engines the lease moves between (borrowed).
#[derive(Clone, Copy)]
pub struct Engines<'a> {
    pub chat: &'a dyn ChatEngine,
    pub image: &'a dyn ImageEngine,
    pub voice: &'a dyn VoiceEngine,
}

async fn stop_image(image: &dyn ImageEngine) -> EngineResult<()> {
    if let Err(e) = image.unload().await {
        tracing::warn!("unload before stop failed: {e}");
    }
    image.stop().await
}

/// Makes `engine` the one that holds the card: the other one is stopped first
/// when it is up (ComfyUI and Voice Lab never run together), then `engine`
/// is started when it is not up yet.
pub async fn bring_up(
    e: Engines<'_>,
    engine: CardEngine,
    status: &(dyn Fn(&str) + Send + Sync),
) -> EngineResult<()> {
    match engine {
        CardEngine::Comfyui => {
            if e.voice.is_up().await {
                status("Stopping the voice engine");
                e.voice.stop().await?;
            }
            if !e.image.is_up().await {
                status("Starting the image engine (about a minute)");
                e.image.start().await?;
            }
        }
        CardEngine::Voicelab => {
            if e.image.is_up().await {
                status("Stopping the image engine");
                stop_image(e.image).await?;
            }
            if !e.voice.is_up().await {
                status("Starting the voice engine (about a minute)");
                e.voice.start().await?;
            }
        }
    }
    Ok(())
}

/// Take the card: pause Heretic when it runs, then bring up the engine the
/// job needs and wait for it. Returns the lease row to store.
pub async fn acquire(
    e: Engines<'_>,
    engine: CardEngine,
    job_id: Option<&str>,
    ttl_secs: i64,
    now: i64,
    status: &(dyn Fn(&str) + Send + Sync),
) -> EngineResult<GpuLease> {
    let heretic_was_running = e.chat.is_up().await;
    if heretic_was_running {
        status("Pausing the local model");
        e.chat.stop().await?;
    }
    bring_up(e, engine, status).await?;
    Ok(GpuLease {
        holder: HOLDER.to_string(),
        job_id: job_id.map(|s| s.to_string()),
        since: now,
        expires_at: now + ttl_secs,
        heretic_was_running,
        engine,
    })
}

/// Give the card back: stop whichever of the image and the voice engine is up,
/// and start Heretic again only when it was running before we took the card
/// and is down now.
pub async fn release(
    lease: &GpuLease,
    e: Engines<'_>,
    status: &(dyn Fn(&str) + Send + Sync),
) -> EngineResult<()> {
    let mut first_err: Option<EngineError> = None;
    if e.image.is_up().await {
        status("Stopping the image engine");
        if let Err(err) = stop_image(e.image).await {
            first_err = Some(err);
        }
    }
    if e.voice.is_up().await {
        status("Stopping the voice engine");
        if let Err(err) = e.voice.stop().await {
            if first_err.is_none() {
                first_err = Some(err);
            }
        }
    }
    if lease.heretic_was_running && !e.chat.is_up().await {
        status("Starting the local model again");
        if let Err(err) = e.chat.start().await {
            if first_err.is_none() {
                first_err = Some(err);
            }
        }
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

/// On server start: a lease row with no running job is released.
/// Returns true when the row must be deleted.
pub async fn recover(
    lease: Option<&GpuLease>,
    running_job: bool,
    e: Engines<'_>,
    status: &(dyn Fn(&str) + Send + Sync),
) -> bool {
    match lease {
        Some(l) if !running_job => {
            if let Err(err) = release(l, e, status).await {
                tracing::warn!("recover: release failed: {err}");
            }
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use serde_json::Value;
    use std::sync::Mutex;

    #[derive(Default)]
    struct FakeChat {
        up: Mutex<bool>,
        log: Mutex<Vec<&'static str>>,
    }
    #[async_trait]
    impl ChatEngine for FakeChat {
        async fn is_up(&self) -> bool {
            *self.up.lock().unwrap()
        }
        async fn stop(&self) -> EngineResult<()> {
            *self.up.lock().unwrap() = false;
            self.log.lock().unwrap().push("chat.stop");
            Ok(())
        }
        async fn start(&self) -> EngineResult<()> {
            *self.up.lock().unwrap() = true;
            self.log.lock().unwrap().push("chat.start");
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeImage {
        up: Mutex<bool>,
        log: Mutex<Vec<&'static str>>,
    }
    #[async_trait]
    impl ImageEngine for FakeImage {
        async fn is_up(&self) -> bool {
            *self.up.lock().unwrap()
        }
        async fn start(&self) -> EngineResult<()> {
            *self.up.lock().unwrap() = true;
            self.log.lock().unwrap().push("image.start");
            Ok(())
        }
        async fn stop(&self) -> EngineResult<()> {
            *self.up.lock().unwrap() = false;
            self.log.lock().unwrap().push("image.stop");
            Ok(())
        }
        async fn upload_image(&self, name: &str, _b: Vec<u8>) -> EngineResult<String> {
            Ok(name.to_string())
        }
        async fn run(
            &self,
            _g: Value,
            _p: &(dyn Fn(crate::Progress) + Send + Sync),
        ) -> EngineResult<Vec<crate::OutputImage>> {
            Ok(vec![])
        }
        async fn unload(&self) -> EngineResult<()> {
            self.log.lock().unwrap().push("image.unload");
            Ok(())
        }
        async fn interrupt(&self) -> EngineResult<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeVoice {
        up: Mutex<bool>,
        fail_start: Mutex<bool>,
        log: Mutex<Vec<&'static str>>,
    }
    #[async_trait]
    impl VoiceEngine for FakeVoice {
        async fn is_up(&self) -> bool {
            *self.up.lock().unwrap()
        }
        async fn start(&self) -> EngineResult<()> {
            if *self.fail_start.lock().unwrap() {
                return Err(EngineError::Timeout);
            }
            *self.up.lock().unwrap() = true;
            self.log.lock().unwrap().push("voice.start");
            Ok(())
        }
        async fn stop(&self) -> EngineResult<()> {
            *self.up.lock().unwrap() = false;
            self.log.lock().unwrap().push("voice.stop");
            Ok(())
        }
    }

    fn lease(expires_at: i64, heretic_was_running: bool) -> GpuLease {
        GpuLease {
            holder: HOLDER.into(),
            job_id: None,
            since: 0,
            expires_at,
            heretic_was_running,
            engine: CardEngine::Comfyui,
        }
    }

    #[test]
    fn decide_ready_when_lease_valid() {
        let d = decide(LeaseState {
            lease_valid: true,
            heretic_up: true,
            pause_ok: false,
            always_allow: false,
        });
        assert_eq!(d, LeaseDecision::Ready);
    }

    #[test]
    fn decide_needs_ok_when_heretic_up_and_nobody_said_yes() {
        let d = decide(LeaseState {
            lease_valid: false,
            heretic_up: true,
            pause_ok: false,
            always_allow: false,
        });
        assert_eq!(d, LeaseDecision::NeedOk);
    }

    #[test]
    fn decide_acquires_with_pause_after_ok_or_always_allow() {
        for (ok, always) in [(true, false), (false, true), (true, true)] {
            let d = decide(LeaseState {
                lease_valid: false,
                heretic_up: true,
                pause_ok: ok,
                always_allow: always,
            });
            assert_eq!(
                d,
                LeaseDecision::Acquire {
                    pause_heretic: true
                }
            );
        }
    }

    #[test]
    fn decide_acquires_silently_when_heretic_down() {
        let d = decide(LeaseState {
            lease_valid: false,
            heretic_up: false,
            pause_ok: false,
            always_allow: false,
        });
        assert_eq!(
            d,
            LeaseDecision::Acquire {
                pause_heretic: false
            }
        );
    }

    #[test]
    fn validity_and_staleness() {
        let l = lease(100, false);
        assert!(lease_is_valid(Some(&l), 50));
        assert!(!lease_is_valid(Some(&l), 100));
        assert!(!lease_is_valid(None, 0));
        assert!(lease_is_stale(Some(&l), false, 100));
        assert!(!lease_is_stale(Some(&l), true, 100));
        assert!(!lease_is_stale(Some(&l), false, 99));
        let other = GpuLease {
            holder: "someone-else".into(),
            ..lease(1000, false)
        };
        assert!(!lease_is_valid(Some(&other), 0));
    }

    #[test]
    fn idle_release() {
        let l = lease(10_000, true);
        assert!(should_release_idle(Some(&l), false, 0, 180, 180));
        assert!(!should_release_idle(Some(&l), false, 0, 180, 179));
        assert!(!should_release_idle(Some(&l), true, 0, 180, 1000));
        assert!(!should_release_idle(None, false, 0, 180, 1000));
    }

    fn eng<'a>(c: &'a FakeChat, i: &'a FakeImage, v: &'a FakeVoice) -> Engines<'a> {
        Engines {
            chat: c,
            image: i,
            voice: v,
        }
    }

    #[tokio::test]
    async fn acquire_pauses_heretic_and_starts_image() {
        let chat = FakeChat::default();
        *chat.up.lock().unwrap() = true;
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        let lines = Mutex::new(Vec::new());
        let l = acquire(
            eng(&chat, &image, &voice),
            CardEngine::Comfyui,
            Some("j1"),
            600,
            1000,
            &|s| lines.lock().unwrap().push(s.to_string()),
        )
        .await
        .unwrap();
        assert!(l.heretic_was_running);
        assert_eq!(l.engine, CardEngine::Comfyui);
        assert_eq!(l.expires_at, 1600);
        assert_eq!(l.job_id.as_deref(), Some("j1"));
        assert_eq!(*chat.log.lock().unwrap(), vec!["chat.stop"]);
        assert_eq!(*image.log.lock().unwrap(), vec!["image.start"]);
        assert!(voice.log.lock().unwrap().is_empty());
        assert!(!chat.is_up().await);
        assert!(image.is_up().await);
        let lines = lines.lock().unwrap();
        assert!(lines[0].contains("Pausing the local model"));
        assert!(lines[1].contains("Starting the image engine"));
    }

    #[tokio::test]
    async fn acquire_does_not_touch_a_sleeping_heretic() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        let l = acquire(
            eng(&chat, &image, &voice),
            CardEngine::Comfyui,
            None,
            600,
            0,
            &|_| {},
        )
        .await
        .unwrap();
        assert!(!l.heretic_was_running);
        assert!(chat.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn acquire_for_voice_stops_a_running_image_engine_first() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        *image.up.lock().unwrap() = true;
        let voice = FakeVoice::default();
        let lines = Mutex::new(Vec::new());
        let l = acquire(
            eng(&chat, &image, &voice),
            CardEngine::Voicelab,
            Some("v1"),
            600,
            1000,
            &|s| lines.lock().unwrap().push(s.to_string()),
        )
        .await
        .unwrap();
        assert_eq!(l.engine, CardEngine::Voicelab);
        assert_eq!(
            *image.log.lock().unwrap(),
            vec!["image.unload", "image.stop"]
        );
        assert_eq!(*voice.log.lock().unwrap(), vec!["voice.start"]);
        assert!(!image.is_up().await);
        assert!(voice.is_up().await);
        let lines = lines.lock().unwrap();
        assert!(lines[0].contains("Stopping the image engine"));
        assert!(lines[1].contains("Starting the voice engine"));
    }

    #[tokio::test]
    async fn bring_up_switches_between_the_engines_and_leaves_a_running_one_alone() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        let e = eng(&chat, &image, &voice);
        bring_up(e, CardEngine::Voicelab, &|_| {}).await.unwrap();
        bring_up(e, CardEngine::Voicelab, &|_| {}).await.unwrap();
        assert_eq!(*voice.log.lock().unwrap(), vec!["voice.start"]);
        bring_up(e, CardEngine::Comfyui, &|_| {}).await.unwrap();
        assert!(!voice.is_up().await);
        assert!(image.is_up().await);
        assert_eq!(
            *voice.log.lock().unwrap(),
            vec!["voice.start", "voice.stop"]
        );
        assert_eq!(*image.log.lock().unwrap(), vec!["image.start"]);
    }

    #[tokio::test]
    async fn a_voice_engine_that_does_not_start_is_an_error() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        *voice.fail_start.lock().unwrap() = true;
        let r = bring_up(eng(&chat, &image, &voice), CardEngine::Voicelab, &|_| {}).await;
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn release_restores_heretic_only_if_it_was_running() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        *image.up.lock().unwrap() = true;
        release(&lease(0, true), eng(&chat, &image, &voice), &|_| {})
            .await
            .unwrap();
        assert_eq!(
            *image.log.lock().unwrap(),
            vec!["image.unload", "image.stop"]
        );
        assert_eq!(*chat.log.lock().unwrap(), vec!["chat.start"]);

        let chat = FakeChat::default();
        let image = FakeImage::default();
        *image.up.lock().unwrap() = true;
        release(&lease(0, false), eng(&chat, &image, &voice), &|_| {})
            .await
            .unwrap();
        assert!(chat.log.lock().unwrap().is_empty());
        assert!(!image.is_up().await);
    }

    #[tokio::test]
    async fn release_stops_the_voice_engine_too() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        *voice.up.lock().unwrap() = true;
        release(&lease(0, false), eng(&chat, &image, &voice), &|_| {})
            .await
            .unwrap();
        assert!(!voice.is_up().await);
        assert_eq!(*voice.log.lock().unwrap(), vec!["voice.stop"]);
        assert!(image.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn release_does_not_restart_a_heretic_that_is_already_up() {
        let chat = FakeChat::default();
        *chat.up.lock().unwrap() = true;
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        release(&lease(0, true), eng(&chat, &image, &voice), &|_| {})
            .await
            .unwrap();
        assert!(chat.log.lock().unwrap().is_empty());
        assert!(image.log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn recover_releases_orphan_lease() {
        let chat = FakeChat::default();
        let image = FakeImage::default();
        let voice = FakeVoice::default();
        *image.up.lock().unwrap() = true;
        let l = lease(0, true);
        let e = eng(&chat, &image, &voice);
        assert!(recover(Some(&l), false, e, &|_| {}).await);
        assert!(chat.is_up().await);
        assert!(!image.is_up().await);
        assert!(!recover(Some(&l), true, e, &|_| {}).await);
        assert!(!recover(None, false, e, &|_| {}).await);
    }
}
