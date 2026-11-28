//! The data the card keeper stores and passes around. Everything here is
//! plain data (serde), and the JSON form of `State` is the file protocol that
//! other languages follow (see docs/CARD-KEEPER.md).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Who can hold the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Holder {
    Game,
    ArtLab,
    LiveApp,
    Heretic,
    Agent,
}

impl Holder {
    pub const ALL: [Holder; 5] = [
        Holder::Game,
        Holder::ArtLab,
        Holder::LiveApp,
        Holder::Heretic,
        Holder::Agent,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Holder::Game => "game",
            Holder::ArtLab => "art_lab",
            Holder::LiveApp => "live_app",
            Holder::Heretic => "heretic",
            Holder::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Option<Holder> {
        Holder::ALL.into_iter().find(|h| h.as_str() == s)
    }

    /// The class a holder normally asks with. The live app asks as
    /// `Interactive` for live voice work (see `Request::class`).
    pub fn default_class(self) -> Class {
        match self {
            Holder::Game => Class::Game,
            Holder::Heretic => Class::Interactive,
            Holder::ArtLab | Holder::LiveApp | Holder::Agent => Class::Batch,
        }
    }
}

/// Priority: game > interactive > batch (the derive order is the priority).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Batch,
    Interactive,
    Game,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Batch => "batch",
            Class::Interactive => "interactive",
            Class::Game => "game",
        }
    }

    pub fn parse(s: &str) -> Option<Class> {
        [Class::Batch, Class::Interactive, Class::Game]
            .into_iter()
            .find(|c| c.as_str() == s)
    }
}

/// How big a job is, as far as the card keeper cares.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct JobSize {
    /// Video memory the job needs. Unknown means "the whole card" (24).
    pub vram_gb: f32,
    /// Estimated price in cents when the job runs on the rented card;
    /// `None` when the job cannot go there (needs local files, Heretic ...).
    #[serde(default)]
    pub remote_cost_cents: Option<u32>,
}

impl Default for JobSize {
    fn default() -> Self {
        JobSize {
            vram_gb: 24.0,
            remote_cost_cents: None,
        }
    }
}

/// What to do with non-game requests while a game runs. One setting, three
/// values (the user's open question, default `Wait`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    /// (a) Jobs wait until the game stops.
    #[default]
    Wait,
    /// (b) Jobs that can go remote run on the rented card, within the caps.
    /// Everything else waits.
    Rented {
        daily_cap_cents: u32,
        monthly_cap_cents: u32,
    },
    /// (c) Only jobs up to `max_vram_gb` run (next to the game); the rest wait.
    SmallOnly { max_vram_gb: f32 },
}

/// Money already spent on the rented card, from the cost meter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spend {
    pub today_cents: u32,
    pub month_cents: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Holds `card.lock`, `card.json` and `game.d/`.
    pub dir: PathBuf,
    /// The old game signal: this file exists while the card is lent
    /// (`stop-ai` creates it, `run-heretic` removes it). `None` switches it off.
    pub hold_file: Option<PathBuf>,
    pub policy: Policy,
    /// A holder that was asked to stop has this long before it is revoked.
    pub stop_grace_secs: i64,
    /// A waiter that did not ask again for this long leaves the queue.
    pub waiter_ttl_secs: i64,
    pub max_ttl_secs: i64,
    /// Heretic chat / live voice also asks running batch jobs to stop.
    pub interactive_preempts_batch: bool,
    /// How long to wait for the file lock before giving up.
    pub lock_timeout_ms: u64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            dir: crate::store::default_dir(),
            hold_file: Some(PathBuf::from("/run/heretic-hold")),
            policy: Policy::Wait,
            stop_grace_secs: 30,
            waiter_ttl_secs: 30,
            max_ttl_secs: 4 * 3600,
            interactive_preempts_batch: false,
            lock_timeout_ms: 5000,
        }
    }
}

impl Config {
    /// A config for a given directory with everything else default and the
    /// legacy hold file off (tests, CLI).
    pub fn in_dir(dir: impl Into<PathBuf>) -> Config {
        Config {
            dir: dir.into(),
            hold_file: None,
            ..Config::default()
        }
    }

    /// Where the config file lives when nobody names one:
    /// `$XDG_CONFIG_HOME/artlab/card.toml`, else `$HOME/.config/artlab/card.toml`.
    pub fn default_path() -> Option<PathBuf> {
        default_path_from(
            std::env::var_os("XDG_CONFIG_HOME"),
            std::env::var_os("HOME"),
        )
    }

    /// Read and parse one config file.
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Config::from_toml(&text).map_err(|e| e.to_string())
    }

    /// The config both the `artlab-card` binary (without `--config`) and the
    /// Art Lab server use, so they decide alike: the named file, or
    /// [`Config::default_path`] when it exists, else the defaults. A file that
    /// cannot be read or parsed gives the defaults and a warning; nothing
    /// here stops a caller from running.
    pub fn load_or_default(named: Option<&Path>) -> Loaded {
        Config::load_or_default_at(named, Config::default_path())
    }

    /// [`Config::load_or_default`] with the default path passed in (testable).
    pub fn load_or_default_at(named: Option<&Path>, default_path: Option<PathBuf>) -> Loaded {
        let (path, explicit) = match named {
            Some(p) => (p.to_path_buf(), true),
            None => match default_path {
                Some(p) if p.is_file() => (p, false),
                _ => return Loaded::defaults(),
            },
        };
        match Config::load(&path) {
            Ok(config) => Loaded {
                config,
                source: Some(path),
                warning: None,
            },
            Err(e) => Loaded {
                warning: Some(format!(
                    "card config {} is not usable ({e}); using the keeper defaults \
                     (policy wait){}",
                    path.display(),
                    if explicit {
                        ""
                    } else {
                        ". Fix or remove the file"
                    }
                )),
                ..Loaded::defaults()
            },
        }
    }

    /// Parse a TOML config; missing keys keep their defaults.
    pub fn from_toml(s: &str) -> Result<Config, toml::de::Error> {
        #[derive(Deserialize)]
        #[serde(default)]
        struct Raw {
            dir: Option<PathBuf>,
            hold_file: Option<PathBuf>,
            no_hold_file: bool,
            policy: Policy,
            stop_grace_secs: i64,
            waiter_ttl_secs: i64,
            max_ttl_secs: i64,
            interactive_preempts_batch: bool,
            lock_timeout_ms: u64,
        }
        impl Default for Raw {
            fn default() -> Self {
                let d = Config::default();
                Raw {
                    dir: None,
                    hold_file: None,
                    no_hold_file: false,
                    policy: d.policy,
                    stop_grace_secs: d.stop_grace_secs,
                    waiter_ttl_secs: d.waiter_ttl_secs,
                    max_ttl_secs: d.max_ttl_secs,
                    interactive_preempts_batch: d.interactive_preempts_batch,
                    lock_timeout_ms: d.lock_timeout_ms,
                }
            }
        }
        let r: Raw = toml::from_str(s)?;
        let d = Config::default();
        Ok(Config {
            dir: r.dir.unwrap_or(d.dir),
            hold_file: if r.no_hold_file {
                None
            } else {
                r.hold_file.or(d.hold_file)
            },
            policy: r.policy,
            stop_grace_secs: r.stop_grace_secs,
            waiter_ttl_secs: r.waiter_ttl_secs,
            max_ttl_secs: r.max_ttl_secs,
            interactive_preempts_batch: r.interactive_preempts_batch,
            lock_timeout_ms: r.lock_timeout_ms,
        })
    }
}

/// `Config::default_path` with the environment passed in (testable).
pub fn default_path_from(
    xdg_config_home: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<PathBuf> {
    let base = match xdg_config_home.filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(home.filter(|v| !v.is_empty())?).join(".config"),
    };
    Some(base.join("artlab").join("card.toml"))
}

/// The outcome of [`Config::load_or_default`].
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded {
    pub config: Config,
    /// The file the config came from; `None` = the defaults.
    pub source: Option<PathBuf>,
    /// Why a file was not used (it was there but could not be read or parsed).
    pub warning: Option<String>,
}

impl Loaded {
    fn defaults() -> Loaded {
        Loaded {
            config: Config::default(),
            source: None,
            warning: None,
        }
    }
}

/// What a caller asks for.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub holder: Holder,
    pub class: Class,
    pub size: JobSize,
    pub ttl_secs: i64,
    /// The process to watch: when it is gone the lease is dropped at once.
    pub pid: Option<u32>,
    /// A short label for the status page ("video 17").
    pub job: Option<String>,
    /// The caller will create the old hold file (it calls `stop-ai`), so the
    /// file must not be read as "a game runs" while this lease lives.
    pub created_hold: bool,
}

impl Request {
    pub fn new(holder: Holder, ttl_secs: i64) -> Request {
        Request {
            holder,
            class: holder.default_class(),
            size: JobSize::default(),
            ttl_secs,
            pid: Some(std::process::id()),
            job: None,
            created_hold: false,
        }
    }

    pub fn class(mut self, class: Class) -> Self {
        self.class = class;
        self
    }

    pub fn size(mut self, vram_gb: f32, remote_cost_cents: Option<u32>) -> Self {
        self.size = JobSize {
            vram_gb,
            remote_cost_cents,
        };
        self
    }

    pub fn pid(mut self, pid: Option<u32>) -> Self {
        self.pid = pid;
        self
    }

    pub fn job(mut self, job: &str) -> Self {
        self.job = Some(job.to_string());
        self
    }

    pub fn created_hold(mut self) -> Self {
        self.created_hold = true;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    /// A game started.
    GameMode,
    /// A higher class wants the card (only with `interactive_preempts_batch`).
    HigherPriority,
}

/// Someone holds the card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub holder: Holder,
    pub class: Class,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub size: JobSize,
    pub since: i64,
    pub expires_at: i64,
    /// Set when the holder is asked to stop; it is revoked `stop_grace_secs` later.
    #[serde(default)]
    pub stop_requested_at: Option<i64>,
    #[serde(default)]
    pub stop_reason: Option<StopReason>,
    /// A small job that runs next to the game (policy `small_only`).
    #[serde(default)]
    pub alongside: bool,
    #[serde(default)]
    pub created_hold: bool,
}

/// Someone waits for the card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Waiter {
    pub holder: Holder,
    pub class: Class,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub job: Option<String>,
    #[serde(default)]
    pub size: JobSize,
    /// When it joined the queue (keeps its place while it asks again).
    pub since: i64,
    /// Last time it asked again; too old and it leaves the queue.
    pub seen: i64,
}

/// The whole card state: the content of `card.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    #[serde(default)]
    pub leases: Vec<Lease>,
    #[serde(default)]
    pub waiters: Vec<Waiter>,
}

impl Default for State {
    fn default() -> Self {
        State {
            version: 1,
            leases: vec![],
            waiters: vec![],
        }
    }
}

impl State {
    pub fn lease_of(&self, holder: Holder) -> Option<&Lease> {
        self.leases.iter().find(|l| l.holder == holder)
    }

    pub fn waiter_of(&self, holder: Holder) -> Option<&Waiter> {
        self.waiters.iter().find(|w| w.holder == holder)
    }

    /// The queue in the order the card is handed out: higher class first,
    /// then first come, first served.
    pub fn queue_order(&self) -> Vec<&Waiter> {
        let mut v: Vec<&Waiter> = self.waiters.iter().collect();
        v.sort_by(|a, b| {
            b.class
                .cmp(&a.class)
                .then(a.since.cmp(&b.since))
                .then(a.holder.as_str().cmp(b.holder.as_str()))
        });
        v
    }
}
