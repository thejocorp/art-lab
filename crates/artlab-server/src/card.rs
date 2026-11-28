//! The card gate as it worked before the card keeper: the GPU lease row in
//! SQLite, Heretic paused and the image engine started through the helper
//! (`artlab_core::lease`). With `card_keeper = true` (the default) the
//! `KeeperGate` (`keeper_gate.rs`) wraps it and asks the card keeper first.

use artlab_core::lease::{self, Engines, LeaseDecision, LeaseState};
use artlab_core::{
    now, CardEngine, CardGate, ChatEngine, GateAnswer, GateTick, GpuLease, ImageEngine, Job,
    JobEvent, JobKinds, VoiceEngine,
};
use artlab_db::Db;
use async_trait::async_trait;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::broadcast;

pub struct LeaseGate {
    db: Db,
    chat: Arc<dyn ChatEngine>,
    image: Arc<dyn ImageEngine>,
    voice: Arc<dyn VoiceEngine>,
    kinds: JobKinds,
    events: broadcast::Sender<JobEvent>,
    ttl_secs: i64,
    /// The card is being handed from one engine to the other: it counts as
    /// closed until the new engine answers, so no claim slips in meanwhile.
    switching: AtomicBool,
}

impl LeaseGate {
    pub fn new(
        db: Db,
        chat: Arc<dyn ChatEngine>,
        image: Arc<dyn ImageEngine>,
        voice: Arc<dyn VoiceEngine>,
        kinds: JobKinds,
        events: broadcast::Sender<JobEvent>,
        ttl_secs: i64,
    ) -> Self {
        Self {
            db,
            chat,
            image,
            voice,
            kinds,
            events,
            ttl_secs,
            switching: AtomicBool::new(false),
        }
    }

    fn engines(&self) -> Engines<'_> {
        Engines {
            chat: self.chat.as_ref(),
            image: self.image.as_ref(),
            voice: self.voice.as_ref(),
        }
    }

    /// The engine a job needs on the card (ComfyUI for a kind that says nothing).
    fn engine_for(&self, job: &Job) -> CardEngine {
        self.kinds.engine_of(job.kind.as_str()).unwrap_or_default()
    }

    async fn emit_engines(&self) {
        let (heretic_up, comfy_up) = tokio::join!(self.chat.is_up(), self.image.is_up());
        let lease_holder = self.db.lease().await.ok().flatten().map(|l| l.holder);
        let _ = self.events.send(JobEvent::Engines {
            heretic_up,
            comfy_up,
            lease_holder,
        });
    }

    async fn always_allow(&self) -> bool {
        matches!(
            self.db.setting(crate::state::SETTING_ALWAYS_ALLOW).await,
            Ok(Some(v)) if v == "1"
        )
    }

    /// Give the card back and forget the lease row.
    async fn release(&self, lease_row: Option<&GpuLease>) {
        if let Some(l) = lease_row {
            if let Err(e) =
                lease::release(l, self.engines(), &|s| tracing::info!("release: {s}")).await
            {
                tracing::error!("release: {e}");
            }
        }
        if let Err(e) = self.db.clear_lease().await {
            tracing::error!("clear lease: {e}");
        }
        self.emit_engines().await;
    }

    /// Neither card engine answers any more: only then is the card free.
    pub(crate) async fn engines_down(&self) -> bool {
        !self.image.is_up().await && !self.voice.is_up().await
    }

    /// Stop what is still up (no lease row needed, Heretic untouched); true
    /// when both engines are down afterwards.
    pub(crate) async fn stop_leftovers(&self) -> bool {
        let row = GpuLease {
            holder: "cleanup".into(),
            job_id: None,
            since: now(),
            expires_at: now(),
            heretic_was_running: false,
            engine: CardEngine::default(),
        };
        if let Err(e) =
            lease::release(&row, self.engines(), &|s| tracing::info!("release: {s}")).await
        {
            tracing::error!("stop leftovers: {e}");
        }
        self.engines_down().await
    }

    /// Give the card back. `restart_heretic = false` leaves Heretic as it is
    /// even when we paused it: used when a game took the card, because the
    /// game wrapper lends the card itself and brings Heretic back when the
    /// game ends (`heretic-start` would lift its hold in the middle of the
    /// game, see docs/CARD-KEEPER.md).
    pub(crate) async fn close_with(&self, restart_heretic: bool) {
        let mut l = self.db.lease().await.ok().flatten();
        if !restart_heretic {
            if let Some(l) = l.as_mut() {
                l.heretic_was_running = false;
            }
        }
        self.release(l.as_ref()).await;
    }

    /// The card is open for the other engine and no card job of it runs (the
    /// scheduler checked): stop that one, start the job's. Heretic and the
    /// lease row's other fields stay as they are. A failed hand-over gives
    /// the card back, like a failed first open.
    async fn switch(
        &self,
        mut lease_row: GpuLease,
        want: CardEngine,
        job: &Job,
        status: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> GateAnswer {
        self.switching.store(true, Ordering::SeqCst);
        let answer = match lease::bring_up(self.engines(), want, status).await {
            Ok(()) => {
                lease_row.engine = want;
                lease_row.job_id = Some(job.id.clone());
                lease_row.expires_at = now() + self.ttl_secs;
                match self.db.set_lease(&lease_row).await {
                    Ok(()) => GateAnswer::Open,
                    Err(e) => GateAnswer::Failed(format!("database: {e}")),
                }
            }
            Err(e) => {
                self.release(Some(&lease_row)).await;
                GateAnswer::Failed(format!(
                    "Could not switch the card to the {}: {e}. Check the engine log.",
                    want.plain_name()
                ))
            }
        };
        self.switching.store(false, Ordering::SeqCst);
        if answer == GateAnswer::Open {
            self.emit_engines().await;
        }
        answer
    }
}

#[async_trait]
impl CardGate for LeaseGate {
    async fn open_engine(&self) -> Option<CardEngine> {
        if self.switching.load(Ordering::SeqCst) {
            return None;
        }
        let row = self.db.lease().await.ok().flatten()?;
        lease::lease_is_valid(Some(&row), now()).then_some(row.engine)
    }

    async fn open(
        &self,
        job: &Job,
        status: &(dyn for<'a> Fn(&'a str) + Send + Sync),
    ) -> GateAnswer {
        let lease_row = match self.db.lease().await {
            Ok(l) => l,
            Err(e) => return GateAnswer::Failed(format!("database: {e}")),
        };
        let t = now();
        let want = self.engine_for(job);
        if let Some(open) = lease_row
            .as_ref()
            .filter(|l| lease::lease_is_valid(Some(l), t))
        {
            if open.engine != want {
                return self.switch(open.clone(), want, job, status).await;
            }
        }
        let decision = lease::decide(LeaseState {
            lease_valid: lease::lease_is_valid(lease_row.as_ref(), t),
            heretic_up: self.chat.is_up().await,
            pause_ok: job.pause_ok,
            always_allow: self.always_allow().await,
        });
        match decision {
            LeaseDecision::Ready => {
                if let Some(mut l) = lease_row {
                    l.job_id = Some(job.id.clone());
                    l.expires_at = t + self.ttl_secs;
                    if let Err(e) = self.db.set_lease(&l).await {
                        tracing::warn!("lease renew: {e}");
                    }
                }
                GateAnswer::Open
            }
            LeaseDecision::NeedOk => GateAnswer::NeedOk,
            LeaseDecision::Acquire { .. } => {
                let got = lease::acquire(
                    self.engines(),
                    want,
                    Some(&job.id),
                    self.ttl_secs,
                    now(),
                    status,
                )
                .await;
                match got {
                    Ok(l) => {
                        if let Err(e) = self.db.set_lease(&l).await {
                            return GateAnswer::Failed(format!("database: {e}"));
                        }
                        self.emit_engines().await;
                        GateAnswer::Open
                    }
                    Err(e) => {
                        // do not keep a half lease
                        let l = self.db.lease().await.ok().flatten();
                        self.release(l.as_ref()).await;
                        GateAnswer::Failed(format!(
                            "Could not get the card: {e}. Check the engine log."
                        ))
                    }
                }
            }
        }
    }

    async fn close(&self) {
        self.close_with(true).await;
    }

    async fn tick(&self, running_card_job: Option<&str>) -> GateTick {
        let Ok(lease_row) = self.db.lease().await else {
            return GateTick::Fine;
        };
        let t = now();
        if lease::lease_is_stale(lease_row.as_ref(), running_card_job.is_some(), t) {
            tracing::warn!("stale lease found; releasing");
            self.release(lease_row.as_ref()).await;
            return GateTick::Fine;
        }
        let Some(mut l) = lease_row else {
            return GateTick::Fine;
        };
        // while a card job runs the lease stays alive and points at it; after
        // the job it points at nothing and starts a fresh TTL (the idle timer
        // decides when the card goes back)
        let renew = match running_card_job {
            Some(id) => l.job_id.as_deref() != Some(id) || l.expires_at < t + self.ttl_secs / 2,
            None => l.job_id.is_some(),
        };
        if renew {
            l.job_id = running_card_job.map(str::to_string);
            l.expires_at = t + self.ttl_secs;
            if let Err(e) = self.db.set_lease(&l).await {
                tracing::warn!("lease renew: {e}");
            }
        }
        GateTick::Fine
    }
}
