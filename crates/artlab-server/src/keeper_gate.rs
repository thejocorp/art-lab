//! The card keeper in front of the GPU lease (`card_keeper = true`).
//!
//! Before a card job may take the card, the keeper (crates/artlab-card, one
//! owner for the card shared with games, a live app, Heretic and agents)
//! is asked as holder `art_lab`. Only when it grants the card does the lease
//! gate do what it did before: pause Heretic, start the image engine. While the
//! card is ours the keeper lease is renewed every scheduler round; when it asks
//! us to stop (a game started) no card job is claimed any more, the running one
//! is put back in line by the scheduler and the card is given back at once.
//!
//! The keeper is a helper, never a wall: when its directory cannot be used the
//! gate says so once in the log and behaves like the plain lease gate.

use crate::card::LeaseGate;
use crate::config::Config;
use artlab_card::{Holder, Keeper, Outcome, RenewOutcome, Request, StopReason, WaitReason};
use artlab_core::{CardEngine, CardGate, GateAnswer, GateTick, Job, JobKinds};
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The line of a running card job that is put back because a game started.
pub const PAUSED_FOR_GAME: &str = "Paused for the game, starts again after";
/// The line of a running card job that is put back because the keeper lease was lost.
pub const CARD_TAKEN: &str = "The card was taken away; back in line";

pub struct KeeperGate {
    lease: LeaseGate,
    keeper: Arc<Keeper>,
    kinds: JobKinds,
    ttl_secs: i64,
    /// We hold the keeper's lease (set when granted, cleared on release or loss).
    held: AtomicBool,
    /// The keeper asked us to stop: no card job is claimed until `close` ran.
    stopping: AtomicBool,
    /// At the next `close`, leave Heretic alone (a game has the card now).
    quiet_close: AtomicBool,
    /// The keeper cannot be used right now (said in the log once per outage):
    /// behave like the plain lease gate meanwhile.
    bypass: AtomicBool,
}

/// The keeper's own config for this server: the file `card_config` names, else
/// `~/.config/artlab/card.toml` when it exists, else the keeper defaults; the
/// same function the `artlab-card` binary uses, so both decide alike. A file
/// that cannot be used gives the defaults and a warning. `card_dir` in
/// artlab.toml, when set, overrides the folder.
pub fn keeper_config(cfg: &Config) -> artlab_card::Loaded {
    keeper_config_at(cfg, artlab_card::Config::default_path())
}

/// [`keeper_config`] with the default file's path passed in (tests).
pub fn keeper_config_at(
    cfg: &Config,
    default_path: Option<std::path::PathBuf>,
) -> artlab_card::Loaded {
    let mut loaded =
        artlab_card::Config::load_or_default_at(cfg.card_config.as_deref(), default_path);
    if let Some(d) = &cfg.card_dir {
        loaded.config.dir = d.clone();
    }
    loaded
}

/// The gate the config asks for: the keeper in front of the lease, or the
/// lease alone (`card_keeper = false`, or a keeper directory that cannot be
/// used; then a warning is logged once and nothing is blocked).
pub async fn build_gate(cfg: &Config, lease: LeaseGate, kinds: JobKinds) -> Arc<dyn CardGate> {
    if !cfg.card_keeper {
        tracing::info!("card keeper off (card_keeper = false): the GPU lease alone decides");
        return Arc::new(lease);
    }
    let loaded = keeper_config(cfg);
    match (&loaded.warning, &loaded.source) {
        (Some(w), _) => tracing::warn!("{w}"),
        (None, Some(p)) => tracing::info!(
            "card config from {} (policy {:?})",
            p.display(),
            loaded.config.policy
        ),
        (None, None) => tracing::info!("no card config file: the keeper defaults (policy wait)"),
    }
    let kc = loaded.config;
    let ttl = if (1..=kc.max_ttl_secs).contains(&cfg.card_ttl_secs) {
        cfg.card_ttl_secs
    } else {
        tracing::warn!(
            "card_ttl_secs = {} is not between 1 and {}; using 300",
            cfg.card_ttl_secs,
            kc.max_ttl_secs
        );
        300
    };
    let dir = kc.dir.clone();
    let keeper = Arc::new(Keeper::new(kc));
    let probe = {
        let k = keeper.clone();
        tokio::task::spawn_blocking(move || k.status()).await
    };
    match probe {
        Ok(Ok(st)) => {
            tracing::info!(
                "card keeper on: {} (game mode {}, {} lease(s), {} waiting)",
                dir.display(),
                st.game_mode,
                st.leases.len(),
                st.waiters.len()
            );
            Arc::new(KeeperGate::new(lease, keeper, kinds, ttl))
        }
        Ok(Err(e)) => {
            tracing::warn!(
                "card keeper off: cannot use {}: {e}. Jobs run as with card_keeper = false; \
                 fix the directory (owner, mode) and restart the server to use the keeper.",
                dir.display()
            );
            Arc::new(lease)
        }
        Err(e) => {
            tracing::warn!(
                "card keeper off: the probe failed ({e}); jobs run as with card_keeper = false"
            );
            Arc::new(lease)
        }
    }
}

impl KeeperGate {
    pub fn new(lease: LeaseGate, keeper: Arc<Keeper>, kinds: JobKinds, ttl_secs: i64) -> Self {
        Self {
            lease,
            keeper,
            kinds,
            ttl_secs,
            held: AtomicBool::new(false),
            stopping: AtomicBool::new(false),
            quiet_close: AtomicBool::new(false),
            bypass: AtomicBool::new(false),
        }
    }

    fn held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// Our request for the card. `created_hold`: pausing Heretic runs `stop-ai`,
    /// which writes `/run/heretic-hold`; the keeper must not read that as a
    /// game (docs/CARD-KEEPER.md). `vram_gb` is the kind's size from the
    /// kinds file; for a lease we only know by job id it is the whole card.
    fn request(&self, label: &str, vram_gb: f32) -> Request {
        Request::new(Holder::ArtLab, self.ttl_secs)
            .job(label)
            .size(vram_gb, None)
            .created_hold()
    }

    fn label(&self, job: &Job) -> String {
        let short: String = job.id.chars().take(8).collect();
        match self.kinds.get(job.kind.as_str()) {
            Some(d) => format!("{} {short}", d.label),
            None => format!("{} {short}", job.kind),
        }
    }

    /// A keeper call off the async threads (it takes a file lock). `None`: the
    /// keeper cannot be used right now; the caller goes on without it.
    async fn call<T, F>(&self, f: F) -> Option<T>
    where
        T: Send + 'static,
        F: FnOnce(&Keeper) -> artlab_card::Result<T> + Send + 'static,
    {
        let k = self.keeper.clone();
        let result = match tokio::task::spawn_blocking(move || f(&k)).await {
            Ok(r) => r.map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match result {
            Ok(v) => {
                if self.bypass.swap(false, Ordering::SeqCst) {
                    tracing::info!("card keeper usable again");
                }
                Some(v)
            }
            Err(e) => {
                if !self.bypass.swap(true, Ordering::SeqCst) {
                    tracing::warn!(
                        "card keeper not usable ({e}); going on without it, as with card_keeper = false"
                    );
                }
                None
            }
        }
    }

    async fn release_keeper(&self) {
        self.held.store(false, Ordering::SeqCst);
        self.stopping.store(false, Ordering::SeqCst);
        let _ = self.call(|k| k.release(Holder::ArtLab)).await;
    }

    /// The keeper gave us the card, but with a stop request already on it (a
    /// game started between two rounds): do not begin anything.
    fn granted_but_stopping(&self, reason: StopReason) -> GateAnswer {
        self.held.store(true, Ordering::SeqCst);
        self.stopping.store(true, Ordering::SeqCst);
        GateAnswer::Wait(match reason {
            StopReason::GameMode => wait_text(WaitReason::GameMode),
            StopReason::HigherPriority => {
                "Waiting for the card: the local model needs it first".into()
            }
        })
    }

    fn give_back(&self, reason: StopReason) -> GateTick {
        self.stopping.store(true, Ordering::SeqCst);
        self.quiet_close
            .store(reason == StopReason::GameMode, Ordering::SeqCst);
        GateTick::GiveBack(match reason {
            StopReason::GameMode => PAUSED_FOR_GAME.into(),
            StopReason::HigherPriority => {
                "Paused: the card is needed for chat, starts again after".into()
            }
        })
    }
}

/// The plain-words line for a job that waits for the card.
pub fn wait_text(reason: WaitReason) -> String {
    match reason {
        WaitReason::GameMode => "Waiting for the card: a game is running".into(),
        WaitReason::HeldBy { holder, .. } => {
            format!("Waiting for the card: {} has it", holder_name(holder))
        }
        WaitReason::Queued { ahead } => {
            format!("Waiting for the card: {ahead} ahead of us in line")
        }
        WaitReason::RentedCapReached => {
            "Waiting for the card: a game is running and the rented card's budget is used up".into()
        }
        WaitReason::NotRentable => {
            "Waiting for the card: a game is running (this job cannot run on the rented card)"
                .into()
        }
        WaitReason::TooBigForGameMode => {
            "Waiting for the card: a game is running (this job is too big to run next to the game)"
                .into()
        }
    }
}

/// Until the rented worker exists (M6) a `Routed` answer is a wait.
pub const ROUTED_TEXT: &str =
    "Waiting for the card: a game is running (the rented card is not set up yet)";

fn holder_name(h: Holder) -> &'static str {
    match h {
        Holder::Game => "a game",
        Holder::ArtLab => "Art Lab",
        Holder::LiveApp => "The live app",
        Holder::Heretic => "the local model",
        Holder::Agent => "an agent",
    }
}

#[async_trait]
impl CardGate for KeeperGate {
    async fn open_engine(&self) -> Option<CardEngine> {
        if self.bypass.load(Ordering::SeqCst) {
            return self.lease.open_engine().await;
        }
        if self.held() && !self.stopping.load(Ordering::SeqCst) {
            self.lease.open_engine().await
        } else {
            None
        }
    }

    async fn open(
        &self,
        job: &Job,
        status: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> GateAnswer {
        if self.is_open().await {
            // the card is ours already, opened for the other engine: the
            // keeper lease stays, the lease gate hands the card over
            return self.lease.open(job, status).await;
        }
        let req = self.request(&self.label(job), self.kinds.vram_gb_of(job.kind.as_str()));
        let Some(out) = self.call(move |k| k.acquire(&req)).await else {
            return self.lease.open(job, status).await;
        };
        match out {
            Outcome::Granted { lease } => {
                if let (Some(_), Some(reason)) = (lease.stop_requested_at, lease.stop_reason) {
                    return self.granted_but_stopping(reason);
                }
                self.held.store(true, Ordering::SeqCst);
                let answer = self.lease.open(job, status).await;
                if answer != GateAnswer::Open {
                    // The user's OK is needed, or the engines failed: the card is not
                    // ours, so do not sit on the keeper's lease meanwhile
                    self.release_keeper().await;
                }
                answer
            }
            Outcome::Waiting { reason, .. } => GateAnswer::Wait(wait_text(reason)),
            Outcome::Routed { .. } => GateAnswer::Wait(ROUTED_TEXT.into()),
            Outcome::Refused { reason } => GateAnswer::Failed(format!(
                "The card keeper refused the request ({reason:?}). Check card_ttl_secs in artlab.toml."
            )),
        }
    }

    async fn close(&self) {
        let quiet = self.quiet_close.swap(false, Ordering::SeqCst);
        self.lease.close_with(!quiet).await;
        // a lock alone is no proof the card is free: the keeper lease goes only
        // once ComfyUI / Voice Lab are confirmed down; else tick() retries the stop
        if self.lease.engines_down().await {
            self.release_keeper().await;
        } else {
            tracing::warn!("an engine did not stop: keeping the card until it does");
        }
    }

    async fn tick(&self, running_card_job: Option<&str>) -> GateTick {
        let inner = self.lease.tick(running_card_job).await;
        let lease_open = self.lease.is_open().await;
        if !self.held() {
            if !lease_open {
                return inner;
            }
            // The GPU lease is ours but the keeper does not know it (a card job
            // of an HTTP worker ran on across a restart): tell the keeper, or
            // give the card back when it is someone else's now.
            let label = match running_card_job {
                Some(id) => format!("job {}", id.chars().take(8).collect::<String>()),
                None => "idle".to_string(),
            };
            let req = self.request(&label, artlab_core::kinds::WHOLE_CARD_GB);
            return match self.call(move |k| k.acquire(&req)).await {
                Some(Outcome::Granted { lease }) => {
                    self.held.store(true, Ordering::SeqCst);
                    match (lease.stop_requested_at, lease.stop_reason) {
                        (Some(_), Some(reason)) => self.give_back(reason),
                        _ => inner,
                    }
                }
                Some(_) => {
                    self.stopping.store(true, Ordering::SeqCst);
                    GateTick::GiveBack(CARD_TAKEN.into())
                }
                None => inner,
            };
        }
        if !lease_open {
            // the GPU lease ran out or was released: the keeper lease goes too,
            // once the engines are confirmed down (else stop again, keep renewing)
            if self.lease.engines_down().await || self.lease.stop_leftovers().await {
                self.release_keeper().await;
            } else {
                let ttl = self.ttl_secs;
                let _ = self.call(move |k| k.renew(Holder::ArtLab, ttl)).await;
            }
            return inner;
        }
        let ttl = self.ttl_secs;
        match self.call(move |k| k.renew(Holder::ArtLab, ttl)).await {
            Some(RenewOutcome::Renewed { lease }) => {
                match (lease.stop_requested_at, lease.stop_reason) {
                    (Some(_), Some(reason)) => self.give_back(reason),
                    _ => inner,
                }
            }
            Some(RenewOutcome::NotHeld) => {
                // expired, revoked or wiped: the card is not ours any more
                self.held.store(false, Ordering::SeqCst);
                self.stopping.store(true, Ordering::SeqCst);
                GateTick::GiveBack(CARD_TAKEN.into())
            }
            None => inner,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artlab_card::signal::ManualSignal;
    use artlab_card::store::{Liveness, ManualClock, MemStore, Store};
    use artlab_card::{Class, Signals, State};
    use artlab_core::{
        ChatEngine, EngineResult, ImageEngine, JobEvent, JobKind, OutputImage, Progress,
    };
    use artlab_db::Db;
    use serde_json::Value;
    use std::sync::atomic::AtomicUsize;

    const T0: i64 = 1_000_000;

    #[derive(Default)]
    struct FakeChat {
        up: AtomicBool,
        stops: AtomicUsize,
        starts: AtomicUsize,
    }
    #[async_trait]
    impl ChatEngine for FakeChat {
        async fn is_up(&self) -> bool {
            self.up.load(Ordering::SeqCst)
        }
        async fn stop(&self) -> EngineResult<()> {
            self.stops.fetch_add(1, Ordering::SeqCst);
            self.up.store(false, Ordering::SeqCst);
            Ok(())
        }
        async fn start(&self) -> EngineResult<()> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            self.up.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeImage {
        up: AtomicBool,
        /// `stop` fails and leaves the engine up.
        stuck: AtomicBool,
    }
    #[async_trait]
    impl ImageEngine for FakeImage {
        async fn is_up(&self) -> bool {
            self.up.load(Ordering::SeqCst)
        }
        async fn start(&self) -> EngineResult<()> {
            self.up.store(true, Ordering::SeqCst);
            Ok(())
        }
        async fn stop(&self) -> EngineResult<()> {
            if self.stuck.load(Ordering::SeqCst) {
                return Err(artlab_core::EngineError::Failed("stuck".into()));
            }
            self.up.store(false, Ordering::SeqCst);
            Ok(())
        }
        async fn upload_image(&self, name: &str, _b: Vec<u8>) -> EngineResult<String> {
            Ok(name.to_string())
        }
        async fn run(
            &self,
            _g: Value,
            _p: &(dyn Fn(Progress) + Send + Sync),
        ) -> EngineResult<Vec<OutputImage>> {
            Ok(vec![])
        }
        async fn unload(&self) -> EngineResult<()> {
            Ok(())
        }
        async fn interrupt(&self) -> EngineResult<()> {
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeVoice {
        up: AtomicBool,
    }
    #[async_trait]
    impl artlab_core::VoiceEngine for FakeVoice {
        async fn is_up(&self) -> bool {
            self.up.load(Ordering::SeqCst)
        }
        async fn start(&self) -> EngineResult<()> {
            self.up.store(true, Ordering::SeqCst);
            Ok(())
        }
        async fn stop(&self) -> EngineResult<()> {
            self.up.store(false, Ordering::SeqCst);
            Ok(())
        }
    }

    struct Alive;
    impl Liveness for Alive {
        fn alive(&self, _: u32) -> bool {
            true
        }
    }

    /// A store that is broken (the directory is gone, say).
    struct BrokenStore;
    impl Store for BrokenStore {
        fn transact(&self, _: &mut dyn FnMut(&mut State)) -> artlab_card::Result<()> {
            Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "no").into())
        }
    }

    struct Rig {
        gate: KeeperGate,
        store: Arc<MemStore>,
        signal: Arc<ManualSignal>,
        clock: Arc<ManualClock>,
        chat: Arc<FakeChat>,
        image: Arc<FakeImage>,
        voice: Arc<FakeVoice>,
        db: Db,
    }

    fn keeper_over(
        store: Arc<MemStore>,
        signal: Arc<ManualSignal>,
        clock: Arc<ManualClock>,
    ) -> Keeper {
        Keeper::with_parts(
            artlab_card::Config::in_dir("/nonexistent"),
            Box::new(store),
            Box::new(signal),
            Box::new(clock),
            Arc::new(Alive),
        )
    }

    /// A gate over a keeper that uses `store`; `mem` is the store the tests
    /// look into (the same one, unless the store is a broken one).
    async fn build(store: Box<dyn Store>, mem: Arc<MemStore>) -> Rig {
        let signal = Arc::new(ManualSignal::default());
        let clock = Arc::new(ManualClock::new(T0));
        let keeper = Keeper::with_parts(
            artlab_card::Config::in_dir("/nonexistent"),
            store,
            Box::new(signal.clone()),
            Box::new(clock.clone()),
            Arc::new(Alive),
        );
        let db = Db::open_memory().await.unwrap();
        let chat = Arc::new(FakeChat::default());
        let image = Arc::new(FakeImage::default());
        let (events, _) = tokio::sync::broadcast::channel::<JobEvent>(16);
        let voice = Arc::new(FakeVoice::default());
        let lease = LeaseGate::new(
            db.clone(),
            chat.clone(),
            image.clone(),
            voice.clone(),
            kinds(),
            events,
            600,
        );
        let gate = KeeperGate::new(lease, Arc::new(keeper), kinds(), 60);
        Rig {
            gate,
            store: mem,
            signal,
            clock,
            chat,
            image,
            voice,
            db,
        }
    }

    async fn rig() -> Rig {
        let mem = Arc::new(MemStore::default());
        build(Box::new(mem.clone()), mem).await
    }

    async fn broken_rig() -> Rig {
        build(Box::new(BrokenStore), Arc::new(MemStore::default())).await
    }

    impl Rig {
        fn game(&self, on: bool) {
            self.signal.set(Signals {
                markers: on,
                hold_file: false,
            });
        }
        fn art_lab_lease(&self) -> Option<artlab_card::Lease> {
            self.store.snapshot().lease_of(Holder::ArtLab).cloned()
        }
        async fn db_lease_valid(&self) -> bool {
            self.gate.lease.is_open().await
        }
    }

    /// The six built-in kinds plus the voice kinds (engine voicelab).
    fn kinds() -> JobKinds {
        JobKinds::from_toml(include_str!("../../../deploy/jobkinds.voice.toml.example")).unwrap()
    }

    fn voice_job(id: &str) -> Job {
        Job::new(id.into(), JobKind::new("speech"), "{}".into(), T0)
    }

    fn job(id: &str, pause_ok: bool) -> Job {
        let mut j = Job::new(id.into(), JobKind::new("text2img"), "{}".into(), T0);
        j.pause_ok = pause_ok;
        j
    }

    async fn open(r: &Rig, j: &Job) -> GateAnswer {
        r.gate.open(j, &|_| {}).await
    }

    #[tokio::test]
    async fn a_game_makes_card_jobs_wait_and_its_end_lets_them_in() {
        let r = rig().await;
        r.game(true);
        assert_eq!(
            open(&r, &job("j1", false)).await,
            GateAnswer::Wait("Waiting for the card: a game is running".into())
        );
        assert!(!r.gate.is_open().await);
        assert!(!r.image.is_up().await, "no engine was started");
        assert!(r.art_lab_lease().is_none());
        // in line meanwhile
        assert_eq!(r.store.snapshot().waiters.len(), 1);

        r.game(false);
        assert_eq!(open(&r, &job("j1", false)).await, GateAnswer::Open);
        assert!(r.gate.is_open().await);
        assert!(r.image.is_up().await);
        let l = r.art_lab_lease().expect("the keeper lease is ours");
        assert!(l.created_hold, "our pause writes the hold file; say so");
        assert_eq!(l.class, Class::Batch);
        assert_eq!(l.job.as_deref(), Some("Picture from words j1"));
        assert!(r.store.snapshot().waiters.is_empty());
        assert_eq!(r.gate.tick(Some("j1")).await, GateTick::Fine);
    }

    #[tokio::test]
    async fn a_game_starting_while_we_hold_the_card_gives_it_back_quietly() {
        let r = rig().await;
        r.chat.up.store(true, Ordering::SeqCst);
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
        assert_eq!(r.chat.stops.load(Ordering::SeqCst), 1, "Heretic paused");
        assert!(r.image.is_up().await);

        r.game(true);
        assert_eq!(
            r.gate.tick(Some("j1")).await,
            GateTick::GiveBack(PAUSED_FOR_GAME.into())
        );
        assert!(!r.gate.is_open().await, "no new card job starts");
        // another card job asking now waits too (we still hold the keeper lease, with a stop on it)
        assert_eq!(
            open(&r, &job("j2", true)).await,
            GateAnswer::Wait("Waiting for the card: a game is running".into())
        );

        r.gate.close().await;
        assert!(!r.image.is_up().await, "the image engine is stopped");
        assert_eq!(
            r.chat.starts.load(Ordering::SeqCst),
            0,
            "Heretic is left alone: the game wrapper brings it back"
        );
        assert!(r.art_lab_lease().is_none());
        assert!(!r.db_lease_valid().await);
        // while the game runs: waiting; after it: the card is ours again, Heretic still paused
        assert!(matches!(
            open(&r, &job("j1", true)).await,
            GateAnswer::Wait(_)
        ));
        r.game(false);
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
    }

    #[tokio::test]
    async fn the_card_is_reclaimed_only_after_the_engine_is_confirmed_down() {
        let r = rig().await;
        assert_eq!(open(&r, &job("j1", false)).await, GateAnswer::Open);
        r.image.stuck.store(true, Ordering::SeqCst);
        r.game(true);
        assert_eq!(
            r.gate.tick(Some("j1")).await,
            GateTick::GiveBack(PAUSED_FOR_GAME.into())
        );
        r.gate.close().await;
        // the stop failed: ComfyUI still holds video memory, so the card is not given up
        assert!(r.image.is_up().await);
        assert!(r.art_lab_lease().is_some(), "the keeper lease stays");
        r.gate.tick(None).await;
        assert!(r.art_lab_lease().is_some(), "still stuck, still ours");
        // the engine finally stops: the next round releases
        r.image.stuck.store(false, Ordering::SeqCst);
        r.gate.tick(None).await;
        assert!(!r.image.is_up().await);
        assert!(r.art_lab_lease().is_none());
    }

    #[tokio::test]
    async fn the_idle_release_still_brings_heretic_back() {
        let r = rig().await;
        r.chat.up.store(true, Ordering::SeqCst);
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
        assert_eq!(r.gate.tick(None).await, GateTick::Fine);
        r.gate.close().await;
        assert!(!r.image.is_up().await);
        assert_eq!(r.chat.starts.load(Ordering::SeqCst), 1);
        assert!(r.art_lab_lease().is_none());
    }

    #[tokio::test]
    async fn waiting_for_jos_ok_does_not_sit_on_the_keeper_lease() {
        let r = rig().await;
        r.chat.up.store(true, Ordering::SeqCst);
        assert_eq!(open(&r, &job("j1", false)).await, GateAnswer::NeedOk);
        assert!(
            r.art_lab_lease().is_none(),
            "released while the OK is pending"
        );
        assert!(!r.gate.is_open().await);
        assert_eq!(r.chat.stops.load(Ordering::SeqCst), 0);
        // the OK comes: granted again
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
        assert!(r.art_lab_lease().is_some());
    }

    #[tokio::test]
    async fn another_holder_blocks_us_until_it_lets_go() {
        let r = rig().await;
        let agent = keeper_over(r.store.clone(), r.signal.clone(), r.clock.clone());
        agent
            .acquire(&Request::new(Holder::Agent, 60).pid(None))
            .unwrap();
        assert_eq!(
            open(&r, &job("j1", false)).await,
            GateAnswer::Wait("Waiting for the card: an agent has it".into())
        );
        agent.release(Holder::Agent).unwrap();
        assert_eq!(open(&r, &job("j1", false)).await, GateAnswer::Open);
    }

    #[tokio::test]
    async fn a_lost_keeper_lease_gives_the_card_back_the_normal_way() {
        let r = rig().await;
        r.chat.up.store(true, Ordering::SeqCst);
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
        // the server hung: the keeper lease ran out (ttl 60)
        r.clock.advance(61);
        assert_eq!(
            r.gate.tick(Some("j1")).await,
            GateTick::GiveBack(CARD_TAKEN.into())
        );
        assert!(!r.gate.is_open().await);
        r.gate.close().await;
        assert_eq!(
            r.chat.starts.load(Ordering::SeqCst),
            1,
            "no game known: Heretic comes back"
        );
        assert!(!r.image.is_up().await);
    }

    #[tokio::test]
    async fn a_gpu_lease_the_keeper_does_not_know_is_registered_or_given_back() {
        // an HTTP worker's card job ran on across a server restart: the DB
        // lease is valid, the new process holds no keeper lease yet
        let r = rig().await;
        r.db.set_lease(&artlab_core::GpuLease {
            holder: artlab_core::lease::HOLDER.into(),
            job_id: Some("j9".into()),
            since: T0,
            expires_at: artlab_core::now() + 600,
            heretic_was_running: false,
            engine: CardEngine::Comfyui,
        })
        .await
        .unwrap();
        assert!(!r.gate.is_open().await, "not until the keeper agrees");
        assert_eq!(r.gate.tick(Some("j9")).await, GateTick::Fine);
        assert!(r.gate.is_open().await);
        assert_eq!(r.art_lab_lease().unwrap().job.as_deref(), Some("job j9"));

        // the same, but someone else has the card now: give it back
        r.gate.close().await;
        let agent = keeper_over(r.store.clone(), r.signal.clone(), r.clock.clone());
        agent
            .acquire(&Request::new(Holder::Agent, 60).pid(None))
            .unwrap();
        r.db.set_lease(&artlab_core::GpuLease {
            holder: artlab_core::lease::HOLDER.into(),
            job_id: None,
            since: T0,
            expires_at: artlab_core::now() + 600,
            heretic_was_running: false,
            engine: CardEngine::Comfyui,
        })
        .await
        .unwrap();
        assert_eq!(
            r.gate.tick(None).await,
            GateTick::GiveBack(CARD_TAKEN.into())
        );
    }

    #[tokio::test]
    async fn when_the_gpu_lease_goes_the_keeper_lease_goes_too() {
        let r = rig().await;
        assert_eq!(open(&r, &job("j1", false)).await, GateAnswer::Open);
        r.db.clear_lease().await.unwrap();
        assert_eq!(r.gate.tick(None).await, GateTick::Fine);
        assert!(r.art_lab_lease().is_none());
        assert!(!r.gate.is_open().await);
    }

    #[tokio::test]
    async fn an_unusable_keeper_is_bypassed_not_blocking() {
        let r = broken_rig().await;
        r.chat.up.store(true, Ordering::SeqCst);
        assert_eq!(open(&r, &job("j1", true)).await, GateAnswer::Open);
        assert!(r.gate.is_open().await, "as with card_keeper = false");
        assert_eq!(r.gate.tick(Some("j1")).await, GateTick::Fine);
        assert!(r.gate.is_open().await);
        r.gate.close().await;
        assert!(!r.image.is_up().await);
        assert_eq!(r.chat.starts.load(Ordering::SeqCst), 1);
        assert!(r.gate.bypass.load(Ordering::SeqCst));
    }

    #[test]
    fn wait_texts_are_plain_words() {
        assert_eq!(
            wait_text(WaitReason::GameMode),
            "Waiting for the card: a game is running"
        );
        assert_eq!(
            wait_text(WaitReason::HeldBy {
                holder: Holder::LiveApp,
                class: Class::Batch
            }),
            "Waiting for the card: The live app has it"
        );
        assert_eq!(
            wait_text(WaitReason::HeldBy {
                holder: Holder::Game,
                class: Class::Game
            }),
            "Waiting for the card: a game has it"
        );
        assert_eq!(
            wait_text(WaitReason::Queued { ahead: 2 }),
            "Waiting for the card: 2 ahead of us in line"
        );
        for r in [
            WaitReason::RentedCapReached,
            WaitReason::NotRentable,
            WaitReason::TooBigForGameMode,
        ] {
            assert!(wait_text(r).starts_with("Waiting for the card: a game is running"));
        }
        assert!(ROUTED_TEXT.contains("rented card is not set up yet"));
    }

    #[tokio::test]
    async fn a_voice_job_opens_the_card_with_voice_lab_and_an_image_job_switches_it_back() {
        let r = rig().await;
        r.image.up.store(true, Ordering::SeqCst); // ComfyUI runs when the voice job comes
        assert_eq!(open(&r, &voice_job("v1")).await, GateAnswer::Open);
        assert_eq!(r.gate.open_engine().await, Some(CardEngine::Voicelab));
        assert!(r.voice.up.load(Ordering::SeqCst));
        assert!(!r.image.up.load(Ordering::SeqCst), "ComfyUI stopped first");
        assert!(r.art_lab_lease().is_some());
        assert_eq!(
            r.db.lease().await.unwrap().unwrap().engine,
            CardEngine::Voicelab
        );

        // the other engine is asked for: the card is handed over, the keeper lease stays
        assert_eq!(open(&r, &job("p1", false)).await, GateAnswer::Open);
        assert_eq!(r.gate.open_engine().await, Some(CardEngine::Comfyui));
        assert!(r.image.up.load(Ordering::SeqCst));
        assert!(
            !r.voice.up.load(Ordering::SeqCst),
            "Voice Lab stopped first"
        );
        assert!(r.art_lab_lease().is_some());
        assert_eq!(r.chat.stops.load(Ordering::SeqCst), 0);

        // closing stops whichever engine is open
        r.gate.close().await;
        assert!(!r.image.up.load(Ordering::SeqCst));
        assert_eq!(r.gate.open_engine().await, None);
        assert!(r.art_lab_lease().is_none());
    }

    #[tokio::test]
    async fn the_request_carries_the_kinds_video_memory_whole_card_by_default() {
        let r = rig().await;
        // text2img says 14 (ComfyUI), speech 8 (Voice Lab); a kind the file does
        // not know, or one without vram_gb, is the whole card
        for (job, gb) in [
            (job("p1", false), 14.0),
            (voice_job("v1"), 8.0),
            (
                Job::new("m1".into(), JobKind::new("mystery"), "{}".into(), T0),
                24.0,
            ),
        ] {
            assert_eq!(open(&r, &job).await, GateAnswer::Open, "{}", job.kind);
            let l = r.art_lab_lease().unwrap();
            assert_eq!(l.size.vram_gb, gb, "{}", job.kind);
            assert_eq!(l.size.remote_cost_cents, None);
            r.gate.close().await;
        }
        let unsized_kinds = JobKinds::from_toml(
            "[[kind]]\nid = \"text2img\"\nlabel = \"P\"\nneeds_card = true\nworker_class = \"comfyui\"\n",
        )
        .unwrap();
        assert_eq!(unsized_kinds.vram_gb_of("text2img"), 24.0);
    }

    #[test]
    fn the_server_reads_the_same_card_config_as_the_binary() {
        let d = tempfile::tempdir().unwrap();
        let text =
            "no_hold_file = true\nstop_grace_secs = 12\n[policy.small_only]\nmax_vram_gb = 6.0\n";
        let file = d.path().join("card.toml");
        std::fs::write(&file, text).unwrap();
        let want = artlab_card::Config::from_toml(text).unwrap();
        assert_eq!(
            want.policy,
            artlab_card::Policy::SmallOnly { max_vram_gb: 6.0 }
        );

        // named in artlab.toml
        let cfg = Config {
            card_config: Some(file.clone()),
            ..Config::default()
        };
        let got = keeper_config_at(&cfg, None);
        assert_eq!(got.config, want);
        assert_eq!(got.source.as_deref(), Some(file.as_path()));
        assert_eq!(got.warning, None);

        // not named: the default file, when it is there (the binary's lookup)
        let got = keeper_config_at(&Config::default(), Some(file.clone()));
        assert_eq!(got.config, want);
        // the binary's own loader gives the very same config
        assert_eq!(
            artlab_card::Config::load_or_default_at(None, Some(file.clone())).config,
            got.config
        );

        // no file anywhere: the keeper defaults (policy wait)
        let got = keeper_config_at(&Config::default(), Some(d.path().join("missing.toml")));
        assert_eq!(got.config, artlab_card::Config::default());
        assert_eq!(got.config.policy, artlab_card::Policy::Wait);
        assert_eq!((got.source, got.warning), (None, None));

        // card_dir in artlab.toml only moves the folder
        let cfg = Config {
            card_config: Some(file.clone()),
            card_dir: Some("/run/x/artlab-card".into()),
            ..Config::default()
        };
        let got = keeper_config_at(&cfg, None).config;
        assert_eq!(got.dir, std::path::PathBuf::from("/run/x/artlab-card"));
        assert_eq!(
            artlab_card::Config {
                dir: want.dir.clone(),
                ..got
            },
            want
        );
    }

    #[test]
    fn a_bad_card_config_gives_the_defaults_and_a_warning() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("card.toml");
        std::fs::write(&bad, "policy = \"sometimes\"\n").unwrap();
        for cfg in [
            Config {
                card_config: Some(bad.clone()),
                ..Config::default()
            },
            Config {
                card_config: Some(d.path().join("not-there.toml")),
                ..Config::default()
            },
        ] {
            let got = keeper_config_at(&cfg, None);
            assert_eq!(got.config, artlab_card::Config::default());
            assert_eq!(got.source, None);
            let w = got.warning.expect("a clear warning");
            assert!(w.contains("card config") && w.contains(".toml"), "{w}");
            assert!(w.contains("policy wait"), "{w}");
        }
        // the unusable default file does not stop the server either
        let got = keeper_config_at(&Config::default(), Some(bad));
        assert_eq!(got.config.policy, artlab_card::Policy::Wait);
        assert!(got.warning.is_some());
    }
}
