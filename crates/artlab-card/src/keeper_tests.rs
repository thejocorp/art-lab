use super::*;
use crate::model::{Class, Spend, StopReason};
use crate::signal::ManualSignal;
use crate::store::{ManualClock, MemStore};
use std::collections::HashSet;
use std::sync::Mutex;

const T0: i64 = 100_000;

#[derive(Default)]
struct Dead(Mutex<HashSet<u32>>);
impl Liveness for Dead {
    fn alive(&self, pid: u32) -> bool {
        !self.0.lock().unwrap().contains(&pid)
    }
}

struct SharedSpend(Arc<Mutex<Spend>>);
impl SpendLedger for SharedSpend {
    fn spent(&self, _: i64) -> Spend {
        *self.0.lock().unwrap()
    }
}

struct Rig {
    k: Keeper,
    store: Arc<MemStore>,
    signal: Arc<ManualSignal>,
    clock: Arc<ManualClock>,
    dead: Arc<Dead>,
}

impl Rig {
    fn new(policy: Policy) -> Rig {
        let store = Arc::new(MemStore::default());
        let signal = Arc::new(ManualSignal::default());
        let clock = Arc::new(ManualClock::new(T0));
        let dead = Arc::new(Dead::default());
        let cfg = Config {
            policy,
            ..Config::in_dir("/nonexistent")
        };
        let k = Keeper::with_parts(
            cfg,
            Box::new(store.clone()),
            Box::new(signal.clone()),
            Box::new(clock.clone()),
            dead.clone(),
        );
        Rig {
            k,
            store,
            signal,
            clock,
            dead,
        }
    }

    fn game(&self, on: bool) {
        self.signal.set(Signals {
            markers: on,
            hold_file: false,
        });
    }
}

fn req(h: Holder) -> Request {
    Request::new(h, 60).pid(Some(1))
}

fn granted(o: &Outcome) -> bool {
    matches!(o, Outcome::Granted { .. })
}

fn reason(o: &Outcome) -> WaitReason {
    match o {
        Outcome::Waiting { reason, .. } => *reason,
        other => panic!("not waiting: {other:?}"),
    }
}

fn renewed(o: RenewOutcome) -> Lease {
    match o {
        RenewOutcome::Renewed { lease } => lease,
        RenewOutcome::NotHeld => panic!("lease is gone"),
    }
}

#[test]
fn grant_renew_release() {
    let r = Rig::new(Policy::Wait);
    let o = r.k.acquire(&req(Holder::ArtLab).job("video 3")).unwrap();
    let Outcome::Granted { lease } = o else {
        panic!("{o:?}")
    };
    assert_eq!(lease.expires_at, T0 + 60);
    assert_eq!(lease.job.as_deref(), Some("video 3"));

    r.clock.advance(40);
    let lease = renewed(r.k.renew(Holder::ArtLab, 60).unwrap());
    assert_eq!(lease.expires_at, T0 + 100);

    assert_eq!(
        r.k.release(Holder::ArtLab).unwrap(),
        ReleaseOutcome::Released
    );
    assert_eq!(
        r.k.release(Holder::ArtLab).unwrap(),
        ReleaseOutcome::NotHeld
    );
    assert!(r.k.status().unwrap().leases.is_empty());
}

#[test]
fn a_lease_that_is_not_renewed_expires() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();
    r.clock.advance(59);
    assert_eq!(r.k.status().unwrap().leases.len(), 1);
    r.clock.advance(1);
    assert!(r.k.status().unwrap().leases.is_empty());
    assert_eq!(
        r.k.renew(Holder::ArtLab, 60).unwrap(),
        RenewOutcome::NotHeld
    );
    // and the card is free for the next one
    assert!(granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
}

#[test]
fn a_crashed_holder_is_dropped_at_once_without_waiting_for_the_ttl() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab).pid(Some(77))).unwrap();
    assert!(!granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
    r.dead.0.lock().unwrap().insert(77);
    assert!(granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
}

#[test]
fn a_second_holder_waits_and_keeps_its_place() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();
    let o = r.k.acquire(&req(Holder::Agent)).unwrap();
    assert_eq!(
        reason(&o),
        WaitReason::HeldBy {
            holder: Holder::ArtLab,
            class: Class::Batch
        }
    );
    let since = r.k.status().unwrap().waiters[0].since;
    r.clock.advance(5);
    r.k.acquire(&req(Holder::Agent)).unwrap();
    let w = &r.k.status().unwrap().waiters[0];
    assert_eq!(w.since, since);
    assert_eq!(w.seen, since + 5);
}

#[test]
fn interactive_goes_before_batch_when_the_card_frees_up() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();
    r.k.acquire(&req(Holder::Agent)).unwrap(); // batch, first in line
    r.clock.advance(1);
    r.k.acquire(&req(Holder::Heretic)).unwrap(); // interactive, later
    let st = r.k.status().unwrap();
    let order: Vec<_> = st.waiters.iter().map(|w| w.holder).collect();
    assert_eq!(order, vec![Holder::Heretic, Holder::Agent]);

    r.k.release(Holder::ArtLab).unwrap();
    // the agent asks first but is not next
    let o = r.k.acquire(&req(Holder::Agent)).unwrap();
    assert_eq!(reason(&o), WaitReason::Queued { ahead: 1 });
    assert!(granted(&r.k.acquire(&req(Holder::Heretic)).unwrap()));
    r.k.release(Holder::Heretic).unwrap();
    assert!(granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
}

#[test]
fn a_waiter_that_goes_away_leaves_the_line() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();
    r.k.acquire(&req(Holder::Heretic)).unwrap();
    r.clock.advance(r.k.config().waiter_ttl_secs);
    r.k.renew(Holder::ArtLab, 60).unwrap();
    r.k.release(Holder::ArtLab).unwrap();
    // the interactive waiter is gone, so the agent is not blocked by it
    assert!(granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
}

#[test]
fn a_game_asks_the_running_job_to_stop_then_takes_the_card() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();

    r.game(true);
    // the holder learns it on its next renew
    let lease = renewed(r.k.renew(Holder::ArtLab, 60).unwrap());
    assert_eq!(lease.stop_reason, Some(StopReason::GameMode));
    assert_eq!(lease.stop_requested_at, Some(T0));

    // new jobs wait, whoever they are
    for h in [Holder::Agent, Holder::Heretic, Holder::LiveApp] {
        let o = r.k.acquire(&req(h)).unwrap();
        assert!(matches!(o, Outcome::Waiting { .. }), "{h:?}: {o:?}");
    }

    // it does not stop: after the grace period it is revoked
    r.clock.advance(r.k.config().stop_grace_secs);
    assert_eq!(
        r.k.renew(Holder::ArtLab, 60).unwrap(),
        RenewOutcome::NotHeld
    );
    // the card is the game's: still nothing for the waiters (they ask again, so they stay in line)
    for h in [Holder::Agent, Holder::Heretic] {
        let o = r.k.acquire(&req(h)).unwrap();
        assert_eq!(reason(&o), WaitReason::GameMode);
    }

    // game over: the best waiter (interactive) goes first
    r.game(false);
    let o = r.k.acquire(&req(Holder::Agent)).unwrap();
    assert_eq!(reason(&o), WaitReason::Queued { ahead: 1 });
    assert!(granted(&r.k.acquire(&req(Holder::Heretic)).unwrap()));
}

#[test]
fn a_stop_request_is_withdrawn_when_the_game_ends_first() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::Agent)).unwrap();
    r.game(true);
    r.k.status().unwrap();
    r.clock.advance(10);
    r.game(false); // the game ended quickly
    let lease = renewed(r.k.renew(Holder::Agent, 60).unwrap());
    assert_eq!(lease.stop_requested_at, None);
}

#[test]
fn a_game_request_waits_for_the_holder_and_beats_the_queue() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::Heretic)).unwrap();
    r.k.acquire(&req(Holder::Agent)).unwrap();

    let g = Request::new(Holder::Game, 600).pid(Some(1));
    let o = r.k.acquire(&g).unwrap();
    assert_eq!(
        reason(&o),
        WaitReason::HeldBy {
            holder: Holder::Heretic,
            class: Class::Interactive
        }
    );
    // Heretic (interactive) was asked to stop, too: game > interactive
    let lease = renewed(r.k.renew(Holder::Heretic, 60).unwrap());
    assert_eq!(lease.stop_reason, Some(StopReason::GameMode));
    r.k.release(Holder::Heretic).unwrap();

    assert!(granted(&r.k.acquire(&g).unwrap()));
    // while the game holds the card, nobody else gets it
    let o = r.k.acquire(&req(Holder::Agent)).unwrap();
    assert_eq!(reason(&o), WaitReason::GameMode);
    r.k.release(Holder::Game).unwrap();
    assert!(granted(&r.k.acquire(&req(Holder::Agent)).unwrap()));
}

#[test]
fn a_game_that_gives_up_waiting_lifts_the_stop_request() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::Agent)).unwrap();
    let g = Request::new(Holder::Game, 600).pid(Some(1));
    r.k.acquire(&g).unwrap();
    let lease = renewed(r.k.renew(Holder::Agent, 60).unwrap());
    assert!(lease.stop_requested_at.is_some());
    r.k.release(Holder::Game).unwrap();
    let lease = renewed(r.k.renew(Holder::Agent, 60).unwrap());
    assert_eq!(lease.stop_requested_at, None);
}

#[test]
fn only_the_game_may_ask_as_a_game() {
    let r = Rig::new(Policy::Wait);
    let o = r.k.acquire(&req(Holder::Agent).class(Class::Game)).unwrap();
    assert_eq!(
        o,
        Outcome::Refused {
            reason: RefuseReason::ClassMismatch
        }
    );
}

#[test]
fn policy_wait_is_the_default_and_holds_jobs_back_during_a_game() {
    assert_eq!(Policy::default(), Policy::Wait);
    assert_eq!(Config::default().policy, Policy::Wait);
    let r = Rig::new(Policy::default());
    r.game(true);
    let big = req(Holder::ArtLab).size(20.0, Some(100));
    assert_eq!(reason(&r.k.acquire(&big).unwrap()), WaitReason::GameMode);
}

#[test]
fn policy_rented_routes_big_jobs_until_the_cap() {
    let r = Rig::new(Policy::Wait);
    let spend = Arc::new(Mutex::new(Spend::default()));
    let cfg = Config {
        policy: Policy::Rented {
            daily_cap_cents: 500,
            monthly_cap_cents: 2000,
        },
        ..Config::in_dir("/nonexistent")
    };
    let k = Keeper::with_parts(
        cfg,
        Box::new(r.store.clone()),
        Box::new(r.signal.clone()),
        Box::new(r.clock.clone()),
        r.dead.clone(),
    )
    .with_spend(Box::new(SharedSpend(spend.clone())));

    let job = req(Holder::ArtLab).size(20.0, Some(300));
    // no game: the local card is used
    assert!(granted(&k.acquire(&job).unwrap()));
    k.release(Holder::ArtLab).unwrap();

    r.game(true);
    assert_eq!(
        k.acquire(&job).unwrap(),
        Outcome::Routed { cost_cents: 300 }
    );
    // routed jobs do not take a place in line
    assert!(k.status().unwrap().waiters.is_empty());

    *spend.lock().unwrap() = Spend {
        today_cents: 300,
        month_cents: 300,
    };
    assert_eq!(
        reason(&k.acquire(&job).unwrap()),
        WaitReason::RentedCapReached
    );
    // a local-only job waits, a second later so the line order does not fall back to the holder name
    r.clock.advance(1);
    let local = req(Holder::Agent).size(2.0, None);
    assert_eq!(reason(&k.acquire(&local).unwrap()), WaitReason::NotRentable);
    // the waiting job is first in line when the game ends
    r.game(false);
    assert!(granted(&k.acquire(&job).unwrap()));
}

#[test]
fn policy_small_only_runs_one_small_job_next_to_the_game() {
    let r = Rig::new(Policy::SmallOnly { max_vram_gb: 4.0 });
    r.game(true);
    let small = req(Holder::LiveApp).size(3.0, None);
    let Outcome::Granted { lease } = r.k.acquire(&small).unwrap() else {
        panic!()
    };
    assert!(lease.alongside);
    // the game does not ask it to stop
    let lease = renewed(r.k.renew(Holder::LiveApp, 60).unwrap());
    assert_eq!(lease.stop_requested_at, None);
    // a big job and a second small job wait
    let big = req(Holder::ArtLab).size(14.0, None);
    assert_eq!(
        reason(&r.k.acquire(&big).unwrap()),
        WaitReason::TooBigForGameMode
    );
    let second = req(Holder::Agent).size(1.0, None);
    assert!(matches!(
        reason(&r.k.acquire(&second).unwrap()),
        WaitReason::HeldBy { .. }
    ));
    r.k.release(Holder::LiveApp).unwrap();
    assert!(granted(&r.k.acquire(&second).unwrap()));
}

#[test]
fn a_small_job_still_running_when_the_game_ends_keeps_the_card() {
    let r = Rig::new(Policy::SmallOnly { max_vram_gb: 4.0 });
    r.game(true);
    r.k.acquire(&req(Holder::LiveApp).size(3.0, None)).unwrap();
    r.game(false);
    let o = r.k.acquire(&req(Holder::ArtLab)).unwrap();
    assert!(matches!(reason(&o), WaitReason::HeldBy { .. }));
}

#[test]
fn the_hold_file_made_by_our_own_pause_is_not_a_game() {
    let r = Rig::new(Policy::Wait);
    // Art Lab pauses Heretic (stop-ai creates the hold file) and says so
    r.k.acquire(&req(Holder::ArtLab).created_hold()).unwrap();
    r.signal.set(Signals {
        markers: false,
        hold_file: true,
    });
    let lease = renewed(r.k.renew(Holder::ArtLab, 60).unwrap());
    assert_eq!(lease.stop_requested_at, None);
    assert!(!r.k.status().unwrap().game_mode);

    // job ends; the file is still there (nobody ran run-heretic): now it looks like a game
    r.k.release(Holder::ArtLab).unwrap();
    assert!(r.k.status().unwrap().game_mode);
    assert_eq!(
        reason(&r.k.acquire(&req(Holder::Agent)).unwrap()),
        WaitReason::GameMode
    );
}

#[test]
fn acquire_wait_gives_up_and_leaves_the_line() {
    let r = Rig::new(Policy::Wait);
    r.k.acquire(&req(Holder::ArtLab)).unwrap();
    let o =
        r.k.acquire_wait(&req(Holder::Agent), Duration::from_millis(50))
            .unwrap();
    assert!(matches!(o, Outcome::Waiting { .. }));
    assert!(r.k.status().unwrap().waiters.is_empty());
}

#[test]
fn state_json_is_the_documented_protocol() {
    // what a Python client reads and writes; keep in step with docs/CARD-KEEPER.md
    let text = r#"{
      "version": 1,
      "leases": [{"holder": "art_lab", "class": "batch", "pid": 4242, "job": "video 3",
                  "size": {"vram_gb": 14.0, "remote_cost_cents": null},
                  "since": 1000, "expires_at": 1120, "stop_requested_at": null,
                  "stop_reason": null, "alongside": false, "created_hold": false}],
      "waiters": [{"holder": "heretic", "class": "interactive", "pid": null, "job": null,
                   "size": {"vram_gb": 20.0, "remote_cost_cents": null},
                   "since": 1010, "seen": 1015}]
    }"#;
    let st: State = serde_json::from_str(text).unwrap();
    assert_eq!(st.leases[0].holder, Holder::ArtLab);
    assert_eq!(st.waiters[0].class, Class::Interactive);
    let back: State = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
    assert_eq!(back, st);
    // a client may leave out the optional fields
    let min =
        r#"{"version":1,"leases":[{"holder":"agent","class":"batch","since":1,"expires_at":2}]}"#;
    let st: State = serde_json::from_str(min).unwrap();
    assert!(st.waiters.is_empty() && st.leases[0].pid.is_none());
}

#[test]
fn config_toml_one_setting_three_values() {
    let c = Config::from_toml("").unwrap();
    assert_eq!(c.policy, Policy::Wait);
    assert_eq!(
        c.hold_file.as_deref(),
        Some(std::path::Path::new("/run/heretic-hold"))
    );
    let c = Config::from_toml("policy = \"wait\"").unwrap();
    assert_eq!(c.policy, Policy::Wait);
    let c = Config::from_toml("[policy.rented]\ndaily_cap_cents = 500\nmonthly_cap_cents = 5000\n")
        .unwrap();
    assert_eq!(
        c.policy,
        Policy::Rented {
            daily_cap_cents: 500,
            monthly_cap_cents: 5000
        }
    );
    let c = Config::from_toml(
        "dir = \"/tmp/x\"\nno_hold_file = true\n[policy.small_only]\nmax_vram_gb = 4.0\n",
    )
    .unwrap();
    assert_eq!(c.policy, Policy::SmallOnly { max_vram_gb: 4.0 });
    assert_eq!(c.hold_file, None);
    assert_eq!(c.dir, std::path::PathBuf::from("/tmp/x"));
    assert!(Config::from_toml("policy = \"sometimes\"").is_err());
}

#[test]
fn default_config_path_follows_xdg_then_home() {
    use crate::model::default_path_from;
    use std::ffi::OsString;
    let os = |s: &str| Some(OsString::from(s));
    assert_eq!(
        default_path_from(os("/x/cfg"), os("/home/user")),
        Some("/x/cfg/artlab/card.toml".into())
    );
    assert_eq!(
        default_path_from(None, os("/home/user")),
        Some("/home/user/.config/artlab/card.toml".into())
    );
    assert_eq!(
        default_path_from(os(""), os("/home/user")),
        Some("/home/user/.config/artlab/card.toml".into())
    );
    assert_eq!(default_path_from(None, None), None);
}

#[test]
fn load_or_default_reads_the_file_or_falls_back_with_a_warning() {
    let d = tempfile::tempdir().unwrap();
    let good = d.path().join("card.toml");
    std::fs::write(&good, "[policy.small_only]\nmax_vram_gb = 4.0\n").unwrap();
    let bad = d.path().join("bad.toml");
    std::fs::write(&bad, "policy = \"sometimes\"").unwrap();
    let missing = d.path().join("none.toml");

    // the default path is used when it exists
    let l = Config::load_or_default_at(None, Some(good.clone()));
    assert_eq!(l.config.policy, Policy::SmallOnly { max_vram_gb: 4.0 });
    assert_eq!(l.source.as_deref(), Some(good.as_path()));
    assert_eq!(l.warning, None);
    // no file there: the defaults, no warning
    let l = Config::load_or_default_at(None, Some(missing.clone()));
    assert_eq!(l.config, Config::default());
    assert_eq!((l.source, l.warning), (None, None));
    assert_eq!(
        Config::load_or_default_at(None, None).config,
        Config::default()
    );
    // a named file wins over the default path
    let l = Config::load_or_default_at(Some(&good), Some(bad.clone()));
    assert_eq!(l.config.policy, Policy::SmallOnly { max_vram_gb: 4.0 });
    // an unusable file: defaults and a warning that names the file
    for (named, default) in [(Some(bad.as_path()), None), (None, Some(bad.clone()))] {
        let l = Config::load_or_default_at(named, default);
        assert_eq!(l.config, Config::default());
        assert_eq!(l.source, None);
        let w = l.warning.expect("a warning");
        assert!(w.contains("bad.toml") && w.contains("policy wait"), "{w}");
    }
    // a named file that is not there is a mistake worth a warning too
    let l = Config::load_or_default_at(Some(&missing), None);
    assert_eq!(l.config, Config::default());
    assert!(l.warning.unwrap().contains("none.toml"));
}
