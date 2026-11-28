//! The stream music against the fake OBS and a recording runner: no player, no pactl, no sound.

mod common;

use common::{room_with, FakeObs, Room};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::time::Duration;

const SPEAKER: &str = "alsa_output.usb-speaker-00.analog-stereo";
const SINKS: &str = include_str!("fixtures/pactl-short-sinks.txt");

struct Desk {
    room: Room,
    fake: FakeObs,
    state: tempfile::TempDir,
    _music: tempfile::TempDir,
}

/// A room with `files` in the music folder and OBS up (when `obs`).
async fn desk(files: &[&str], obs: bool) -> Desk {
    let music = tempfile::tempdir().unwrap();
    for f in files {
        std::fs::write(music.path().join(f), b"x").unwrap();
    }
    let state = tempfile::tempdir().unwrap();
    let fake = FakeObs::start(None).await;
    let (m, s) = (
        music.path().to_string_lossy().into_owned(),
        state.path().to_string_lossy().into_owned(),
    );
    let room = room_with(&fake.addr, true, false, |c| {
        c.live.music_dir = m;
        c.live.state_dir = s;
    })
    .await;
    room.runner.track_ms.store(0, Ordering::SeqCst);
    room.say("pactl list short sinks", SINKS);
    if obs {
        fake.answer("GetSceneItemList", json!({"sceneItems": []}));
        fake.answer("CreateInput", json!({"sceneItemId": 9}));
        fake.answer("SetInputVolume", json!({}));
        room.alive.store(true, Ordering::SeqCst);
        room.wait_status("running").await;
        fake.requests.lock().unwrap().clear();
    }
    Desk {
        room,
        fake,
        state,
        _music: music,
    }
}

async fn patch(r: &Room, body: Value) -> (u16, Value) {
    let x = r
        .http
        .patch(format!("{}/api/live/music", r.base))
        .json(&body)
        .send()
        .await
        .unwrap();
    (x.status().as_u16(), x.json().await.unwrap_or(Value::Null))
}

fn plays(r: &Room) -> Vec<String> {
    r.runner
        .calls()
        .into_iter()
        .filter(|c| c[0] == "pw-play")
        .map(|c| c.join(" "))
        .collect()
}

/// The OBS connect loop asks `pgrep` on its own.
fn no_pgrep(r: &Room) -> Vec<Vec<String>> {
    r.runner
        .calls()
        .into_iter()
        .filter(|c| c[0] != "pgrep")
        .collect()
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..100 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("never: {what}");
}

#[tokio::test]
async fn on_plays_into_the_music_sink_and_off_leaves_no_player() {
    let d = desk(&["a.mp3", "b.flac", "notes.txt"], true).await;
    // no music sink yet: it is made
    let no_sink: String = SINKS
        .lines()
        .filter(|l| !l.contains("stream_break"))
        .map(|l| format!("{l}\n"))
        .collect();
    d.room.say("pactl list short sinks", &no_sink);
    let (code, body) = patch(&d.room, json!({"on": true})).await;
    assert_eq!((code, &body["on"]), (200, &json!(true)));
    until("a player", || plays(&d.room).len() == 1).await;
    let calls = no_pgrep(&d.room);
    // leftovers killed first, the null sink made (the fixtures have none), then ffmpeg | pw-play
    assert_eq!(calls[0][0], "pkill");
    assert!(calls
        .iter()
        .any(|c| c.contains(&"sink_name=stream_break".to_string())));
    let dec = calls.iter().find(|c| c[0] == "ffmpeg").unwrap();
    assert!(dec.iter().any(|a| a.starts_with("loudnorm=I=-16")));
    assert_eq!(
        plays(&d.room),
        ["pw-play --media-role Production -P { state.restore-props = false } --volume 1.0 --target stream_break -"]
    );
    let status = d.room.status().await;
    assert_eq!(status["music"]["on"], true);
    assert!(["a", "b"].contains(&status["music"]["now"].as_str().unwrap()));

    // OBS got its input once, then the volume
    let mine: Vec<_> = d
        .fake
        .kinds()
        .into_iter()
        .filter(|k| ["GetSceneItemList", "CreateInput", "SetInputVolume"].contains(&k.as_str()))
        .collect();
    assert_eq!(mine, ["GetSceneItemList", "CreateInput", "SetInputVolume"]);
    let input = &d.fake.of("CreateInput")[0]["requestData"];
    assert_eq!(input["inputKind"], "pulse_output_capture");
    assert_eq!(input["inputSettings"]["device_id"], "stream_break.monitor");

    d.room.runner.calls.lock().unwrap().clear();
    patch(&d.room, json!({"on": false})).await;
    assert_eq!(no_pgrep(&d.room)[0][0], "pkill");
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(plays(&d.room).is_empty(), "no player after off");
    assert_eq!(d.room.status().await["music"]["now"], "");
}

#[tokio::test]
async fn next_starts_another_file_and_a_second_on_changes_nothing() {
    let d = desk(&["a.mp3", "b.mp3"], false).await;
    patch(&d.room, json!({"on": true})).await;
    until("first", || plays(&d.room).len() == 1).await;
    // on again while playing: no second player
    patch(&d.room, json!({"on": true})).await;
    let first = d.room.status().await["music"]["now"].clone();
    let n = d
        .room
        .http
        .post(format!("{}/api/live/music/next", d.room.base))
        .send()
        .await
        .unwrap();
    assert_eq!(n.status(), 200);
    until("second", || plays(&d.room).len() == 2).await;
    let second = d.room.status().await["music"]["now"].clone();
    assert_ne!(first, second, "a folder of two files plays the other one");
    patch(&d.room, json!({"on": false})).await;
    // next while off is a plain refusal
    let n = d
        .room
        .http
        .post(format!("{}/api/live/music/next", d.room.base))
        .send()
        .await
        .unwrap();
    assert_eq!(n.status(), 400);
}

#[tokio::test]
async fn an_empty_folder_says_so_and_keeps_music_off() {
    let d = desk(&[], false).await;
    let (code, body) = patch(&d.room, json!({"on": true})).await;
    assert_eq!(code, 400);
    assert!(body["error"]
        .as_str()
        .unwrap()
        .starts_with("There is no music in"));
    assert_eq!(d.room.status().await["music"]["on"], false);
    assert!(d.room.runner.calls().iter().all(|c| c[0] != "pw-play"));
}

#[tokio::test]
async fn volume_is_one_obs_call_and_stays_in_range() {
    let d = desk(&["a.mp3"], true).await;
    patch(&d.room, json!({"on": true})).await;
    until("input", || d.fake.of("SetInputVolume").len() == 1).await;
    assert_eq!(
        d.fake.of("SetInputVolume")[0]["requestData"]["inputVolumeDb"],
        -8.0
    );

    // OBS now lists the input
    d.fake.answer(
        "GetSceneItemList",
        json!({"sceneItems": [{"sourceName": "Break music"}]}),
    );
    let (code, body) = patch(&d.room, json!({"stream_db": -12.5})).await;
    assert_eq!((code, &body["stream_db"]), (200, &json!(-12.5)));
    let vols = d.fake.of("SetInputVolume");
    assert_eq!(vols.len(), 2);
    assert_eq!(vols[1]["requestData"]["inputName"], "Break music");
    assert_eq!(vols[1]["requestData"]["inputVolumeDb"], -12.5);
    // the same input is never made twice
    assert_eq!(d.fake.of("CreateInput").len(), 1);

    let (_, body) = patch(&d.room, json!({"stream_db": -99})).await;
    assert_eq!(body["stream_db"], -30.0);
    let (_, body) = patch(&d.room, json!({"stream_db": 6})).await;
    assert_eq!(body["stream_db"], 0.0);
    // the player was not touched by volume changes
    assert_eq!(plays(&d.room).len(), 1);
    patch(&d.room, json!({"on": false})).await;
}

#[tokio::test]
async fn also_on_my_pc_is_one_loopback_to_the_speaker_never_the_stream() {
    let d = desk(&["a.mp3"], false).await;
    let (code, body) = patch(&d.room, json!({"pc": true})).await;
    assert_eq!((code, &body["pc"]), (200, &json!(true)));
    let loads: Vec<_> = d
        .room
        .runner
        .calls()
        .into_iter()
        .filter(|c| c.get(2).map(String::as_str) == Some("module-loopback"))
        .collect();
    assert_eq!(loads.len(), 1);
    let l = loads[0].join(" ");
    assert!(l.contains("source=stream_break.monitor"));
    assert!(l.contains(&format!("sink={SPEAKER}")));
    assert!(l.contains("sink_dont_move=true") && l.contains("source_dont_move=true"));
    assert!(!l.contains("stream_desktop"));

    // off unloads the loopback of the music sink and no other
    d.room.say(
        "pactl list short modules",
        "7\tmodule-loopback\tsource=stream_break.monitor sink=x\n8\tmodule-loopback\tsource=other.monitor sink=y\n",
    );
    d.room.runner.calls.lock().unwrap().clear();
    patch(&d.room, json!({"pc": false})).await;
    let unloads: Vec<_> = d
        .room
        .runner
        .calls()
        .into_iter()
        .filter(|c| c.get(1).map(String::as_str) == Some("unload-module"))
        .collect();
    assert_eq!(unloads, [["pactl", "unload-module", "7"]]);
}

#[tokio::test]
async fn pc_is_refused_when_the_speaker_is_missing() {
    let d = desk(&["a.mp3"], false).await;
    d.room
        .say("pactl list short sinks", "61\tstream_desktop\tx\n");
    let (code, _) = patch(&d.room, json!({"pc": true})).await;
    assert_eq!(code, 400);
    assert_eq!(d.room.status().await["music"]["pc"], false);
}

#[tokio::test]
async fn settings_are_kept_in_music_json() {
    let d = desk(&["a.mp3"], false).await;
    patch(&d.room, json!({"stream_db": -15, "pc": false})).await;
    let t = std::fs::read_to_string(d.state.path().join("music.json")).unwrap();
    let v: Value = serde_json::from_str(&t).unwrap();
    assert_eq!(
        v,
        json!({"on": false, "stream_db": -15.0, "pc": false, "shuffle": true})
    );
    let g: Value = d
        .room
        .http
        .get(format!("{}/api/live/music", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(g["files"], json!(["a"]));
}
