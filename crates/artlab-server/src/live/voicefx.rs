//! Voice effects and the noise filter on the PipeWire chain OBS hears. The state file (`voice_studio_file`) keeps the
//! last pick, so a start script can bring it back when OBS starts: `artlab_voice_fx_in` = the effect voice ("Mic FX"), `artlab_voice_in` = the clean voice
//! ("Mic") with the DeepFilterNet noise removal.

use super::{audio::MicMode, calls, LiveState};
use crate::api::ApiError;
use serde::Deserialize;
use serde_json::{json, Map, Value};

const RING: &str = "ring:Modulation depth (0=none, 1=AM, 2=RM)";
const NOISE: &str = "ai:Attenuation Limit (dB)";
const KEYBOARD: &str = "Keyboard cut";

/// Every effect control at rest; a preset changes some of them.
const NEUTRAL: [(&str, f64); 13] = [
    ("tune:corr", 0.0),
    ("tune:fastmode", 0.0),
    ("tune:filter", 0.1),
    ("pitch:Semitones", 0.0),
    ("pitch:Formant Preserving", 1.0),
    (RING, 0.0),
    ("ring:Frequency (Hz)", 50.0),
    ("crush:Bit depth", 24.0),
    ("crush:Sample rate (Hz)", 48000.0),
    ("hp:Freq", 20.0),
    ("lp:Freq", 20000.0),
    ("reverb:Dry/wet mix", 0.0),
    ("reverb:Reverb time", 1.5),
];

type Preset = (&'static str, &'static [(&'static str, f64)]);

/// The 14 effect presets.
pub const PRESETS: [Preset; 14] = [
    ("Autotune soft", &[("tune:corr", 0.6)]),
    (
        "Autotune hard",
        &[
            ("tune:corr", 1.0),
            ("tune:fastmode", 1.0),
            ("tune:filter", 0.02),
        ],
    ),
    ("Deep", &[("pitch:Semitones", -4.0)]),
    ("Very deep", &[("pitch:Semitones", -7.0)]),
    ("High", &[("pitch:Semitones", 5.0)]),
    (
        "Chipmunk",
        &[("pitch:Semitones", 9.0), ("pitch:Formant Preserving", 0.0)],
    ),
    (
        "Robot",
        &[
            ("tune:corr", 1.0),
            ("tune:fastmode", 1.0),
            ("tune:filter", 0.02),
            (RING, 2.0),
            ("ring:Frequency (Hz)", 50.0),
        ],
    ),
    (
        "Demon",
        &[
            ("pitch:Semitones", -8.0),
            ("pitch:Formant Preserving", 0.0),
            ("reverb:Dry/wet mix", 0.3),
            ("reverb:Reverb time", 3.0),
        ],
    ),
    (
        "Alien",
        &[
            ("pitch:Semitones", 3.0),
            (RING, 1.0),
            ("ring:Frequency (Hz)", 400.0),
            ("reverb:Dry/wet mix", 0.2),
        ],
    ),
    (
        "Old radio",
        &[
            ("hp:Freq", 400.0),
            ("lp:Freq", 3200.0),
            ("crush:Bit depth", 10.0),
        ],
    ),
    (
        "Telephone",
        &[
            ("hp:Freq", 500.0),
            ("lp:Freq", 2800.0),
            ("crush:Bit depth", 8.0),
            ("crush:Sample rate (Hz)", 8000.0),
        ],
    ),
    (
        "Big hall",
        &[("reverb:Dry/wet mix", 0.4), ("reverb:Reverb time", 4.0)],
    ),
    (
        "Giant",
        &[
            ("pitch:Semitones", -5.0),
            ("pitch:Formant Preserving", 0.0),
            ("reverb:Dry/wet mix", 0.35),
            ("reverb:Reverb time", 5.0),
        ],
    ),
    (
        "Megaphone",
        &[
            ("hp:Freq", 700.0),
            ("lp:Freq", 4000.0),
            ("crush:Bit depth", 6.0),
        ],
    ),
];

/// Noise filter steps: how far DeepFilterNet may push noise down (dB). Strong is the default.
pub const NOISE_STEPS: [(&str, f64); 5] = [
    ("Off", 0.0),
    ("Light", 18.0),
    ("Medium", 36.0),
    ("Strong", 60.0),
    ("Max", 100.0),
];

/// Voice sound steps for the clean voice: presence, air, warmth (the 300 Hz band) and low cut.
/// Clear (air -1, softer S sounds) is the default. Only the EQ moves,
/// never the gain: the level after the compressor is tuned.
pub const SOUND_STEPS: [(&str, [f64; 4]); 4] = [
    ("Natural", [0.0, 0.0, 0.0, 80.0]),
    ("Clear", [1.5, -1.0, -2.0, 80.0]),
    ("Warm", [0.5, -2.0, 1.0, 70.0]),
    ("Radio", [3.0, 0.0, -3.0, 100.0]),
];
const SOUND_KEYS: [(&str, &str); 4] = [
    ("presence", "presence:Gain"),
    ("air", "air:Gain"),
    ("warmth", "mud:Gain"),
    ("lowcut", "lowcut:Freq"),
];

/// The step the saved EQ matches; a tune made elsewhere is "Custom".
fn sound_of(enh: Option<&Value>) -> &'static str {
    let Some(enh) = enh else { return "Clear" };
    SOUND_STEPS
        .iter()
        .find(|(_, vals)| {
            SOUND_KEYS
                .iter()
                .zip(vals)
                .all(|((k, _), v)| enh[*k].as_f64() == Some(*v))
        })
        .map_or("Custom", |s| s.0)
}

#[derive(Debug, Default, Deserialize)]
pub struct Set {
    /// A preset name, or "clean" for the effect voice at rest.
    pub preset: Option<String>,
    /// DeepFilterNet attenuation limit, 0 to 100 dB.
    pub noise: Option<f64>,
    /// OBS's "Keyboard cut" expander on both mics.
    pub keyboard: Option<bool>,
    /// A voice sound step for the clean voice.
    pub sound: Option<String>,
}

fn load(live: &LiveState) -> Map<String, Value> {
    std::fs::read_to_string(&live.voice_studio_file)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn save(live: &LiveState, st: &Map<String, Value>) -> Result<(), ApiError> {
    let path = &live.voice_studio_file;
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(st).unwrap_or_default())
        .and_then(|_| std::fs::rename(&tmp, path))
        .map_err(|e| ApiError::bad(format!("Cannot keep the voice settings: {e}")))
}

/// The PipeWire id of a chain node by its name, from pw-dump.
async fn node(live: &LiveState, name: &str) -> Option<String> {
    let out = live.runner.run(&["pw-dump"]).await;
    let all: Value = serde_json::from_str(&out.stdout).ok()?;
    all.as_array()?
        .iter()
        .find(|o| o["info"]["props"]["node.name"] == name)
        .and_then(|o| o["id"].as_i64())
        .map(|i| i.to_string())
}

/// Sets controls on a chain node; false when the chain is not running (it runs while OBS is open).
async fn set_params(live: &LiveState, name: &str, params: &[(String, f64)]) -> bool {
    let Some(id) = node(live, name).await else {
        return false;
    };
    // {:?} keeps the decimal point: the chain's controls are floats
    let list: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("\"{k}\" {v:?}"))
        .collect();
    let props = format!("{{ params = [ {} ] }}", list.join(" "));
    live.runner
        .run(&["pw-cli", "set-param", &id, "Props", &props])
        .await
        .ok
}

async fn keyboard_on(live: &LiveState) -> Option<bool> {
    let r = live
        .obs
        .safe(
            "GetSourceFilter",
            json!({"sourceName": "Mic", "filterName": KEYBOARD}),
        )
        .await?;
    r["filterEnabled"].as_bool()
}

pub async fn view(live: &LiveState) -> Value {
    let st = load(live);
    let noise = st.get("enh").and_then(|e| e["ai"].as_f64()).unwrap_or(60.0);
    json!({
        "chain": node(live, "artlab_voice_in").await.is_some(),
        "preset": st.get("preset").cloned().unwrap_or(json!("clean")),
        "presets": PRESETS.iter().map(|p| p.0).collect::<Vec<_>>(),
        "noise": noise,
        "noise_steps": NOISE_STEPS.iter().map(|s| json!({"name": s.0, "db": s.1})).collect::<Vec<_>>(),
        "keyboard": keyboard_on(live).await,
        "sound": sound_of(st.get("enh")),
        "sounds": SOUND_STEPS.iter().map(|s| s.0).collect::<Vec<_>>(),
    })
}

pub async fn set(live: &LiveState, req: Set) -> Result<Value, ApiError> {
    let mut st = load(live);
    if let Some(name) = req.preset.as_deref() {
        let extra: &[(&str, f64)] = match PRESETS.iter().find(|p| p.0 == name) {
            Some(p) => p.1,
            None if name == "clean" => &[],
            None => return Err(ApiError::bad("No such voice effect.")),
        };
        let mut vals: Vec<(String, f64)> =
            NEUTRAL.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        for (k, v) in extra {
            if let Some(slot) = vals.iter_mut().find(|x| x.0 == *k) {
                slot.1 = *v;
            }
        }
        st.insert(
            "fx".into(),
            Value::Object(vals.iter().map(|(k, v)| (k.clone(), json!(v))).collect()),
        );
        st.insert("preset".into(), json!(name));
        set_params(live, "artlab_voice_fx_in", &vals).await;
        // an effect is meant to be heard: the stream takes the effect voice
        if name != "clean" && live.obs.up() {
            calls::set_mic(live, MicMode::Effect).await?;
            st.insert("use_fx".into(), json!(true));
        }
    }
    if let Some(db) = req.noise {
        if !(0.0..=100.0).contains(&db) {
            return Err(ApiError::bad("The noise filter goes from 0 to 100 dB."));
        }
        if let Some(e) = st.entry("enh").or_insert_with(|| json!({})).as_object_mut() {
            e.insert("ai".into(), json!(db));
        }
        set_params(live, "artlab_voice_in", &[(NOISE.to_string(), db)]).await;
    }
    if let Some(name) = req.sound.as_deref() {
        let (_, vals) = SOUND_STEPS
            .iter()
            .find(|s| s.0 == name)
            .ok_or_else(|| ApiError::bad("No such voice sound."))?;
        if let Some(e) = st.entry("enh").or_insert_with(|| json!({})).as_object_mut() {
            for ((k, _), v) in SOUND_KEYS.iter().zip(vals) {
                e.insert(k.to_string(), json!(v));
            }
        }
        let params: Vec<(String, f64)> = SOUND_KEYS
            .iter()
            .zip(vals)
            .map(|((_, p), v)| (p.to_string(), *v))
            .collect();
        set_params(live, "artlab_voice_in", &params).await;
    }
    if let Some(on) = req.keyboard {
        for mic in ["Mic", "Mic FX"] {
            live.obs
                .call(
                    "SetSourceFilterEnabled",
                    json!({"sourceName": mic, "filterName": KEYBOARD, "filterEnabled": on}),
                )
                .await
                .map_err(super::scenes::obs_err)?;
        }
    }
    if req.preset.is_some() || req.noise.is_some() || req.sound.is_some() {
        save(live, &st)?;
    }
    Ok(view(live).await)
}

/// The 16-bit samples of a WAV file (the data chunk, wherever it sits).
fn wav_samples(bytes: &[u8]) -> Option<Vec<i16>> {
    let at = bytes.windows(4).position(|w| w == b"data")? + 8;
    Some(
        bytes
            .get(at..)?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| i16::from_le_bytes(*c))
            .collect(),
    )
}

// ---- Dictation ------------------------------------------
// The words come from Hex (anomalyco/hex), a local speech to text tool on this PC: `hex dictation start` records,
// `hex dictation stop --print` gives the text instead of pasting it into the focused window.

/// Starts or stops a dictation; stopping returns the spoken words.
pub async fn dictate(live: &LiveState, action: &str) -> Result<Value, ApiError> {
    match action {
        "start" => {
            let up = live.runner.run(&["hex", "start"]).await;
            if !up.ok {
                return Err(ApiError::bad("Hex is not installed or did not start."));
            }
            // a freshly started Hex loads its speech model first: ask again for up to 12 s
            for _ in 0..16 {
                if live.runner.run(&["hex", "dictation", "start"]).await.ok {
                    return Ok(json!({"recording": true}));
                }
                tokio::time::sleep(std::time::Duration::from_millis(750)).await;
            }
            let _ = live.runner.run(&["hex", "quit"]).await;
            Err(ApiError::bad(
                "Dictation did not start. Hex may still be downloading its speech model.",
            ))
        }
        "stop" => {
            let out = live
                .runner
                .run(&["hex", "dictation", "stop", "--print"])
                .await;
            // exit 4 with no text means no speech was heard. Hex is closed again after each dictation: it holds about
            // 300 MB and a global shortcut key, and neither should stay while the user plays or streams.
            let _ = live.runner.run(&["hex", "quit"]).await;
            Ok(json!({"recording": false, "text": out.stdout.trim()}))
        }
        _ => Err(ApiError::bad("Start or stop.")),
    }
}

// ---- Mic check (the mic test "is perfect to go into artlab so that me and later other users have a
// proper set up to fix their mic professionally") -----------------------------------------------------------------

/// The six guided recordings, in the order to do them: key, then what the user does during the 8 s.
pub const CHECKS: [(&str, &str); 6] = [
    ("silence", "Stay quiet"),
    ("typing", "Type, do not talk"),
    ("noise", "Make room noise, do not talk"),
    ("talk", "Talk normally, with a few loud words"),
    ("talk_typing", "Talk and type"),
    ("talk_noise", "Talk over the room noise"),
];
const CHECK_SECS: &str = "8";

#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stats {
    /// 10th, 50th and 95th percentile of 50 ms windows, and the highest sample, dBFS.
    pub floor: f64,
    pub median: f64,
    pub loud: f64,
    pub peak: f64,
}

/// Levels of 48 kHz mono samples for the mic check; None under 1 s.
pub fn stats(samples: &[i16]) -> Option<Stats> {
    let mut db: Vec<f64> = samples
        .as_chunks::<2400>()
        .0
        .iter()
        .map(|w| {
            let rms = (w.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / w.len() as f64).sqrt();
            (20.0 * (rms / 32768.0).log10()).max(-120.0)
        })
        .collect();
    if db.len() < 20 {
        return None;
    }
    db.sort_by(|a, b| a.total_cmp(b));
    let at = |p: f64| db[((db.len() - 1) as f64 * p).round() as usize];
    let r = |v: f64| (v * 10.0).round() / 10.0;
    let top = samples
        .iter()
        .map(|&x| (x as f64).abs())
        .fold(1.0, f64::max);
    Some(Stats {
        floor: r(at(0.10)),
        median: r(at(0.50)),
        loud: r(at(0.95)),
        peak: r(20.0 * (top / 32768.0).log10()),
    })
}

/// Plain advice from the saved checks: the gain at the source, the room, the keyboard. Empty until "talk" is done.
pub fn advise(results: &Map<String, Value>) -> Vec<String> {
    let num = |test: &str, src: &str, k: &str| results.get(test)?.get(src)?.get(k)?.as_f64();
    let mut out = vec![];
    let Some(raw_peak) = num("talk", "raw", "peak") else {
        return vec![
            "Do the Talk check first. It shows whether the gain at the microphone is right.".into(),
        ];
    };
    out.push(if raw_peak > -3.0 {
        format!("The microphone signal is too loud. Loud words reach {raw_peak:.0} dB and will distort. Turn the gain knob on the audio interface down a little.")
    } else if raw_peak < -30.0 { // a dynamic mic may sit at -28 on purpose (mic session): fine range -26 to -12
        format!("The microphone signal is too quiet. Loud words only reach {raw_peak:.0} dB. Turn the gain knob on the audio interface up until they reach about -12. Making it louder in software also makes the room noise louder.")
    } else {
        format!("The gain is right. Loud words peak at {raw_peak:.0} dB.")
    });
    if let (Some(talk), Some(quiet)) = (
        num("talk", "clean", "loud"),
        num("silence", "clean", "loud"),
    ) {
        let d = talk - quiet;
        out.push(if quiet <= -100.0 {
            "Silence is clean. Nothing gets through while you are quiet.".to_string()
        } else if d >= 35.0 {
            format!("Silence is clean. The room is {d:.0} dB quieter than your voice.")
        } else {
            format!("The room is only {d:.0} dB quieter than your voice. Raise the noise filter one step, turn the speakers down or move closer to the microphone.")
        });
    }
    if let (Some(talk), Some(keys)) = (num("talk", "clean", "loud"), num("typing", "clean", "loud"))
    {
        let d = talk - keys;
        out.push(if d >= 20.0 {
            format!("Typing is {d:.0} dB quieter than your voice. That is fine.")
        } else {
            format!("Typing is only {d:.0} dB quieter than your voice. Turn on Keyboard cut or move the keyboard away from the microphone.")
        });
    }
    out
}

fn check_file(live: &LiveState) -> std::path::PathBuf {
    live.state_dir.join("voicetest").join("check.json")
}

/// The saved mic checks with the advice they give.
pub fn check_view(live: &LiveState) -> Value {
    let results: Map<String, Value> = std::fs::read_to_string(check_file(live))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let steps: Vec<Value> = CHECKS
        .iter()
        .map(|(k, d)| json!({"key": k, "do": d}))
        .collect();
    json!({"advice": advise(&results), "results": results, "steps": steps, "seconds": CHECK_SECS})
}

/// One guided recording: 8 s of the raw mic, the clean voice and the effect voice at once, measured and saved.
pub async fn check(live: &LiveState, label: &str) -> Result<Value, ApiError> {
    if !CHECKS.iter().any(|(k, _)| *k == label) {
        return Err(ApiError::bad("No such mic check."));
    }
    let dir = live.state_dir.join("voicetest");
    std::fs::create_dir_all(&dir)
        .map_err(|e| ApiError::bad(format!("Cannot keep the check: {e}")))?;
    let files: Vec<std::path::PathBuf> = ["check_raw.wav", "check_clean.wav", "check_effect.wav"]
        .iter()
        .map(|n| dir.join(n))
        .collect();
    for f in &files {
        let _ = std::fs::remove_file(f);
    }
    let names: Vec<String> = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    live.runner
        .run(&[
            "ffmpeg",
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "pulse",
            "-i",
            &live.raw_mic,
            "-f",
            "pulse",
            "-i",
            "artlab_voice",
            "-f",
            "pulse",
            "-i",
            "artlab_voice_fx",
            "-map",
            "0:a",
            "-af",
            "pan=mono|c0=c0",
            "-ar",
            "48000",
            "-t",
            CHECK_SECS,
            "-c:a",
            "pcm_s16le",
            &names[0],
            "-map",
            "1:a",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-t",
            CHECK_SECS,
            "-c:a",
            "pcm_s16le",
            &names[1],
            "-map",
            "2:a",
            "-ac",
            "1",
            "-ar",
            "48000",
            "-t",
            CHECK_SECS,
            "-c:a",
            "pcm_s16le",
            &names[2],
        ])
        .await;
    let level = |p: &std::path::Path| {
        std::fs::read(p)
            .ok()
            .and_then(|x| wav_samples(&x))
            .and_then(|x| stats(&x))
    };
    let (Some(raw), Some(clean), Some(effect)) =
        (level(&files[0]), level(&files[1]), level(&files[2]))
    else {
        return Err(ApiError::new(
            axum::http::StatusCode::BAD_GATEWAY,
            "The check recording did not work. The voice chain runs while OBS is open.",
        ));
    };
    // the three recordings of the newest check stay, so the user can hear them (`check_play`); the next check replaces them
    let mut results: Map<String, Value> = std::fs::read_to_string(check_file(live))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    results.insert(
        label.into(),
        json!({"raw": raw, "clean": clean, "effect": effect, "time": stamp}),
    );
    let _ = std::fs::write(
        check_file(live),
        serde_json::to_string_pretty(&results).unwrap_or_default(),
    );
    Ok(check_view(live))
}

/// Plays one recording of the newest mic check on the speaker only, never on the stream: the
/// speaker sink, not the default sink, which may be the stream.
pub async fn check_play(live: &LiveState, src: &str) -> Result<Value, ApiError> {
    let name = match src {
        "raw" => "check_raw.wav",
        "clean" => "check_clean.wav",
        "effect" => "check_effect.wav",
        _ => return Err(ApiError::bad("Hear the mic, the voice or the effect.")),
    };
    let file = live.state_dir.join("voicetest").join(name);
    if !file.exists() {
        return Err(ApiError::bad("Do a check first, then listen to it."));
    }
    if live.speaker.is_empty() || live.speaker == super::calls::STREAM_SINK {
        return Err(ApiError::bad(
            "No speaker is set that stays off the stream.",
        ));
    }
    let dev = format!("--device={}", live.speaker);
    let out = live
        .runner
        .run(&["paplay", &dev, &file.to_string_lossy()])
        .await;
    if out.ok {
        Ok(json!({"ok": true}))
    } else {
        Err(ApiError::bad("The speaker did not play it."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_check_levels_and_advice() {
        // 3 s of quiet hiss, then 1 s of a loud tone peaking at 16000 (about -6.2 dBFS)
        let mut s: Vec<i16> = (0..144_000)
            .map(|i| if i % 2 == 0 { 33 } else { -33 })
            .collect();
        s.extend((0..48_000).map(|i| ((i as f64 * 0.0577).sin() * 16000.0) as i16));
        let st = stats(&s).unwrap();
        assert!(
            (st.floor + 59.9).abs() < 0.5
                && (st.loud + 9.2).abs() < 0.5
                && (st.peak + 6.2).abs() < 0.2,
            "{st:?}"
        );
        assert!(st.floor <= st.median && st.median <= st.loud && st.loud <= st.peak);
        assert!(stats(&s[..24_000]).is_none());

        let lv = |loud: f64, peak: f64| json!({"floor": -80.0, "median": -70.0, "loud": loud, "peak": peak});
        let mut r = Map::new();
        assert!(advise(&r)[0].starts_with("Do the Talk check first"));
        r.insert(
            "talk".into(),
            json!({"raw": lv(-50.0, -36.0), "clean": lv(-20.0, -6.0), "effect": lv(-20.0, -6.0)}),
        );
        assert!(advise(&r)[0].starts_with("The microphone signal is too quiet"));
        r.insert(
            "talk".into(),
            json!({"raw": lv(-26.0, -12.0), "clean": lv(-20.0, -6.0), "effect": lv(-20.0, -6.0)}),
        );
        r.insert(
            "silence".into(),
            json!({"raw": lv(-80.0, -70.0), "clean": lv(-75.0, -60.0), "effect": lv(-75.0, -60.0)}),
        );
        r.insert(
            "typing".into(),
            json!({"raw": lv(-50.0, -40.0), "clean": lv(-30.0, -20.0), "effect": lv(-30.0, -20.0)}),
        );
        let a = advise(&r);
        assert!(a[0].starts_with("The gain is right"), "{a:?}");
        assert!(
            a[1].starts_with("Silence is clean") && a[2].starts_with("Typing is only 10 dB"),
            "{a:?}"
        );
    }

    #[test]
    fn samples_come_from_the_data_chunk() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        wav.extend([0u8; 16]);
        wav.extend(b"LIST\x04\0\0\0abcd");
        wav.extend(b"data\x04\0\0\0");
        wav.extend([0x01, 0x00, 0xff, 0xff]);
        assert_eq!(wav_samples(&wav), Some(vec![1, -1]));
    }
}
