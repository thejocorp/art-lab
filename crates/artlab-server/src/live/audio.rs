//! `pactl` parsing and calls to PipeWire through the Runner, and the OBS mic mutes.

use super::cmd::Runner;
use super::obs::{Obs, ObsError};
use serde::Serialize;
use serde_json::json;
use std::sync::Arc;

/// The two OBS inputs that carry the user's voice (plain and with effects).
pub const MICS: [&str; 2] = ["Mic", "Mic FX"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MicMode {
    Normal,
    Effect,
    Muted,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sink {
    pub index: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SinkInput {
    pub index: String,
    /// `application.name`
    pub app: String,
    /// The index of the sink it plays on.
    pub sink: String,
    /// `target.object`, when the player asked for a sink.
    pub target: Option<String>,
}

/// `pactl list short sinks`: `index<TAB>name<TAB>driver<TAB>...`
pub fn parse_sinks(short: &str) -> Vec<Sink> {
    short
        .lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some(Sink {
                index: f.next()?.trim().to_string(),
                name: f.next()?.trim().to_string(),
            })
        })
        .filter(|s| !s.index.is_empty() && !s.name.is_empty())
        .collect()
}

/// `pactl list sink-inputs`: blocks that start with `Sink Input #<index>`.
pub fn parse_sink_inputs(out: &str) -> Vec<SinkInput> {
    out.split("Sink Input #")
        .skip(1)
        .filter_map(|block| {
            let index = block.lines().next()?.trim().to_string();
            let mut sink = String::new();
            let (mut app, mut target) = (None, None);
            for line in block.lines().skip(1) {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("Sink:") {
                    sink = v.trim().to_string();
                } else if let Some(v) = property(line, "application.name") {
                    app = Some(v);
                } else if let Some(v) = property(line, "target.object") {
                    target = Some(v);
                }
            }
            Some(SinkInput {
                index,
                app: app.unwrap_or_default(),
                sink,
                target,
            })
        })
        .collect()
}

/// `key = "value"` -> value.
fn property(line: &str, key: &str) -> Option<String> {
    let v = line
        .strip_prefix(key)?
        .trim_start()
        .strip_prefix('=')?
        .trim();
    Some(v.strip_prefix('"')?.strip_suffix('"')?.to_string())
}

pub async fn sinks(runner: &dyn Runner) -> Vec<Sink> {
    parse_sinks(
        &runner
            .run(&["pactl", "list", "short", "sinks"])
            .await
            .stdout,
    )
}

pub async fn sink_inputs(runner: &dyn Runner) -> Vec<SinkInput> {
    parse_sink_inputs(&runner.run(&["pactl", "list", "sink-inputs"]).await.stdout)
}

pub async fn move_sink_input(runner: &dyn Runner, index: &str, sink: &str) {
    runner.run(&["pactl", "move-sink-input", index, sink]).await;
}

// ---- the mic -----------------------------------------------------------------------------------

/// Effect when Mic FX is open, Normal when only Mic is, Muted when both are shut. None when OBS cannot say.
pub async fn mic_mode(obs: &Obs) -> Option<MicMode> {
    let mic = obs
        .safe("GetInputMute", json!({"inputName": "Mic"}))
        .await?;
    let fx = obs
        .safe("GetInputMute", json!({"inputName": "Mic FX"}))
        .await?;
    Some(if fx["inputMuted"] == false {
        MicMode::Effect
    } else if mic["inputMuted"] == false {
        MicMode::Normal
    } else {
        MicMode::Muted
    })
}

pub async fn set_mic(obs: &Obs, mode: MicMode) -> Result<(), ObsError> {
    let effect = mode == MicMode::Effect;
    let (mic_muted, fx_muted) = match mode {
        MicMode::Muted => (true, true),
        _ => (effect, !effect),
    };
    for (name, muted) in [("Mic FX", fx_muted), ("Mic", mic_muted)] {
        obs.call(
            "SetInputMute",
            json!({"inputName": name, "inputMuted": muted}),
        )
        .await?;
    }
    Ok(())
}

/// Mutes the user's mics while something else speaks on the stream (a speech from the library) and gives the mics
/// back as they were when the last guard is dropped. The state is saved once, however many guards exist.
pub struct MicMuter {
    obs: Arc<Obs>,
    inner: Arc<tokio::sync::Mutex<Held>>,
}

#[derive(Default)]
struct Held {
    count: usize,
    saved: Vec<(String, bool)>,
}

pub struct MicGuard {
    obs: Arc<Obs>,
    inner: Arc<tokio::sync::Mutex<Held>>,
}

impl MicMuter {
    pub fn new(obs: Arc<Obs>) -> Self {
        Self {
            obs,
            inner: Default::default(),
        }
    }

    pub async fn acquire(&self) -> MicGuard {
        let mut held = self.inner.lock().await;
        held.count += 1;
        if held.count == 1 {
            held.saved.clear();
            for name in MICS {
                if let Some(r) = self
                    .obs
                    .safe("GetInputMute", json!({"inputName": name}))
                    .await
                {
                    held.saved.push((name.to_string(), r["inputMuted"] == true));
                }
                self.obs
                    .safe(
                        "SetInputMute",
                        json!({"inputName": name, "inputMuted": true}),
                    )
                    .await;
            }
        }
        MicGuard {
            obs: self.obs.clone(),
            inner: self.inner.clone(),
        }
    }
}

impl Drop for MicGuard {
    fn drop(&mut self) {
        let (obs, inner) = (self.obs.clone(), self.inner.clone());
        // the restore needs OBS calls, so it runs as its own task; the lock keeps it in order with acquire()
        // no runtime means the server is shutting down; OBS is left as it is then
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        rt.spawn(async move {
            let mut held = inner.lock().await;
            held.count -= 1;
            if held.count == 0 {
                for (name, muted) in std::mem::take(&mut held.saved) {
                    obs.safe(
                        "SetInputMute",
                        json!({"inputName": name, "inputMuted": muted}),
                    )
                    .await;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SINKS: &str = include_str!("../../tests/fixtures/pactl-short-sinks.txt");
    const INPUTS: &str = include_str!("../../tests/fixtures/pactl-sink-inputs.txt");

    #[test]
    fn short_sinks_parse() {
        let s = parse_sinks(SINKS);
        assert_eq!(s.len(), 4);
        assert_eq!(s[0].index, "3");
        assert!(s[0].name.starts_with("alsa_output.usb-speaker"));
        assert_eq!(
            s[3],
            Sink {
                index: "61".into(),
                name: "stream_desktop".into()
            }
        );
        assert!(parse_sinks("").is_empty());
        assert!(parse_sinks("garbage without tabs").is_empty());
    }

    #[test]
    fn sink_inputs_parse() {
        let i = parse_sink_inputs(INPUTS);
        assert_eq!(i.len(), 5);
        assert_eq!(
            i[0],
            SinkInput {
                index: "86".into(),
                app: "WEBRTC VoiceEngine".into(),
                sink: "3".into(),
                target: None
            }
        );
        // a notification that only mentions Discord in its media name is Brave's
        assert_eq!(i[1].app, "Brave");
        assert_eq!((i[2].app.as_str(), i[2].sink.as_str()), ("ZapZap", "61"));
        assert_eq!(i[4].target.as_deref(), Some("stream_break"));
        assert!(parse_sink_inputs("").is_empty());
    }
}
