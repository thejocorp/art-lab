//! What the page shows about the stream. Slice 2: OBS, live, record, scene, profile, key.

use super::audio::{self, MicMode};
use super::calls::CallsView;
use super::LiveState;
use serde::Serialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// An older scene merged into Stream: it stays in OBS but not on the page.
pub const MERGED_SCENE: &str = "Screen and mic";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    /// `closed` (no OBS process), `starting` (process, no connection yet), `running`.
    pub obs: &'static str,
    pub music: super::music::MusicView,
    pub twitch: super::twitch::TwitchView,
    /// Only while connected.
    #[serde(flatten)]
    pub stream: Option<Stream>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stream {
    pub live: bool,
    pub reconnecting: bool,
    pub live_time: String,
    pub rec: bool,
    pub rec_time: String,
    pub scene: String,
    pub scenes: Vec<String>,
    pub profile: String,
    pub profiles: Vec<String>,
    /// `Twitch` or `YouTube`. The key itself never leaves the server.
    pub service: &'static str,
    pub key_set: bool,
    /// None when OBS cannot say.
    pub mic: Option<MicMode>,
    pub calls: CallsView,
    pub health: Health,
}

/// The stream's health line, over the last 2 s or more.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Health {
    /// Sent to the stream service; 0 when not live.
    pub kbps: u64,
    /// Frames the network dropped, percent.
    pub drop_pct: f64,
    pub fps: f64,
    /// Frames OBS was too late to draw, percent (the PC, not the network).
    pub lag_pct: f64,
}

/// Counters from GetStreamStatus and GetStats at one moment.
#[derive(Clone, Copy)]
struct Sample {
    at: Instant,
    bytes: f64,
    dropped: f64,
    sent: f64,
    late: f64,
    drawn: f64,
}

impl Sample {
    fn of(at: Instant, stream: &Value, stats: &Value) -> Self {
        let n = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
        Sample {
            at,
            bytes: n(stream, "outputBytes"),
            dropped: n(stream, "outputSkippedFrames"),
            sent: n(stream, "outputTotalFrames"),
            late: n(stats, "renderSkippedFrames"),
            drawn: n(stats, "renderTotalFrames"),
        }
    }
}

/// The numbers between two samples; a counter that went back (a new live) counts as 0.
fn rates(a: &Sample, b: &Sample, fps: f64) -> Health {
    let d = |x: f64, y: f64| (y - x).max(0.0);
    let pct = |part: f64, all: f64| {
        if all > 0.0 {
            (part / all * 1000.0).round() / 10.0
        } else {
            0.0
        }
    };
    let ms = b.at.duration_since(a.at).as_millis().max(1) as f64;
    Health {
        kbps: (d(a.bytes, b.bytes) * 8.0 / ms).round() as u64,
        drop_pct: pct(d(a.dropped, b.dropped), d(a.sent, b.sent)),
        fps: (fps * 10.0).round() / 10.0,
        lag_pct: pct(d(a.late, b.late), d(a.drawn, b.drawn)),
    }
}

/// A value that OBS is asked for at most every few seconds.
#[derive(Default)]
struct Cached<T> {
    at: Option<Instant>,
    val: T,
}

impl<T: Clone> Cached<T> {
    fn fresh(&self, secs: u64) -> Option<T> {
        self.at
            .filter(|t| t.elapsed() < Duration::from_secs(secs))
            .map(|_| self.val.clone())
    }
    fn set(&mut self, val: T) -> T {
        self.at = Some(Instant::now());
        self.val = val.clone();
        val
    }
}

/// Scenes and profiles are re-read every 5 s, the stream service and key every 10 s.
#[derive(Default)]
pub struct Cache {
    scenes: Cached<Vec<String>>,
    profiles: Cached<(String, Vec<String>)>,
    key: Cached<(&'static str, bool)>,
    sample: Option<Sample>,
    health: Health,
}

impl Cache {
    pub fn forget(&mut self) {
        self.scenes.at = None;
        self.profiles.at = None;
        self.key.at = None;
    }

    /// A new window every 2 s or more; in between the last numbers stand, so the line does not flicker.
    fn health(&mut self, now: Sample, fps: f64) -> Health {
        match self.sample {
            Some(p) if now.at.duration_since(p.at) < Duration::from_secs(2) => {}
            Some(p) => {
                self.health = rates(&p, &now, fps);
                self.sample = Some(now);
            }
            None => self.sample = Some(now),
        }
        self.health.clone()
    }
}

/// Classifies the OBS stream destination as Twitch or YouTube.
pub fn detect_service(settings: &Value) -> &'static str {
    let svc = settings["service"]
        .as_str()
        .unwrap_or_default()
        .to_lowercase();
    if svc.contains("twitch") {
        "Twitch"
    } else {
        "YouTube"
    }
}

fn names(v: &Value, key: &str) -> Vec<String> {
    v[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

pub async fn collect(live: &LiveState) -> Status {
    if !live.obs.up() {
        let obs = if live.obs.process_running() {
            "starting"
        } else {
            "closed"
        };
        return Status {
            obs,
            music: live.music.view(),
            twitch: live.twitch.view(),
            stream: None,
        };
    }
    let obs = &live.obs;
    let none = || json!({});
    let s = obs
        .safe("GetStreamStatus", none())
        .await
        .unwrap_or_else(none);
    let r = obs
        .safe("GetRecordStatus", none())
        .await
        .unwrap_or_else(none);
    let cur = obs
        .safe("GetCurrentProgramScene", none())
        .await
        .unwrap_or_else(none);
    let stats = obs.safe("GetStats", none()).await.unwrap_or_else(none);
    let health = live.cache.lock().unwrap().health(
        Sample::of(Instant::now(), &s, &stats),
        stats["activeFps"].as_f64().unwrap_or(0.0),
    );

    let cached_scenes = live.cache.lock().unwrap().scenes.fresh(5);
    let scenes = match cached_scenes {
        Some(v) if !v.is_empty() => v,
        _ => {
            let mut list: Vec<(i64, String)> = obs
                .safe("GetSceneList", none())
                .await
                .and_then(|l| l["scenes"].as_array().cloned())
                .unwrap_or_default()
                .iter()
                .filter_map(|x| {
                    Some((
                        x["sceneIndex"].as_i64()?,
                        x["sceneName"].as_str()?.to_string(),
                    ))
                })
                .filter(|(_, n)| n != MERGED_SCENE)
                .collect();
            list.sort_by_key(|(i, _)| -i);
            live.cache
                .lock()
                .unwrap()
                .scenes
                .set(list.into_iter().map(|(_, n)| n).collect())
        }
    };
    let cached_profiles = live.cache.lock().unwrap().profiles.fresh(5);
    let (profile, profiles) = match cached_profiles {
        Some(v) if !v.1.is_empty() => v,
        _ => {
            let p = obs
                .safe("GetProfileList", none())
                .await
                .unwrap_or_else(none);
            let cur = p["currentProfileName"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            live.cache
                .lock()
                .unwrap()
                .profiles
                .set((cur, names(&p, "profiles")))
        }
    };
    let cached_key = live.cache.lock().unwrap().key.fresh(10);
    let (service, key_set) = match cached_key {
        Some(v) => v,
        None => {
            let sv = obs
                .safe("GetStreamServiceSettings", none())
                .await
                .unwrap_or_else(none);
            let st = &sv["streamServiceSettings"];
            let key_set = st["key"].as_str().is_some_and(|k| !k.is_empty());
            live.cache
                .lock()
                .unwrap()
                .key
                .set((detect_service(st), key_set))
        }
    };

    let time = |v: &Value| {
        v["outputTimecode"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(8)
            .collect()
    };
    Status {
        obs: "running",
        music: live.music.view(),
        twitch: live.twitch.view(),
        stream: Some(Stream {
            live: s["outputActive"].as_bool().unwrap_or(false),
            reconnecting: s["outputReconnecting"].as_bool().unwrap_or(false),
            live_time: time(&s),
            rec: r["outputActive"].as_bool().unwrap_or(false),
            rec_time: time(&r),
            scene: cur["currentProgramSceneName"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            scenes,
            profile,
            profiles,
            service,
            key_set,
            mic: audio::mic_mode(obs).await,
            calls: live.calls.lock().unwrap().view(),
            health,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_are_per_window_and_survive_a_new_live() {
        let t = Instant::now();
        let a = Sample {
            at: t,
            bytes: 0.0,
            dropped: 10.0,
            sent: 1000.0,
            late: 5.0,
            drawn: 1000.0,
        };
        let b = Sample {
            at: t + Duration::from_secs(2),
            bytes: 2_050_000.0, // 8.2 Mbit/s over 2 s
            dropped: 13.0,
            sent: 1120.0,
            late: 11.0,
            drawn: 1120.0,
        };
        assert_eq!(
            rates(&a, &b, 59.94),
            Health {
                kbps: 8200,
                drop_pct: 2.5,
                fps: 59.9,
                lag_pct: 5.0
            }
        );
        // the counters start again at a new live: nothing negative
        let c = Sample {
            at: t + Duration::from_secs(4),
            bytes: 0.0,
            dropped: 0.0,
            sent: 10.0,
            late: 0.0,
            drawn: 1200.0,
        };
        assert_eq!(
            rates(&b, &c, 60.0),
            Health {
                kbps: 0,
                drop_pct: 0.0,
                fps: 60.0,
                lag_pct: 0.0
            }
        );
    }

    #[test]
    fn detect_service_distinguishes_twitch_and_youtube() {
        assert_eq!(detect_service(&json!({"service": "Twitch"})), "Twitch");
        assert_eq!(
            detect_service(&json!({"service": "YouTube - RTMPS"})),
            "YouTube"
        );
    }
}
