//! The decisions of the card keeper, as pure functions over the state, the
//! game signals and the clock. No file, process or time is touched here, so
//! every rule is tested with plain values (like `artlab_core::lease`).

use crate::model::{
    Class, Config, Holder, Lease, Policy, Request, Spend, State, StopReason, Waiter,
};
use serde::Serialize;

/// What the outside world says about games.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Signals {
    /// A live `game.d/<pid>` marker exists (the reliable signal).
    pub markers: bool,
    /// The old `/run/heretic-hold` file exists (ambiguous, see `game_mode`).
    pub hold_file: bool,
}

/// Everything a decision may look at besides the state itself.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub now: i64,
    pub signals: Signals,
    pub cfg: &'a Config,
    pub spend: Spend,
}

/// True when the card belongs to a game: a marker, a game lease or a game
/// waiting for the card. The hold file counts only when no lease of ours
/// explains it: a tool that pauses Heretic for its own work creates it
/// too.
pub fn game_mode(state: &State, s: Signals) -> bool {
    let hold_is_ours = state.leases.iter().any(|l| l.created_hold);
    s.markers
        || (s.hold_file && !hold_is_ours)
        || state.leases.iter().any(|l| l.class == Class::Game)
        || state.waiters.iter().any(|w| w.class == Class::Game)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "why")]
pub enum WaitReason {
    /// A game runs and the policy says wait.
    GameMode,
    /// Someone holds the card.
    HeldBy { holder: Holder, class: Class },
    /// Others with the same or higher class are in line first.
    Queued { ahead: usize },
    /// Game mode, policy `rented`, but the day or month cap would be crossed.
    RentedCapReached,
    /// Game mode, policy `rented`, but this job cannot run on the rented card.
    NotRentable,
    /// Game mode, policy `small_only`, but the job needs more video memory.
    TooBigForGameMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RefuseReason {
    /// ttl is zero, negative or above `max_ttl_secs`.
    BadTtl,
    /// Only `game` may ask as class `game`.
    ClassMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "decision")]
pub enum Decision {
    /// Take the card now. `alongside`: next to the game (small job).
    Grant {
        alongside: bool,
    },
    /// Not now; stay in line and ask again.
    Wait {
        reason: WaitReason,
    },
    /// Do not use this card: run on the rented card, it costs about this much.
    Route {
        cost_cents: u32,
    },
    Refuse {
        reason: RefuseReason,
    },
}

/// Does waiter `w` come before a request of (class, since, holder)?
fn outranks(w: &Waiter, class: Class, since: i64, holder: Holder) -> bool {
    w.class > class || (w.class == class && (w.since, w.holder.as_str()) < (since, holder.as_str()))
}

fn held_by(state: &State) -> WaitReason {
    let l = state
        .leases
        .iter()
        .max_by_key(|l| (l.class, std::cmp::Reverse(l.since)))
        .expect("held_by called with no lease");
    WaitReason::HeldBy {
        holder: l.holder,
        class: l.class,
    }
}

/// What to do with a request for the card.
pub fn decide(state: &State, req: &Request, ctx: &Ctx) -> Decision {
    if req.ttl_secs < 1 || req.ttl_secs > ctx.cfg.max_ttl_secs {
        return Decision::Refuse {
            reason: RefuseReason::BadTtl,
        };
    }
    if (req.class == Class::Game) != (req.holder == Holder::Game) {
        return Decision::Refuse {
            reason: RefuseReason::ClassMismatch,
        };
    }
    // Asking again while holding is a renewal.
    if let Some(l) = state.lease_of(req.holder) {
        return Decision::Grant {
            alongside: l.alongside,
        };
    }
    if req.class == Class::Game {
        // The game goes first; running leases were told to stop by `housekeep`.
        return if state.leases.is_empty() {
            Decision::Grant { alongside: false }
        } else {
            Decision::Wait {
                reason: held_by(state),
            }
        };
    }
    if game_mode(state, ctx.signals) {
        return decide_in_game_mode(state, req, ctx);
    }
    let since = state
        .waiter_of(req.holder)
        .map(|w| w.since)
        .unwrap_or(ctx.now);
    let ahead = state
        .waiters
        .iter()
        .filter(|w| w.holder != req.holder && outranks(w, req.class, since, req.holder))
        .count();
    if ahead > 0 {
        return Decision::Wait {
            reason: WaitReason::Queued { ahead },
        };
    }
    if !state.leases.is_empty() {
        return Decision::Wait {
            reason: held_by(state),
        };
    }
    Decision::Grant { alongside: false }
}

/// The policy: what a non-game request gets while a game runs.
fn decide_in_game_mode(state: &State, req: &Request, ctx: &Ctx) -> Decision {
    match ctx.cfg.policy {
        Policy::Wait => Decision::Wait {
            reason: WaitReason::GameMode,
        },
        Policy::Rented {
            daily_cap_cents,
            monthly_cap_cents,
        } => match req.size.remote_cost_cents {
            None => Decision::Wait {
                reason: WaitReason::NotRentable,
            },
            Some(c) => {
                let today = ctx.spend.today_cents.saturating_add(c);
                let month = ctx.spend.month_cents.saturating_add(c);
                if today <= daily_cap_cents && month <= monthly_cap_cents {
                    Decision::Route { cost_cents: c }
                } else {
                    Decision::Wait {
                        reason: WaitReason::RentedCapReached,
                    }
                }
            }
        },
        Policy::SmallOnly { max_vram_gb } => {
            if req.size.vram_gb.is_nan() || req.size.vram_gb > max_vram_gb {
                return Decision::Wait {
                    reason: WaitReason::TooBigForGameMode,
                };
            }
            // Room next to the game: no other small job, and no batch job
            // that is still being asked to stop.
            let blocker: Option<&Lease> = state
                .leases
                .iter()
                .find(|l| l.alongside || l.class != Class::Game);
            match blocker {
                None => Decision::Grant { alongside: true },
                Some(l) => Decision::Wait {
                    reason: WaitReason::HeldBy {
                        holder: l.holder,
                        class: l.class,
                    },
                },
            }
        }
    }
}

/// Why a waiter left the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DropWhy {
    /// It did not ask again in time.
    NotSeen,
    /// Its process is gone.
    OwnerGone,
}

/// One change `housekeep` wants. Applied by `apply`, logged by the keeper.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "action")]
pub enum Action {
    /// The lease ran out without renewal.
    Expire {
        holder: Holder,
    },
    /// The lease's process is gone.
    OwnerGone {
        holder: Holder,
    },
    DropWaiter {
        holder: Holder,
        why: DropWhy,
    },
    /// "Please stop": the holder sees it on its next renew.
    RequestStop {
        holder: Holder,
        reason: StopReason,
    },
    /// The reason for the stop request is gone.
    ClearStop {
        holder: Holder,
    },
    /// Asked to stop, did not, grace over: the lease is taken away.
    Revoke {
        holder: Holder,
    },
}

/// The clean-up pass that runs inside every locked step: what expired, whose
/// process died, who must be asked to stop, who must be revoked. `alive`
/// tells whether a process id still runs. Pure: returns the changes only.
pub fn housekeep(state: &State, ctx: &Ctx, alive: &dyn Fn(u32) -> bool) -> Vec<Action> {
    let mut acts = Vec::new();
    let mut view = state.clone();

    for l in &state.leases {
        if l.expires_at <= ctx.now {
            acts.push(Action::Expire { holder: l.holder });
        } else if l.pid.is_some_and(|p| !alive(p)) {
            acts.push(Action::OwnerGone { holder: l.holder });
        } else {
            continue;
        }
        view.leases.retain(|x| x.holder != l.holder);
    }
    for w in &state.waiters {
        let why = if w.seen + ctx.cfg.waiter_ttl_secs <= ctx.now {
            DropWhy::NotSeen
        } else if w.pid.is_some_and(|p| !alive(p)) {
            DropWhy::OwnerGone
        } else {
            continue;
        };
        acts.push(Action::DropWaiter {
            holder: w.holder,
            why,
        });
        view.waiters.retain(|x| x.holder != w.holder);
    }

    // From here on look at what is left.
    let game = game_mode(&view, ctx.signals);
    let interactive_waits = view.waiters.iter().any(|w| w.class == Class::Interactive);
    for l in &view.leases {
        if l.alongside || l.class == Class::Game {
            continue;
        }
        let want = if game {
            Some(StopReason::GameMode)
        } else if ctx.cfg.interactive_preempts_batch && l.class == Class::Batch && interactive_waits
        {
            Some(StopReason::HigherPriority)
        } else {
            None
        };
        match (l.stop_requested_at, want) {
            (None, Some(reason)) => acts.push(Action::RequestStop {
                holder: l.holder,
                reason,
            }),
            (Some(_), None) => acts.push(Action::ClearStop { holder: l.holder }),
            (Some(t), Some(_)) if t + ctx.cfg.stop_grace_secs <= ctx.now => {
                acts.push(Action::Revoke { holder: l.holder })
            }
            _ => {}
        }
    }
    acts
}

/// Make the changes `housekeep` asked for.
pub fn apply(state: &mut State, acts: &[Action], now: i64) {
    for a in acts {
        match *a {
            Action::Expire { holder }
            | Action::OwnerGone { holder }
            | Action::Revoke { holder } => state.leases.retain(|l| l.holder != holder),
            Action::DropWaiter { holder, .. } => state.waiters.retain(|w| w.holder != holder),
            Action::RequestStop { holder, reason } => {
                if let Some(l) = state.leases.iter_mut().find(|l| l.holder == holder) {
                    l.stop_requested_at = Some(now);
                    l.stop_reason = Some(reason);
                }
            }
            Action::ClearStop { holder } => {
                if let Some(l) = state.leases.iter_mut().find(|l| l.holder == holder) {
                    l.stop_requested_at = None;
                    l.stop_reason = None;
                }
            }
        }
    }
}

/// Build the lease row for a granted request.
pub fn new_lease(req: &Request, alongside: bool, now: i64) -> Lease {
    Lease {
        holder: req.holder,
        class: req.class,
        pid: req.pid,
        job: req.job.clone(),
        size: req.size,
        since: now,
        expires_at: now + req.ttl_secs,
        stop_requested_at: None,
        stop_reason: None,
        alongside,
        created_hold: req.created_hold,
    }
}

/// Build the queue row for a request that has to wait. Keeps the place in
/// line of a holder that is already queued.
pub fn new_waiter(old: Option<&Waiter>, req: &Request, now: i64) -> Waiter {
    Waiter {
        holder: req.holder,
        class: req.class,
        pid: req.pid,
        job: req.job.clone(),
        size: req.size,
        since: old.map(|w| w.since).unwrap_or(now),
        seen: now,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000;

    fn cfg(policy: Policy) -> Config {
        Config {
            policy,
            ..Config::in_dir("/nonexistent")
        }
    }

    fn ctx<'a>(cfg: &'a Config, signals: Signals) -> Ctx<'a> {
        Ctx {
            now: NOW,
            signals,
            cfg,
            spend: Spend::default(),
        }
    }

    const GAME: Signals = Signals {
        markers: true,
        hold_file: false,
    };
    const NONE: Signals = Signals {
        markers: false,
        hold_file: false,
    };
    const HOLD: Signals = Signals {
        markers: false,
        hold_file: true,
    };

    fn req(h: Holder) -> Request {
        Request::new(h, 60).pid(None)
    }

    fn state_with(req: &Request) -> State {
        State {
            leases: vec![new_lease(req, false, NOW - 5)],
            ..State::default()
        }
    }

    fn waiter(h: Holder, since: i64) -> Waiter {
        new_waiter(None, &req(h), since)
    }

    #[test]
    fn free_card_is_granted() {
        let c = cfg(Policy::Wait);
        let d = decide(&State::default(), &req(Holder::ArtLab), &ctx(&c, NONE));
        assert_eq!(d, Decision::Grant { alongside: false });
    }

    #[test]
    fn one_holder_at_a_time() {
        let c = cfg(Policy::Wait);
        let s = state_with(&req(Holder::ArtLab));
        let d = decide(&s, &req(Holder::Agent), &ctx(&c, NONE));
        assert_eq!(
            d,
            Decision::Wait {
                reason: WaitReason::HeldBy {
                    holder: Holder::ArtLab,
                    class: Class::Batch
                }
            }
        );
        // the holder asking again is a renewal
        let d = decide(&s, &req(Holder::ArtLab), &ctx(&c, NONE));
        assert_eq!(d, Decision::Grant { alongside: false });
    }

    #[test]
    fn bad_requests_are_refused() {
        let c = cfg(Policy::Wait);
        let s = State::default();
        let zero = Request::new(Holder::ArtLab, 0);
        let huge = Request::new(Holder::ArtLab, c.max_ttl_secs + 1);
        for r in [zero, huge] {
            assert_eq!(
                decide(&s, &r, &ctx(&c, NONE)),
                Decision::Refuse {
                    reason: RefuseReason::BadTtl
                }
            );
        }
        let fake_game = Request::new(Holder::ArtLab, 60).class(Class::Game);
        let batch_game = Request::new(Holder::Game, 60).class(Class::Batch);
        for r in [fake_game, batch_game] {
            assert_eq!(
                decide(&s, &r, &ctx(&c, NONE)),
                Decision::Refuse {
                    reason: RefuseReason::ClassMismatch
                }
            );
        }
    }

    #[test]
    fn queue_serves_higher_class_first_then_first_come() {
        let c = cfg(Policy::Wait);
        let s = State {
            waiters: vec![
                waiter(Holder::Agent, 10),
                waiter(Holder::ArtLab, 5),
                waiter(Holder::Heretic, 20),
            ],
            ..State::default()
        };
        let order: Vec<_> = s.queue_order().iter().map(|w| w.holder).collect();
        assert_eq!(order, vec![Holder::Heretic, Holder::ArtLab, Holder::Agent]);

        // card is free: only the head may take it
        let d = |h| decide(&s, &req(h), &ctx(&c, NONE));
        assert_eq!(d(Holder::Heretic), Decision::Grant { alongside: false });
        assert_eq!(
            d(Holder::ArtLab),
            Decision::Wait {
                reason: WaitReason::Queued { ahead: 1 }
            }
        );
        assert_eq!(
            d(Holder::Agent),
            Decision::Wait {
                reason: WaitReason::Queued { ahead: 2 }
            }
        );
        // a newcomer batch holder joins behind everyone
        assert_eq!(
            d(Holder::LiveApp),
            Decision::Wait {
                reason: WaitReason::Queued { ahead: 3 }
            }
        );
        // a newcomer interactive request (live voice) goes ahead of batch waiters
        let voice = req(Holder::LiveApp).class(Class::Interactive);
        assert_eq!(
            decide(&s, &voice, &ctx(&c, NONE)),
            Decision::Wait {
                reason: WaitReason::Queued { ahead: 1 }
            }
        );
    }

    #[test]
    fn running_batch_is_not_asked_to_stop_for_interactive_by_default() {
        let c = cfg(Policy::Wait);
        let mut s = state_with(&req(Holder::ArtLab));
        s.waiters.push(waiter(Holder::Heretic, NOW));
        assert!(housekeep(&s, &ctx(&c, NONE), &|_| true).is_empty());

        let c = Config {
            interactive_preempts_batch: true,
            ..cfg(Policy::Wait)
        };
        let acts = housekeep(&s, &ctx(&c, NONE), &|_| true);
        assert_eq!(
            acts,
            vec![Action::RequestStop {
                holder: Holder::ArtLab,
                reason: StopReason::HigherPriority
            }]
        );
        // the interactive waiter leaves: the request is withdrawn
        let mut s2 = s.clone();
        apply(&mut s2, &acts, NOW);
        s2.waiters.clear();
        assert_eq!(
            housekeep(&s2, &ctx(&c, NONE), &|_| true),
            vec![Action::ClearStop {
                holder: Holder::ArtLab
            }]
        );
    }

    #[test]
    fn game_mode_asks_batch_and_interactive_to_stop_then_revokes() {
        let c = cfg(Policy::Wait);
        for h in [Holder::ArtLab, Holder::Heretic] {
            let mut s = state_with(&req(h));
            let acts = housekeep(&s, &ctx(&c, GAME), &|_| true);
            assert_eq!(
                acts,
                vec![Action::RequestStop {
                    holder: h,
                    reason: StopReason::GameMode
                }]
            );
            apply(&mut s, &acts, NOW);
            assert_eq!(s.leases[0].stop_requested_at, Some(NOW));
            // inside the grace: nothing more
            let mid = Ctx {
                now: NOW + c.stop_grace_secs - 1,
                ..ctx(&c, GAME)
            };
            assert!(housekeep(&s, &mid, &|_| true).is_empty());
            // grace over: revoked
            let late = Ctx {
                now: NOW + c.stop_grace_secs,
                ..ctx(&c, GAME)
            };
            let acts = housekeep(&s, &late, &|_| true);
            assert_eq!(acts, vec![Action::Revoke { holder: h }]);
            apply(&mut s, &acts, late.now);
            assert!(s.leases.is_empty());
        }
    }

    #[test]
    fn game_ending_withdraws_the_stop_request() {
        let c = cfg(Policy::Wait);
        let mut s = state_with(&req(Holder::ArtLab));
        let acts = housekeep(&s, &ctx(&c, GAME), &|_| true);
        apply(&mut s, &acts, NOW);
        let acts = housekeep(&s, &ctx(&c, NONE), &|_| true);
        assert_eq!(
            acts,
            vec![Action::ClearStop {
                holder: Holder::ArtLab
            }]
        );
    }

    #[test]
    fn game_request_waits_for_the_holder_and_goes_first() {
        let c = cfg(Policy::Wait);
        let mut s = state_with(&req(Holder::Heretic));
        let r = req(Holder::Game);
        let d = decide(&s, &r, &ctx(&c, NONE));
        assert!(matches!(d, Decision::Wait { .. }));
        // it queues; the holder is then asked to stop (a game waiter is game mode)
        s.waiters.push(new_waiter(None, &r, NOW));
        assert!(game_mode(&s, NONE));
        let acts = housekeep(&s, &ctx(&c, NONE), &|_| true);
        assert_eq!(
            acts,
            vec![Action::RequestStop {
                holder: Holder::Heretic,
                reason: StopReason::GameMode
            }]
        );
        // once the card is free the game is granted
        s.leases.clear();
        assert_eq!(
            decide(&s, &r, &ctx(&c, NONE)),
            Decision::Grant { alongside: false }
        );
    }

    #[test]
    fn hold_file_alone_is_game_mode() {
        let c = cfg(Policy::Wait);
        let d = decide(&State::default(), &req(Holder::ArtLab), &ctx(&c, HOLD));
        assert_eq!(
            d,
            Decision::Wait {
                reason: WaitReason::GameMode
            }
        );
    }

    #[test]
    fn hold_file_made_by_our_own_lease_is_not_game_mode() {
        let c = cfg(Policy::Wait);
        let s = state_with(&req(Holder::ArtLab).created_hold());
        assert!(!game_mode(&s, HOLD));
        assert!(housekeep(&s, &ctx(&c, HOLD), &|_| true).is_empty());
        // a marker is a real game even then
        assert!(game_mode(
            &s,
            Signals {
                markers: true,
                hold_file: true
            }
        ));
        // when the lease is gone the file counts again
        assert!(game_mode(&State::default(), HOLD));
    }

    #[test]
    fn policy_wait_holds_everything_back_in_game_mode() {
        let c = cfg(Policy::Wait);
        for r in [
            req(Holder::ArtLab).size(1.0, Some(5)),
            req(Holder::Heretic),
            req(Holder::Agent).size(0.0, None),
        ] {
            assert_eq!(
                decide(&State::default(), &r, &ctx(&c, GAME)),
                Decision::Wait {
                    reason: WaitReason::GameMode
                }
            );
        }
    }

    #[test]
    fn policy_rented_routes_within_caps() {
        let c = cfg(Policy::Rented {
            daily_cap_cents: 500,
            monthly_cap_cents: 5000,
        });
        let big = req(Holder::ArtLab).size(20.0, Some(300));
        let d = |spend: Spend, r: &Request| {
            decide(
                &State::default(),
                r,
                &Ctx {
                    spend,
                    ..ctx(&c, GAME)
                },
            )
        };
        assert_eq!(
            d(Spend::default(), &big),
            Decision::Route { cost_cents: 300 }
        );
        // exactly at the cap is still fine
        let s = Spend {
            today_cents: 200,
            month_cents: 4700,
        };
        assert_eq!(d(s, &big), Decision::Route { cost_cents: 300 });
        // day cap
        let s = Spend {
            today_cents: 201,
            month_cents: 0,
        };
        assert_eq!(
            d(s, &big),
            Decision::Wait {
                reason: WaitReason::RentedCapReached
            }
        );
        // month cap
        let s = Spend {
            today_cents: 0,
            month_cents: 4701,
        };
        assert_eq!(
            d(s, &big),
            Decision::Wait {
                reason: WaitReason::RentedCapReached
            }
        );
        // a job that cannot go remote waits
        let local_only = req(Holder::ArtLab).size(2.0, None);
        assert_eq!(
            d(Spend::default(), &local_only),
            Decision::Wait {
                reason: WaitReason::NotRentable
            }
        );
        // outside game mode the rented card is not used
        let free = decide(&State::default(), &big, &ctx(&c, NONE));
        assert_eq!(free, Decision::Grant { alongside: false });
    }

    #[test]
    fn policy_small_only_runs_small_jobs_next_to_the_game() {
        let c = cfg(Policy::SmallOnly { max_vram_gb: 6.0 });
        let small = req(Holder::ArtLab).size(6.0, None);
        let large = req(Holder::Agent).size(6.1, None);
        let s = State::default();
        assert_eq!(
            decide(&s, &small, &ctx(&c, GAME)),
            Decision::Grant { alongside: true }
        );
        assert_eq!(
            decide(&s, &large, &ctx(&c, GAME)),
            Decision::Wait {
                reason: WaitReason::TooBigForGameMode
            }
        );
        // unknown size means the whole card: waits
        assert_eq!(
            decide(&s, &req(Holder::Agent), &ctx(&c, GAME)),
            Decision::Wait {
                reason: WaitReason::TooBigForGameMode
            }
        );
        // only one small job at a time
        let s = State {
            leases: vec![new_lease(&small, true, NOW)],
            ..State::default()
        };
        let other = req(Holder::LiveApp).size(1.0, None);
        assert!(matches!(
            decide(&s, &other, &ctx(&c, GAME)),
            Decision::Wait {
                reason: WaitReason::HeldBy { .. }
            }
        ));
        // small jobs are not asked to stop when a game runs
        assert!(housekeep(&s, &ctx(&c, GAME), &|_| true).is_empty());
        // a batch job still winding down blocks the small job
        let s = state_with(&req(Holder::Agent));
        assert!(matches!(
            decide(&s, &small, &ctx(&c, GAME)),
            Decision::Wait { .. }
        ));
        // an explicit game lease does not block it
        let g = req(Holder::Game);
        let s = state_with(&g);
        assert_eq!(
            decide(&s, &small, &ctx(&c, NONE)),
            Decision::Grant { alongside: true }
        );
    }

    #[test]
    fn expiry_owner_gone_and_stale_waiters() {
        let c = cfg(Policy::Wait);
        let mut r = req(Holder::ArtLab);
        r.ttl_secs = 10;
        let mut s = State {
            leases: vec![new_lease(&r, false, NOW - 10)],
            ..State::default()
        };
        // ttl 10 from NOW-10 = expires exactly now
        assert_eq!(
            housekeep(&s, &ctx(&c, NONE), &|_| true),
            vec![Action::Expire {
                holder: Holder::ArtLab
            }]
        );
        s.leases[0].expires_at = NOW + 1;
        assert!(housekeep(&s, &ctx(&c, NONE), &|_| true).is_empty());

        // process gone
        s.leases[0].pid = Some(4242);
        assert_eq!(
            housekeep(&s, &ctx(&c, NONE), &|p| p != 4242),
            vec![Action::OwnerGone {
                holder: Holder::ArtLab
            }]
        );

        // waiters
        let mut w = waiter(Holder::Agent, NOW - 100);
        w.seen = NOW - c.waiter_ttl_secs;
        let s = State {
            waiters: vec![w.clone()],
            ..State::default()
        };
        assert_eq!(
            housekeep(&s, &ctx(&c, NONE), &|_| true),
            vec![Action::DropWaiter {
                holder: Holder::Agent,
                why: DropWhy::NotSeen
            }]
        );
        w.seen = NOW - c.waiter_ttl_secs + 1;
        w.pid = Some(7);
        let s = State {
            waiters: vec![w],
            ..State::default()
        };
        assert!(housekeep(&s, &ctx(&c, NONE), &|_| true).is_empty());
        assert_eq!(
            housekeep(&s, &ctx(&c, NONE), &|_| false),
            vec![Action::DropWaiter {
                holder: Holder::Agent,
                why: DropWhy::OwnerGone
            }]
        );
    }

    #[test]
    fn an_expired_game_waiter_ends_game_mode() {
        let c = cfg(Policy::Wait);
        let mut s = state_with(&req(Holder::ArtLab));
        let mut w = waiter(Holder::Game, NOW - 100);
        w.seen = NOW - 100;
        s.waiters.push(w);
        // the game waiter is stale: it is dropped and the batch job is left alone
        let acts = housekeep(&s, &ctx(&c, NONE), &|_| true);
        assert_eq!(
            acts,
            vec![Action::DropWaiter {
                holder: Holder::Game,
                why: DropWhy::NotSeen
            }]
        );
    }
}
