//! The game signal. A running game is told to the keeper in two ways:
//!
//! * `game.d/<pid>`: one marker file per game wrapper (a launcher script), named
//!   by the wrapper's process id. A marker whose process is gone is ignored,
//!   so a killed wrapper cannot hold the card for ever. Two games at once
//!   (a game and its launcher) work because each wrapper has its own marker.
//! * the old `/run/heretic-hold` file, kept so nothing has to change on day
//!   one. It is ambiguous (a tool that pauses Heretic also
//!   creates it), see `decide::game_mode`.

use crate::decide::Signals;
use crate::model::Config;
use crate::store::{Liveness, GAME_DIR};
use crate::Result;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub trait GameSignal: Send + Sync {
    fn read(&self) -> Signals;
}

pub struct FileSignal {
    markers: PathBuf,
    hold_file: Option<PathBuf>,
    live: Arc<dyn Liveness>,
}

impl FileSignal {
    pub fn new(cfg: &Config, live: Arc<dyn Liveness>) -> FileSignal {
        FileSignal {
            markers: cfg.dir.join(GAME_DIR),
            hold_file: cfg.hold_file.clone(),
            live,
        }
    }
}

impl GameSignal for FileSignal {
    fn read(&self) -> Signals {
        Signals {
            markers: live_markers(&self.markers, self.live.as_ref()) > 0,
            hold_file: self.hold_file.as_deref().is_some_and(Path::exists),
        }
    }
}

/// Number of markers whose process still runs. Stale markers are removed.
fn live_markers(dir: &Path, live: &dyn Liveness) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for e in rd.flatten() {
        match e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) {
            Some(pid) if live.alive(pid) => n += 1,
            Some(_) => {
                let _ = std::fs::remove_file(e.path());
            }
            None => {}
        }
    }
    n
}

/// A game wrapper starts: leave a marker named by its process id.
pub fn game_begin(cfg: &Config, pid: u32) -> Result<()> {
    let dir = cfg.dir.join(GAME_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(pid.to_string()), b"")?;
    Ok(())
}

/// A game wrapper ends: remove its marker. Returns how many other games still
/// run (the card goes back only when it is 0).
pub fn game_end(cfg: &Config, pid: u32, live: &dyn Liveness) -> Result<usize> {
    let dir = cfg.dir.join(GAME_DIR);
    match std::fs::remove_file(dir.join(pid.to_string())) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    Ok(live_markers(&dir, live))
}

/// A signal you set by hand (tests).
#[derive(Default)]
pub struct ManualSignal(Mutex<Signals>);

impl ManualSignal {
    pub fn set(&self, s: Signals) {
        *self.0.lock().unwrap() = s;
    }
}

impl GameSignal for ManualSignal {
    fn read(&self) -> Signals {
        *self.0.lock().unwrap()
    }
}

impl<T: GameSignal + ?Sized> GameSignal for Arc<T> {
    fn read(&self) -> Signals {
        (**self).read()
    }
}
