//! The Reel Builder: only a video under the recordings folder, one build at a time, never while OBS streams.

mod common;

use common::{room_with, FakeObs};
use serde_json::json;
use std::sync::atomic::Ordering;

fn recordings() -> String {
    let d = tempfile::tempdir().unwrap().keep();
    std::fs::create_dir_all(d.join("OBS")).unwrap();
    std::fs::write(d.join("OBS/talk.mkv"), b"mkv").unwrap();
    std::fs::write(d.join("OBS/notes.txt"), b"txt").unwrap();
    d.to_string_lossy().into_owned()
}

#[tokio::test]
async fn builds_one_reel_from_a_recording_in_a_capped_unit() {
    let rec = recordings();
    let state = tempfile::tempdir().unwrap().keep();
    let sd = state.to_string_lossy().into_owned();
    let r = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.recordings_dir = rec;
        c.live.state_dir = sd;
    })
    .await;
    let body =
        |path: &str| json!({"path": path, "start": 60.0, "end": 90.0, "title": "Boss fight"});
    for bad in [
        "OBS/notes.txt",
        "../OBS/talk.mkv",
        "OBS/missing.mkv",
        "/etc/passwd",
    ] {
        let (code, v) = r.post("/api/live/reel", body(bad)).await;
        assert_eq!(
            (code, v["error"].as_str()),
            (400, Some("Pick one of your recordings.")),
            "{bad}"
        );
    }
    let (code, _) = r
        .post(
            "/api/live/reel",
            json!({"path": "OBS/talk.mkv", "start": 60.0, "end": 400.0, "title": "Too long"}),
        )
        .await;
    assert_eq!(code, 400);
    for bad in ["top", "", "left;rm", "WHOLE"] {
        let (code, v) = r.post("/api/live/reel", json!({"path": "OBS/talk.mkv", "start": 60.0, "end": 90.0, "title": "Boss fight", "picture": bad})).await;
        assert_eq!(
            (code, v["error"].as_str()),
            (
                400,
                Some("Pick the whole picture, the left half, the right half or the middle.")
            ),
            "{bad}"
        );
    }
    assert!(
        !r.runner
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c[0] == "systemd-run"),
        "nothing runs for a refused build"
    );

    r.say("systemd-run", "");
    let (code, v) = r.post("/api/live/reel", body("OBS/talk.mkv")).await;
    assert_eq!(code, 200, "{v}");
    let calls = r.runner.calls.lock().unwrap().clone();
    let run = calls
        .iter()
        .find(|c| c[0] == "systemd-run")
        .expect("a unit was started");
    for want in [
        "artlab-reel",
        "MemoryMax=4G",
        "RuntimeMaxSec=1200",
        "60.00",
        "90.00",
        "Boss fight",
    ] {
        assert!(run.iter().any(|a| a == want), "{want} in {run:?}");
    }
    assert_eq!(
        run.last().map(String::as_str),
        Some("whole"),
        "no picture given means the whole picture"
    );
    let (code, v) = r.post("/api/live/reel", json!({"path": "OBS/talk.mkv", "start": 60.0, "end": 90.0, "title": "Boss fight", "picture": "middle"})).await;
    assert_eq!(code, 200, "{v}");
    let last = r
        .runner
        .calls
        .lock()
        .unwrap()
        .iter()
        .rev()
        .find(|c| c[0] == "systemd-run")
        .cloned()
        .unwrap();
    assert_eq!(last.last().map(String::as_str), Some("middle"));
    assert!(run.iter().any(|a| a.ends_with("/OBS/talk.mkv")));
    assert!(std::fs::read_to_string(state.join("reel_quick.py"))
        .unwrap()
        .contains("faster_whisper"));
    let view = reqwest::get(format!("{}/api/live/reel", r.base))
        .await
        .unwrap()
        .json::<serde_json::Value>()
        .await
        .unwrap();
    assert_eq!(view["build"]["step"], "Starting");
    assert_eq!(view["running"], false);

    // a build is running: the next one waits
    r.say("systemctl --user is-active", "");
    let (code, v) = r.post("/api/live/reel", body("OBS/talk.mkv")).await;
    assert_eq!(
        (code, v["error"].as_str()),
        (400, Some("A reel is being built. Wait until it is done."))
    );
}

#[tokio::test]
async fn no_reel_while_obs_streams() {
    let fake = FakeObs::start(None).await;
    fake.answer(
        "GetStreamStatus",
        json!({"outputActive": true, "outputTimecode": "00:10:00.000"}),
    );
    let rec = recordings();
    let r = room_with(&fake.addr, true, false, move |c| {
        c.live.recordings_dir = rec
    })
    .await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    r.say("systemd-run", "");
    let (code, v) = r
        .post(
            "/api/live/reel",
            json!({"path": "OBS/talk.mkv", "start": 0, "end": 30, "title": "Live"}),
        )
        .await;
    assert_eq!(
        (code, v["error"].as_str()),
        (
            400,
            Some("OBS is streaming or recording. Build the reel after that.")
        )
    );
    assert!(!r
        .runner
        .calls
        .lock()
        .unwrap()
        .iter()
        .any(|c| c[0] == "systemd-run"));
}
