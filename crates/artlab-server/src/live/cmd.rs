//! External commands behind one trait, so tests record them instead of running them.

use async_trait::async_trait;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::oneshot;

#[derive(Debug, Clone, Default)]
pub struct Output {
    /// Exit code 0.
    pub ok: bool,
    pub stdout: String,
}

#[async_trait]
pub trait Runner: Send + Sync {
    /// Runs to the end (10 s at most) and returns what it printed.
    async fn run(&self, argv: &[&str]) -> Output;
    /// Starts a program detached from the server (`setsid -f`, own user scope), without waiting.
    fn spawn(&self, argv: &[&str]);
    /// Plays `decoder | player` until the player ends or `stop` fires (or its sender is dropped); then both
    /// children are killed. Used for the stream music.
    async fn pipe(&self, decoder: &[&str], player: &[&str], stop: oneshot::Receiver<()>);
}

/// Runs real commands inside the user's desktop session (see `session_defaults`).
pub struct SystemRunner;

/// The server runs as a system unit (`run-artlab`), outside the desktop session. What it starts (OBS, the voice
/// chain, `pactl`, `pw-play`, the X tools) needs the display, the user's runtime folder (PipeWire) and the session
/// bus; these are added when the server's own environment (`get`) lacks them. Without them OBS starts
/// with no mic and no desktop sound ("Host is down" in the voice chain log).
fn session_defaults(
    get: impl Fn(&str) -> Option<OsString>,
    uid: u32,
) -> Vec<(&'static str, String)> {
    let mut add = Vec::new();
    if get("DISPLAY").is_none() {
        add.push(("DISPLAY", ":0".to_string()));
    }
    let runtime = match get("XDG_RUNTIME_DIR") {
        Some(d) => d.to_string_lossy().into_owned(),
        None => {
            let d = format!("/run/user/{uid}");
            add.push(("XDG_RUNTIME_DIR", d.clone()));
            d
        }
    };
    if get("DBUS_SESSION_BUS_ADDRESS").is_none() {
        add.push((
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={runtime}/bus"),
        ));
    }
    add
}

fn command(argv: &[&str]) -> Command {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]);
    // /proc/self belongs to the user this server runs as
    let uid = std::fs::metadata("/proc/self").map_or(1000, |m| m.uid());
    c.envs(session_defaults(|k| std::env::var_os(k), uid));
    c
}

#[async_trait]
impl Runner for SystemRunner {
    async fn run(&self, argv: &[&str]) -> Output {
        let mut c = command(argv);
        c.stdin(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        match tokio::time::timeout(Duration::from_secs(10), c.output()).await {
            Ok(Ok(o)) => Output {
                ok: o.status.success(),
                stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            },
            _ => Output::default(),
        }
    }

    fn spawn(&self, argv: &[&str]) {
        // own scope in the user's user manager: outside the server's unit, so a server restart does not kill OBS and its
        // 512 MB limit does not apply (else a deploy would stop OBS with the unit)
        let mut c = command(&[
            "setsid",
            "-f",
            "systemd-run",
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--",
        ]);
        c.args(argv)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match c.spawn() {
            // setsid -f forks and exits at once; reap it so no zombie stays
            Ok(mut child) => {
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
            }
            Err(e) => tracing::warn!("live: cannot start {}: {e}", argv[0]),
        }
    }
    async fn pipe(&self, decoder: &[&str], player: &[&str], stop: oneshot::Receiver<()>) {
        let mut dec = command(decoder);
        dec.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(mut dec) = dec.spawn() else {
            tracing::warn!("live: cannot start {}", decoder[0]);
            return;
        };
        let Some(Ok(pcm)) = dec
            .stdout
            .take()
            .map(|o| o.into_owned_fd().map(Stdio::from))
        else {
            return;
        };
        let mut play = command(player);
        play.stdin(pcm)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let Ok(mut play) = play.spawn() else {
            tracing::warn!("live: cannot start {}", player[0]);
            let _ = dec.kill().await;
            return;
        };
        tokio::select! {
            _ = play.wait() => {}
            _ = stop => {}
        }
        let _ = play.kill().await;
        let _ = dec.kill().await;
    }
}

type Answer = Box<dyn Fn(&[String]) -> Output + Send + Sync>;

/// Test double: answers with a closure and records every command (`run` and `spawn`).
pub struct RecordingRunner {
    answer: Answer,
    pub calls: std::sync::Mutex<Vec<Vec<String>>>,
    /// How long a fake `pipe` plays before the track ends by itself; 0 = until stopped.
    pub track_ms: std::sync::atomic::AtomicU64,
}

impl RecordingRunner {
    pub fn new(answer: impl Fn(&[String]) -> Output + Send + Sync + 'static) -> Self {
        Self {
            answer: Box::new(answer),
            calls: Default::default(),
            track_ms: Default::default(),
        }
    }

    pub fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }

    fn record(&self, argv: &[&str]) -> Vec<String> {
        let v: Vec<String> = argv.iter().map(|s| s.to_string()).collect();
        self.calls.lock().unwrap().push(v.clone());
        v
    }
}

#[async_trait]
impl Runner for RecordingRunner {
    async fn run(&self, argv: &[&str]) -> Output {
        let v = self.record(argv);
        (self.answer)(&v)
    }

    fn spawn(&self, argv: &[&str]) {
        self.record(argv);
    }

    async fn pipe(&self, decoder: &[&str], player: &[&str], stop: oneshot::Receiver<()>) {
        self.record(decoder);
        self.record(player);
        let ms = self.track_ms.load(std::sync::atomic::Ordering::SeqCst);
        if ms == 0 {
            let _ = stop.await;
        } else {
            let _ = tokio::time::timeout(Duration::from_millis(ms), stop).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_system_unit_gets_the_desktop_session() {
        let add = session_defaults(|_| None, 1000);
        assert_eq!(
            add,
            vec![
                ("DISPLAY", ":0".to_string()),
                ("XDG_RUNTIME_DIR", "/run/user/1000".to_string()),
                (
                    "DBUS_SESSION_BUS_ADDRESS",
                    "unix:path=/run/user/1000/bus".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_desktop_session_is_left_alone() {
        assert!(session_defaults(|k| Some(OsString::from(format!("set {k}"))), 1000).is_empty());
    }

    #[test]
    fn the_bus_follows_a_runtime_folder_that_is_set() {
        let get = |k: &str| (k == "XDG_RUNTIME_DIR").then(|| OsString::from("/run/user/1001"));
        let add = session_defaults(get, 1000);
        assert!(add.contains(&(
            "DBUS_SESSION_BUS_ADDRESS",
            "unix:path=/run/user/1001/bus".to_string()
        )));
        assert!(!add.iter().any(|(k, _)| *k == "XDG_RUNTIME_DIR"));
    }
}
