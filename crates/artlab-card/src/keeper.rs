//! The keeper: glue between the pure decisions (`decide`) and the I/O traits.
//! Every call is one locked step: load, clean up, decide, apply, save.

use crate::decide::{self, game_mode, Action, Ctx, Decision, RefuseReason, Signals, WaitReason};
use crate::model::{Config, Holder, Lease, Policy, Request, State, Waiter};
use crate::signal::{FileSignal, GameSignal};
use crate::store::{
    Clock, FileStore, Liveness, NoSpend, ProcLiveness, SpendLedger, Store, SystemClock,
};
use crate::Result;
use serde::Serialize;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The answer to `acquire`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum Outcome {
    /// You hold the card until `lease.expires_at`; renew before that. If
    /// `lease.stop_requested_at` is set you are being asked to stop.
    Granted {
        lease: Lease,
    },
    /// Not now. You are in line (`position` 0 = next); ask again.
    Waiting {
        reason: WaitReason,
        position: usize,
        retry_after_secs: u32,
    },
    /// Do not use this card: run on the rented card (policy `rented`).
    Routed {
        cost_cents: u32,
    },
    Refused {
        reason: RefuseReason,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum RenewOutcome {
    /// Still yours. Look at `lease.stop_requested_at`: when set, finish up and release.
    Renewed { lease: Lease },
    /// Expired, revoked or released: you do not hold the card any more.
    NotHeld,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "outcome")]
pub enum ReleaseOutcome {
    Released,
    NotHeld,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub now: i64,
    pub game_mode: bool,
    pub policy: Policy,
    pub leases: Vec<Lease>,
    /// In the order the card is handed out.
    pub waiters: Vec<Waiter>,
}

pub struct Keeper {
    cfg: Config,
    store: Box<dyn Store>,
    signal: Box<dyn GameSignal>,
    clock: Box<dyn Clock>,
    live: Arc<dyn Liveness>,
    spend: Box<dyn SpendLedger>,
}

impl Keeper {
    /// The real thing: files under `cfg.dir`, the system clock, /proc.
    pub fn new(cfg: Config) -> Keeper {
        let live: Arc<dyn Liveness> = Arc::new(ProcLiveness);
        let store = FileStore::new(cfg.dir.clone(), Duration::from_millis(cfg.lock_timeout_ms));
        let signal = FileSignal::new(&cfg, live.clone());
        Keeper {
            cfg,
            store: Box::new(store),
            signal: Box::new(signal),
            clock: Box::new(SystemClock),
            live,
            spend: Box::new(NoSpend),
        }
    }

    /// Everything injected (tests, or other storage).
    pub fn with_parts(
        cfg: Config,
        store: Box<dyn Store>,
        signal: Box<dyn GameSignal>,
        clock: Box<dyn Clock>,
        live: Arc<dyn Liveness>,
    ) -> Keeper {
        Keeper {
            cfg,
            store,
            signal,
            clock,
            live,
            spend: Box::new(NoSpend),
        }
    }

    pub fn with_spend(mut self, spend: Box<dyn SpendLedger>) -> Keeper {
        self.spend = spend;
        self
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    fn ctx(&self, signals: Signals) -> Ctx<'_> {
        let now = self.clock.now();
        Ctx {
            now,
            signals,
            cfg: &self.cfg,
            spend: self.spend.spent(now),
        }
    }

    fn clean_up(&self, st: &mut State, ctx: &Ctx) -> Vec<Action> {
        let acts = decide::housekeep(st, ctx, &|p| self.live.alive(p));
        for a in &acts {
            tracing::info!(?a, "card keeper");
        }
        decide::apply(st, &acts, ctx.now);
        acts
    }

    /// Ask for the card. Call it again with the same request while it says
    /// `Waiting` (every `retry_after_secs`); that keeps your place in line.
    /// Give up with `release`.
    pub fn acquire(&self, req: &Request) -> Result<Outcome> {
        let signals = self.signal.read();
        let mut out = None;
        self.store.transact(&mut |st| {
            let ctx = self.ctx(signals);
            self.clean_up(st, &ctx);
            let decision = decide::decide(st, req, &ctx);
            let outcome = self.settle(st, req, decision, ctx.now);
            // a waiting game turns game mode on: ask the holders to stop now
            self.clean_up(st, &ctx);
            out = Some(self.refresh(st, outcome));
        })?;
        Ok(out.expect("transact ran the closure"))
    }

    fn settle(&self, st: &mut State, req: &Request, d: Decision, now: i64) -> Outcome {
        match d {
            Decision::Grant { alongside } => {
                st.waiters.retain(|w| w.holder != req.holder);
                if let Some(l) = st.leases.iter_mut().find(|l| l.holder == req.holder) {
                    // asked again while holding: a renewal
                    l.expires_at = now + req.ttl_secs;
                    l.pid = req.pid.or(l.pid);
                    if req.job.is_some() {
                        l.job = req.job.clone();
                    }
                } else {
                    st.leases.push(decide::new_lease(req, alongside, now));
                }
                Outcome::Granted {
                    lease: st.lease_of(req.holder).cloned().expect("just stored"),
                }
            }
            Decision::Wait { reason } => {
                let w = decide::new_waiter(st.waiter_of(req.holder), req, now);
                st.waiters.retain(|x| x.holder != req.holder);
                st.waiters.push(w);
                let position = st
                    .queue_order()
                    .iter()
                    .position(|w| w.holder == req.holder)
                    .unwrap_or(0);
                Outcome::Waiting {
                    reason,
                    position,
                    retry_after_secs: 2,
                }
            }
            Decision::Route { cost_cents } => {
                st.waiters.retain(|w| w.holder != req.holder);
                Outcome::Routed { cost_cents }
            }
            Decision::Refuse { reason } => {
                st.waiters.retain(|w| w.holder != req.holder);
                Outcome::Refused { reason }
            }
        }
    }

    /// Re-read a granted lease after the second clean-up (it may carry a stop request).
    fn refresh(&self, st: &State, out: Outcome) -> Outcome {
        match out {
            Outcome::Granted { lease } => match st.lease_of(lease.holder) {
                Some(l) => Outcome::Granted { lease: l.clone() },
                None => Outcome::Granted { lease },
            },
            other => other,
        }
    }

    /// Like `acquire`, but keeps asking until granted, routed, refused or
    /// `max_wait` is over (then it leaves the line and returns the last
    /// answer). Blocks the thread; async callers use `spawn_blocking`.
    pub fn acquire_wait(&self, req: &Request, max_wait: Duration) -> Result<Outcome> {
        let start = Instant::now();
        loop {
            let out = self.acquire(req)?;
            let Outcome::Waiting {
                retry_after_secs, ..
            } = out
            else {
                return Ok(out);
            };
            if start.elapsed() >= max_wait {
                self.release(req.holder)?;
                return Ok(out);
            }
            let left = max_wait.saturating_sub(start.elapsed());
            let step = Duration::from_secs(retry_after_secs.into()).min(left);
            std::thread::sleep(step.max(Duration::from_millis(10)));
        }
    }

    /// Keep the card: push the expiry to now + `ttl_secs`. Call every ttl/3.
    pub fn renew(&self, holder: Holder, ttl_secs: i64) -> Result<RenewOutcome> {
        let signals = self.signal.read();
        let mut out = RenewOutcome::NotHeld;
        self.store.transact(&mut |st| {
            let ctx = self.ctx(signals);
            self.clean_up(st, &ctx);
            if let Some(l) = st.leases.iter_mut().find(|l| l.holder == holder) {
                l.expires_at = ctx.now + ttl_secs.clamp(1, self.cfg.max_ttl_secs);
                out = RenewOutcome::Renewed { lease: l.clone() };
            }
        })?;
        Ok(out)
    }

    /// Give the card back (also leaves the line).
    pub fn release(&self, holder: Holder) -> Result<ReleaseOutcome> {
        let signals = self.signal.read();
        let mut out = ReleaseOutcome::NotHeld;
        self.store.transact(&mut |st| {
            let ctx = self.ctx(signals);
            self.clean_up(st, &ctx);
            let had = st.leases.len();
            st.leases.retain(|l| l.holder != holder);
            st.waiters.retain(|w| w.holder != holder);
            if st.leases.len() < had {
                out = ReleaseOutcome::Released;
            }
            // a game that waited and left ends game mode: lift the stop requests
            self.clean_up(st, &ctx);
        })?;
        Ok(out)
    }

    /// Who holds the card, who waits, is a game running.
    pub fn status(&self) -> Result<Status> {
        let signals = self.signal.read();
        let mut out = None;
        self.store.transact(&mut |st| {
            let ctx = self.ctx(signals);
            self.clean_up(st, &ctx);
            out = Some(Status {
                now: ctx.now,
                game_mode: game_mode(st, signals),
                policy: self.cfg.policy,
                leases: st.leases.clone(),
                waiters: st.queue_order().into_iter().cloned().collect(),
            });
        })?;
        Ok(out.expect("transact ran the closure"))
    }
}

#[cfg(test)]
#[path = "keeper_tests.rs"]
mod tests;
