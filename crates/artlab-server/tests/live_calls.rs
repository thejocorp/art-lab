//! Mic, calls and private talk against the fake OBS and a scripted pactl.

mod common;

use artlab_server::live::audio::MicMuter;
use common::{room, FakeObs, Room};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::time::Duration;

const SINKS: &str = include_str!("fixtures/pactl-short-sinks.txt");
const INPUTS: &str = include_str!("fixtures/pactl-sink-inputs.txt");
const SPEAKER: &str = "alsa_output.usb-speaker-00.analog-stereo";

/// OBS up, Mic open and Mic FX shut (normal), pactl showing the fixtures.
async fn desk() -> (FakeObs, Room) {
    let fake = FakeObs::start(None).await;
    fake.mutes.lock().unwrap().insert("Mic FX".into(), true);
    let r = room(&fake.addr, true, false).await;
    r.say("pactl list short sinks", SINKS);
    r.say("pactl list sink-inputs", INPUTS);
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    (fake, r)
}

fn moves(r: &Room) -> Vec<Vec<String>> {
    r.runner
        .calls()
        .into_iter()
        .filter(|c| c.get(1).map(String::as_str) == Some("move-sink-input"))
        .collect()
}

fn mic(fake: &FakeObs) -> (bool, bool) {
    let m = fake.mutes.lock().unwrap();
    (
        m.get("Mic").copied().unwrap_or(false),
        m.get("Mic FX").copied().unwrap_or(false),
    )
}

/// What the fixtures look like after pactl moved Discord to stream_desktop.
fn discord_on_stream() -> String {
    INPUTS.replacen("\tSink: 3\n", "\tSink: 61\n", 1)
}

#[tokio::test]
async fn discord_goes_to_the_stream_only_when_sharing_and_not_private() {
    let (_fake, r) = desk().await;
    assert_eq!(
        r.status().await["calls"],
        json!({"on_stream": false, "private": false, "apps": []})
    );

    // default: off stream. Discord is on the speaker, ZapZap (on stream_desktop) moves to the speaker
    let (code, body) = r.post("/api/live/calls", json!({"on_stream": false})).await;
    assert_eq!(code, 200);
    assert_eq!(
        body["calls"],
        json!({"on_stream": false, "private": false, "apps": ["Discord", "ZapZap"]})
    );
    assert_eq!(moves(&r), [["pactl", "move-sink-input", "107", SPEAKER]]);

    // sharing: Discord (86) moves to stream_desktop, ZapZap is there already; the game (115) and music (131) never move
    r.runner.calls.lock().unwrap().clear();
    let (_, body) = r.post("/api/live/calls", json!({"on_stream": true})).await;
    assert_eq!(body["calls"]["on_stream"], true);
    assert_eq!(
        moves(&r),
        [["pactl", "move-sink-input", "86", "stream_desktop"]]
    );

    // once it sits there, nothing moves again
    r.say("pactl list sink-inputs", &discord_on_stream());
    r.runner.calls.lock().unwrap().clear();
    r.post("/api/live/calls", json!({"on_stream": true})).await;
    assert!(moves(&r).is_empty());
}

#[tokio::test]
async fn without_the_stream_sink_callers_stay_on_the_speaker() {
    let (_fake, r) = desk().await;
    // OBS closed: stream_desktop is gone
    let no_obs: String = SINKS
        .lines()
        .filter(|l| !l.contains("stream_desktop"))
        .map(|l| format!("{l}\n"))
        .collect();
    r.say("pactl list short sinks", &no_obs);
    r.post("/api/live/calls", json!({"on_stream": true})).await;
    // ZapZap sat on sink 61, which is gone from the list: it goes to the speaker; Discord stays
    assert_eq!(moves(&r), [["pactl", "move-sink-input", "107", SPEAKER]]);
    // not even the speaker listed: nothing to do
    r.say("pactl list short sinks", "");
    r.runner.calls.lock().unwrap().clear();
    r.post("/api/live/calls", json!({"on_stream": true})).await;
    assert!(moves(&r).is_empty());
}

#[tokio::test]
async fn private_talk_mutes_keeps_callers_off_and_gives_the_mic_back() {
    let (fake, r) = desk().await;
    r.say("pactl list sink-inputs", &discord_on_stream());
    r.post("/api/live/calls", json!({"on_stream": true})).await;
    assert_eq!(r.status().await["mic"], "normal");
    r.runner.calls.lock().unwrap().clear();

    let (code, body) = r.post("/api/live/calls/private", json!({"on": true})).await;
    assert_eq!(code, 200);
    assert_eq!(body["calls"]["private"], true);
    assert_eq!(mic(&fake), (true, true));
    assert_eq!(r.status().await["mic"], "muted");
    // every caller leaves the stream while private: Discord (86) and ZapZap (107)
    assert_eq!(
        moves(&r),
        [
            ["pactl", "move-sink-input", "86", SPEAKER],
            ["pactl", "move-sink-input", "107", SPEAKER]
        ]
    );

    // the mic comes back as it was (normal) and callers return
    r.say("pactl list sink-inputs", INPUTS);
    r.runner.calls.lock().unwrap().clear();
    let (_, body) = r
        .post("/api/live/calls/private", json!({"on": false}))
        .await;
    assert_eq!(body["calls"]["private"], false);
    assert_eq!(mic(&fake), (false, true));
    assert_eq!(
        moves(&r),
        [["pactl", "move-sink-input", "86", "stream_desktop"]]
    );
}

#[tokio::test]
async fn private_talk_brings_back_effect_and_leaves_a_muted_mic_muted() {
    let (fake, r) = desk().await;
    r.post("/api/live/mic", json!({"mode": "effect"})).await;
    assert_eq!(mic(&fake), (true, false));
    r.post("/api/live/calls/private", json!({"on": true})).await;
    r.post("/api/live/calls/private", json!({"on": true})).await; // twice must not forget the first mode
    assert_eq!(mic(&fake), (true, true));
    r.post("/api/live/calls/private", json!({"on": false}))
        .await;
    assert_eq!(mic(&fake), (true, false)); // effect again

    r.post("/api/live/mic", json!({"mode": "mute"})).await;
    r.post("/api/live/calls/private", json!({"on": true})).await;
    r.post("/api/live/calls/private", json!({"on": false}))
        .await;
    assert_eq!(mic(&fake), (true, true)); // was muted, stays muted
    assert_eq!(r.status().await["mic"], "muted");
}

#[tokio::test]
async fn a_hand_mic_change_ends_the_private_talk() {
    let (fake, r) = desk().await;
    r.post("/api/live/calls", json!({"on_stream": true})).await;
    r.post("/api/live/calls/private", json!({"on": true})).await;
    assert_eq!(r.status().await["calls"]["private"], true);
    r.runner.calls.lock().unwrap().clear();

    let (code, _) = r.post("/api/live/mic", json!({"mode": "normal"})).await;
    assert_eq!(code, 200);
    assert_eq!(mic(&fake), (false, true));
    assert_eq!(r.status().await["calls"]["private"], false);
    // callers are routed again at once (Discord back to stream_desktop)
    assert_eq!(
        moves(&r),
        [["pactl", "move-sink-input", "86", "stream_desktop"]]
    );
    // turning private off now does not touch the mic the user picked
    r.post("/api/live/calls/private", json!({"on": false}))
        .await;
    assert_eq!(mic(&fake), (false, true));
}

#[tokio::test]
async fn mic_refuses_unknown_modes_and_a_closed_obs() {
    let (fake, r) = desk().await;
    assert_eq!(
        r.post("/api/live/mic", json!({"mode": "loud"})).await.0,
        400
    );
    assert_eq!(mic(&fake), (false, true));
    let closed = room("127.0.0.1:1", true, false).await;
    let (code, body) = closed.post("/api/live/mic", json!({"mode": "mute"})).await;
    assert_eq!(
        (code, body["error"].as_str()),
        (409, Some("OBS is not open. Start OBS first."))
    );
}

#[tokio::test]
async fn mic_guard_saves_once_and_restores_after_the_last_guard() {
    let fake = FakeObs::start(None).await;
    fake.mutes.lock().unwrap().insert("Mic FX".into(), true); // normal: Mic open, FX shut
    let r = room(&fake.addr, true, false).await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    let muter = MicMuter::new(r.live.obs.clone());

    let a = muter.acquire().await;
    let b = muter.acquire().await; // a second speech while the first plays
    assert_eq!(mic(&fake), (true, true));
    drop(a);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(mic(&fake), (true, true), "one guard is still alive");
    drop(b);
    for _ in 0..50 {
        if mic(&fake) == (false, true) {
            // the saved state came back, not "unmuted": FX stays shut
            let sets: Vec<Value> = fake.of("SetInputMute");
            assert_eq!(
                sets.len(),
                4,
                "2 to mute, 2 to restore, saved once: {sets:?}"
            );
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the mics were never given back: {:?}", mic(&fake));
}
