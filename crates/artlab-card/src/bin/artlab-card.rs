//! `artlab-card`: the card keeper from a shell (game wrappers, the Heretic
//! gate, agents) and the test bed for two-process runs.
//!
//!   artlab-card [--dir D] [--config F] [--hold-file P|none] [--policy P]
//!               [--lock-timeout-ms N] <command>
//!
//!   status
//!   acquire <holder> [--class batch|interactive] [--ttl S] [--vram GB]
//!           [--remote-cents N] [--job TEXT] [--pid N] [--hold] [--wait S]
//!   renew <holder> [--ttl S]
//!   release <holder>
//!   game-start [--pid N]      a game wrapper starts (marker game.d/<pid>)
//!   game-end [--pid N]        it ends; prints how many games still run
//!   hold-lock <secs>          debug: keep card.lock for a while (tests)
//!
//! Without --config the file ~/.config/artlab/card.toml is read when it exists
//! ($XDG_CONFIG_HOME/artlab/card.toml first), the same file and the same code
//! the Art Lab server uses; an unusable file warns on stderr and gives the
//! defaults. The flags above change single values on top of it.
//!
//! Policy P: wait | rented:<daily_cents>:<monthly_cents> | small:<gb>.
//! Output is one line of JSON. Exit code: 0 ok/granted, 10 waiting, 11 routed
//! to the rented card, 12 refused, 13 not held, 3 lock busy, 2 usage, 1 error.
//! The pid defaults to the caller's pid (the parent of this process).

use artlab_card::model::{Class, Config, Holder, Policy, Request};
use artlab_card::signal;
use artlab_card::store::{FileStore, ProcLiveness};
use artlab_card::{Error, Keeper, Outcome, ReleaseOutcome, RenewOutcome};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

fn usage(msg: &str) -> ExitCode {
    eprintln!("artlab-card: {msg}\n(see the header of crates/artlab-card/src/bin/artlab-card.rs)");
    ExitCode::from(2)
}

fn parent_pid() -> u32 {
    std::os::unix::process::parent_id()
}

fn parse_policy(s: &str) -> Option<Policy> {
    let p: Vec<&str> = s.split(':').collect();
    match p.as_slice() {
        ["wait"] => Some(Policy::Wait),
        ["rented", d, m] => Some(Policy::Rented {
            daily_cap_cents: d.parse().ok()?,
            monthly_cap_cents: m.parse().ok()?,
        }),
        ["small", gb] => Some(Policy::SmallOnly {
            max_vram_gb: gb.parse().ok()?,
        }),
        _ => None,
    }
}

/// `--name value` options and flags out of the argument list.
struct Args(Vec<String>);

impl Args {
    fn take(&mut self, name: &str) -> Option<String> {
        let i = self.0.iter().position(|a| a == name)?;
        self.0.remove(i);
        (i < self.0.len()).then(|| self.0.remove(i))
    }

    fn flag(&mut self, name: &str) -> bool {
        match self.0.iter().position(|a| a == name) {
            Some(i) => {
                self.0.remove(i);
                true
            }
            None => false,
        }
    }
}

fn say<T: serde::Serialize>(v: &T) {
    println!("{}", serde_json::to_string(v).unwrap_or_default());
}

fn run() -> Result<ExitCode, ExitCode> {
    let mut a = Args(std::env::args().skip(1).collect());
    let bad = |m: &str| Err(usage(m));

    let mut cfg = match a.take("--config") {
        Some(f) => match std::fs::read_to_string(&f)
            .map_err(|e| e.to_string())
            .and_then(|t| Config::from_toml(&t).map_err(|e| e.to_string()))
        {
            Ok(c) => c,
            Err(e) => return bad(&format!("config {f}: {e}")),
        },
        // no --config: ~/.config/artlab/card.toml when it exists, as in the
        // Art Lab server (Config::load_or_default); a bad file warns and
        // gives the defaults there too
        None => {
            let loaded = Config::load_or_default(None);
            if let Some(w) = &loaded.warning {
                eprintln!("artlab-card: {w}");
            }
            loaded.config
        }
    };
    if let Some(d) = a.take("--dir") {
        cfg.dir = PathBuf::from(d);
    }
    match a.take("--hold-file").as_deref() {
        Some("none") => cfg.hold_file = None,
        Some(p) => cfg.hold_file = Some(PathBuf::from(p)),
        None => {}
    }
    if let Some(p) = a.take("--policy") {
        match parse_policy(&p) {
            Some(p) => cfg.policy = p,
            None => return bad("--policy wait | rented:<day>:<month> | small:<gb>"),
        }
    }

    if let Some(ms) = a.take("--lock-timeout-ms").and_then(|s| s.parse().ok()) {
        cfg.lock_timeout_ms = ms;
    }

    let ttl: Option<i64> = a.take("--ttl").and_then(|s| s.parse().ok());
    let pid: u32 = a
        .take("--pid")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(parent_pid);
    let vram: Option<f32> = a.take("--vram").and_then(|s| s.parse().ok());
    let remote: Option<u32> = a.take("--remote-cents").and_then(|s| s.parse().ok());
    let class = a.take("--class");
    let job = a.take("--job");
    let wait: Option<u64> = a.take("--wait").and_then(|s| s.parse().ok());
    let hold = a.flag("--hold");

    let mut rest = a.0.into_iter();
    let Some(cmd) = rest.next() else {
        return bad("no command");
    };
    let holder = |s: Option<String>| -> Result<Holder, ExitCode> {
        s.as_deref()
            .and_then(Holder::parse)
            .ok_or_else(|| usage("holder: game art_lab live_app heretic agent"))
    };
    let io_err = |e: Error| match e {
        Error::LockTimeout => {
            eprintln!("artlab-card: {e}");
            ExitCode::from(3)
        }
        e => {
            eprintln!("artlab-card: {e}");
            ExitCode::from(1)
        }
    };

    match cmd.as_str() {
        "status" => {
            let st = Keeper::new(cfg).status().map_err(io_err)?;
            say(&st);
            Ok(ExitCode::SUCCESS)
        }
        "acquire" => {
            let h = holder(rest.next())?;
            let mut req = Request::new(h, ttl.unwrap_or(120)).pid(Some(pid));
            if let Some(c) = class {
                match Class::parse(&c) {
                    Some(c) => req = req.class(c),
                    None => return bad("--class batch|interactive|game"),
                }
            }
            if vram.is_some() || remote.is_some() {
                let gb = vram.unwrap_or(req.size.vram_gb);
                req = req.size(gb, remote);
            }
            if let Some(j) = &job {
                req = req.job(j);
            }
            if hold {
                req = req.created_hold();
            }
            let k = Keeper::new(cfg);
            let out = match wait {
                Some(s) => k.acquire_wait(&req, Duration::from_secs(s)),
                None => k.acquire(&req),
            }
            .map_err(io_err)?;
            say(&out);
            Ok(ExitCode::from(match out {
                Outcome::Granted { .. } => 0,
                Outcome::Waiting { .. } => 10,
                Outcome::Routed { .. } => 11,
                Outcome::Refused { .. } => 12,
            }))
        }
        "renew" => {
            let h = holder(rest.next())?;
            let out = Keeper::new(cfg)
                .renew(h, ttl.unwrap_or(120))
                .map_err(io_err)?;
            say(&out);
            Ok(ExitCode::from(match out {
                RenewOutcome::Renewed { .. } => 0,
                RenewOutcome::NotHeld => 13,
            }))
        }
        "release" => {
            let h = holder(rest.next())?;
            let out = Keeper::new(cfg).release(h).map_err(io_err)?;
            say(&out);
            Ok(ExitCode::from(match out {
                ReleaseOutcome::Released => 0,
                ReleaseOutcome::NotHeld => 13,
            }))
        }
        "game-start" => {
            signal::game_begin(&cfg, pid).map_err(io_err)?;
            // ask the holders to stop right away instead of at their next call
            Keeper::new(cfg).status().map_err(io_err)?;
            say(&serde_json::json!({ "game": "started", "pid": pid }));
            Ok(ExitCode::SUCCESS)
        }
        "game-end" => {
            let left = signal::game_end(&cfg, pid, &ProcLiveness).map_err(io_err)?;
            Keeper::new(cfg).status().map_err(io_err)?;
            say(&serde_json::json!({ "game": "ended", "pid": pid, "games_left": left }));
            Ok(ExitCode::SUCCESS)
        }
        "hold-lock" => {
            let secs: u64 = rest.next().and_then(|s| s.parse().ok()).unwrap_or(1);
            let store = FileStore::new(cfg.dir.clone(), Duration::from_millis(cfg.lock_timeout_ms));
            let _lock = store.lock().map_err(io_err)?;
            println!("locked");
            use std::io::Write;
            let _ = std::io::stdout().flush();
            std::thread::sleep(Duration::from_secs(secs));
            Ok(ExitCode::SUCCESS)
        }
        other => bad(&format!("unknown command {other}")),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(c) | Err(c) => c,
    }
}
