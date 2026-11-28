//! The I/O behind traits: the clock, process checks, the money meter and the
//! shared state file. `FileStore` is the cross-process part: an exclusive
//! `flock` on `card.lock` around every read-modify-write of `card.json`.

use crate::model::{Spend, State};
use crate::{Error, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const LOCK_FILE: &str = "card.lock";
pub const STATE_FILE: &str = "card.json";
pub const GAME_DIR: &str = "game.d";

pub trait Clock: Send + Sync {
    /// Unix time in seconds.
    fn now(&self) -> i64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }
}

/// A clock you move by hand (tests).
pub struct ManualClock(std::sync::atomic::AtomicI64);

impl ManualClock {
    pub fn new(now: i64) -> ManualClock {
        ManualClock(std::sync::atomic::AtomicI64::new(now))
    }

    pub fn advance(&self, secs: i64) {
        self.0.fetch_add(secs, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now(&self) -> i64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl<T: Clock + ?Sized> Clock for std::sync::Arc<T> {
    fn now(&self) -> i64 {
        (**self).now()
    }
}

/// Does this process id still run?
pub trait Liveness: Send + Sync {
    fn alive(&self, pid: u32) -> bool;
}

/// Linux: `/proc/<pid>/stat`; a zombie counts as gone.
pub struct ProcLiveness;

impl Liveness for ProcLiveness {
    fn alive(&self, pid: u32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(s) => {
                // "pid (comm) S ...": the comm may hold spaces and brackets
                let state = s
                    .rsplit_once(')')
                    .and_then(|(_, r)| r.trim().chars().next());
                !matches!(state, Some('Z') | Some('X'))
            }
            Err(_) => false,
        }
    }
}

/// Money already spent on the rented card (the cost meter of M4 will fill this).
pub trait SpendLedger: Send + Sync {
    fn spent(&self, now: i64) -> Spend;
}

pub struct NoSpend;

impl SpendLedger for NoSpend {
    fn spent(&self, _now: i64) -> Spend {
        Spend::default()
    }
}

/// The shared state. `transact` loads the state, runs `f`, and saves it,
/// all while no other process can do the same.
pub trait Store: Send + Sync {
    fn transact(&self, f: &mut dyn FnMut(&mut State)) -> Result<()>;
}

/// In memory, one process (unit tests).
#[derive(Default)]
pub struct MemStore(Mutex<State>);

impl MemStore {
    pub fn snapshot(&self) -> State {
        self.0.lock().unwrap().clone()
    }
}

impl Store for MemStore {
    fn transact(&self, f: &mut dyn FnMut(&mut State)) -> Result<()> {
        f(&mut self.0.lock().unwrap());
        Ok(())
    }
}

/// `$ARTLAB_CARD_DIR`, else `$XDG_RUNTIME_DIR/artlab-card`, else
/// `/run/user/<uid>/artlab-card`. /run is a RAM disk: a reboot clears it, so
/// no lease survives a reboot.
pub fn default_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ARTLAB_CARD_DIR") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("XDG_RUNTIME_DIR") {
        return Path::new(&d).join("artlab-card");
    }
    let uid = std::fs::metadata("/proc/self")
        .map(|m| m.uid())
        .unwrap_or(0);
    PathBuf::from(format!("/run/user/{uid}/artlab-card"))
}

pub struct FileStore {
    dir: PathBuf,
    timeout: Duration,
}

impl FileStore {
    pub fn new(dir: impl Into<PathBuf>, lock_timeout: Duration) -> FileStore {
        FileStore {
            dir: dir.into(),
            timeout: lock_timeout,
        }
    }

    /// Take the exclusive flock; give up after the timeout. The lock goes
    /// away when the returned file is dropped or the process dies.
    pub fn lock(&self) -> Result<File> {
        std::fs::create_dir_all(&self.dir)?;
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.dir.join(LOCK_FILE))?;
        let start = Instant::now();
        loop {
            match f.try_lock() {
                Ok(()) => return Ok(f),
                Err(TryLockError::WouldBlock) => {
                    if start.elapsed() >= self.timeout {
                        return Err(Error::LockTimeout);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(TryLockError::Error(e)) => return Err(e.into()),
            }
        }
    }

    fn load(&self) -> Result<State> {
        let path = self.dir.join(STATE_FILE);
        let mut text = String::new();
        match File::open(&path) {
            Ok(mut f) => {
                f.read_to_string(&mut text)?;
            }
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(State::default()),
            Err(e) => return Err(e.into()),
        }
        match serde_json::from_str::<State>(&text) {
            Ok(s) if s.version == 1 => Ok(s),
            Ok(s) => Err(Error::UnsupportedVersion(s.version)),
            Err(e) => {
                // A torn or hand-edited file must not block the card for good:
                // keep a copy for the post-mortem and start empty.
                tracing::warn!("{}: unreadable ({e}); starting empty", path.display());
                let _ = std::fs::rename(&path, self.dir.join("card.json.corrupt"));
                Ok(State::default())
            }
        }
    }

    fn save(&self, state: &State) -> Result<()> {
        let tmp = self
            .dir
            .join(format!("{}.tmp.{}", STATE_FILE, std::process::id()));
        let mut f = File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(state)?.as_bytes())?;
        f.sync_data()?;
        std::fs::rename(&tmp, self.dir.join(STATE_FILE))?;
        Ok(())
    }
}

impl Store for FileStore {
    fn transact(&self, f: &mut dyn FnMut(&mut State)) -> Result<()> {
        let _lock = self.lock()?;
        let mut state = self.load()?;
        f(&mut state);
        self.save(&state)
    }
}

impl<T: Store + ?Sized> Store for std::sync::Arc<T> {
    fn transact(&self, f: &mut dyn FnMut(&mut State)) -> Result<()> {
        (**self).transact(f)
    }
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
