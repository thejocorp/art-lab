//! AI and BREAK: the buttons switch the OBS pictures, BREAK centres its card and brings the music, new words
//! redraw the picture OBS shows. Against the fake OBS and a recording runner.

mod common;

use common::{room_with, FakeObs, Room};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

const SINKS: &str = include_str!("fixtures/pactl-short-sinks.txt");

struct Desk {
    room: Room,
    fake: FakeObs,
    state: tempfile::TempDir,
    _music: tempfile::TempDir,
}

async fn desk() -> Desk {
    let music = tempfile::tempdir().unwrap();
    std::fs::write(music.path().join("a.mp3"), b"x").unwrap();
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
    fake.answer(
        "GetSceneItemList:Stream",
        json!({"sceneItems": [
            {"sourceName": "Game Screen", "sceneItemId": 1, "sceneItemEnabled": true},
            {"sourceName": "Break black", "sceneItemId": 2, "sceneItemEnabled": false},
            {"sourceName": "OV Be right back", "sceneItemId": 4, "sceneItemEnabled": false},
            {"sourceName": "OV AI Workshop", "sceneItemId": 6, "sceneItemEnabled": true}]}),
    );
    for k in [
        "SetSceneItemEnabled",
        "SetSceneItemTransform",
        "SetInputVolume",
    ] {
        fake.answer(k, json!({}));
    }
    fake.answer("CreateInput", json!({"sceneItemId": 9}));
    fake.answer(
        "GetSceneItemTransform",
        json!({"sceneItemTransform": {"width": 1180.0, "height": 250.0}}),
    );
    fake.answer(
        "GetVideoSettings",
        json!({"baseWidth": 2560, "baseHeight": 1440}),
    );
    fake.answer(
        "GetInputSettings:OV AI Workshop",
        json!({"inputSettings": {"file": "/pics/ai-workshop-header.png"}}),
    );
    room.alive.store(true, Ordering::SeqCst);
    room.wait_status("running").await;
    fake.requests.lock().unwrap().clear();
    Desk {
        room,
        fake,
        state,
        _music: music,
    }
}

fn enabled(fake: &FakeObs) -> Vec<(i64, bool)> {
    fake.of("SetSceneItemEnabled")
        .iter()
        .map(|r| {
            let d = &r["requestData"];
            (
                d["sceneItemId"].as_i64().unwrap(),
                d["sceneItemEnabled"] == true,
            )
        })
        .collect()
}

async fn music_on(r: &Room) -> bool {
    r.status().await["music"]["on"] == true
}

#[tokio::test]
async fn ai_switches_its_card_and_the_page_sees_the_words() {
    let d = desk().await;
    let got: Value = d
        .room
        .http
        .get(format!("{}/api/live/banners", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    // the fake OBS gives every item a 1180 x 250 picture at the top left, no bounds box
    let area = json!({"x": 0.0, "y": 0.0, "w": 1180.0 / 2560.0, "h": 250.0 / 1440.0});
    assert_eq!(
        got,
        json!({"ai": true, "break": false, "words": {"ai": "AI WORKSHOP", "break": "BREAK"},
               "areas": {"ai": area, "break": area}})
    );
    let (code, _) = d
        .room
        .post("/api/live/banner", json!({"which": "ai", "on": false}))
        .await;
    assert_eq!(code, 200);
    assert_eq!(enabled(&d.fake), [(6, false)]);
}

#[tokio::test]
async fn new_words_redraw_the_picture_obs_shows() {
    let d = desk().await;
    d.room.say("python3", "ok /pics/ai-workshop-header.png\n");
    let (code, body) = d
        .room
        .post(
            "/api/live/banner",
            json!({"which": "ai", "text": "  building   live "}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["words"]["ai"], "BUILDING LIVE");
    let maker = d.state.path().join("banner_card.py");
    let draws: Vec<_> = d
        .room
        .runner
        .calls()
        .into_iter()
        .filter(|c| c[0] == "python3")
        .collect();
    assert_eq!(
        draws,
        [vec![
            "python3".to_string(),
            maker.to_string_lossy().into_owned(),
            "/pics/ai-workshop-header.png".into(),
            "BUILDING LIVE".into(),
            "ai".into()
        ]]
    );
    assert!(std::fs::read_to_string(&maker)
        .unwrap()
        .contains("os.replace(tmp, out)"));
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(d.state.path().join("banners.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["ai"], "BUILDING LIVE");

    // words the card cannot show are refused before anything runs
    for bad in ["", "a/b", "THIS IS FAR TOO LONG FOR ONE CARD"] {
        let (code, _) = d
            .room
            .post("/api/live/banner", json!({"which": "ai", "text": bad}))
            .await;
        assert_eq!(code, 400, "{bad}");
    }
    let draws = d
        .room
        .runner
        .calls()
        .iter()
        .filter(|c| c[0] == "python3")
        .count();
    assert_eq!(draws, 1);
    let (code, _) = d
        .room
        .post("/api/live/banner", json!({"which": "intro", "on": true}))
        .await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn break_covers_the_stream_centres_its_card_and_brings_the_music() {
    let d = desk().await;
    let (code, body) = d
        .room
        .post("/api/live/banner", json!({"which": "break", "on": true}))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(enabled(&d.fake), [(2, true), (4, true)]);
    let t = &d.fake.of("SetSceneItemTransform")[0]["requestData"];
    assert_eq!(t["sceneItemId"], 4);
    assert_eq!(
        t["sceneItemTransform"],
        json!({"positionX": 0, "positionY": 0, "alignment": 5, "boundsType": "OBS_BOUNDS_SCALE_INNER",
               "boundsAlignment": 0, "boundsWidth": 2560, "boundsHeight": 1440})
    );
    assert!(music_on(&d.room).await);

    // the end of the break hides both and stops the music the break started
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": false}))
        .await;
    assert_eq!(enabled(&d.fake), [(2, false), (4, false)]);
    assert!(!music_on(&d.room).await);
}

#[tokio::test]
async fn music_user_had_on_stays_on_after_the_break() {
    let d = desk().await;
    let r = d
        .room
        .http
        .patch(format!("{}/api/live/music", d.room.base))
        .json(&json!({"on": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": true}))
        .await;
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": false}))
        .await;
    assert!(music_on(&d.room).await);
    d.room
        .http
        .patch(format!("{}/api/live/music", d.room.base))
        .json(&json!({"on": false}))
        .send()
        .await
        .unwrap();
}

#[tokio::test]
async fn user_drags_a_card_and_the_break_keeps_its_place() {
    let d = desk().await;
    let (code, body) = d
        .room
        .post(
            "/api/live/banner",
            json!({"which": "ai", "area": {"x": 0.9, "y": 0.5, "w": 0.25, "h": 0.1}}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    // pushed back inside the canvas, a box from the top left in canvas pixels
    let t = &d.fake.of("SetSceneItemTransform")[0]["requestData"];
    assert_eq!(t["sceneItemId"], 6);
    assert_eq!(
        t["sceneItemTransform"],
        json!({"positionX": 1920, "positionY": 720, "alignment": 5, "boundsType": "OBS_BOUNDS_SCALE_INNER",
               "boundsAlignment": 0, "boundsWidth": 640, "boundsHeight": 144})
    );
    assert!(enabled(&d.fake).is_empty()); // moving never switches a card on or off

    let area = json!({"x": 0.25, "y": 0.6, "w": 0.5, "h": 0.2});
    d.room
        .post("/api/live/banner", json!({"which": "break", "area": area}))
        .await;
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": true}))
        .await;
    let t = &d.fake.of("SetSceneItemTransform")[0]["requestData"];
    assert_eq!(t["sceneItemId"], 4);
    assert_eq!(
        (
            &t["sceneItemTransform"]["positionX"],
            &t["sceneItemTransform"]["boundsWidth"]
        ),
        (&json!(640), &json!(1280))
    );
    let saved: Value = serde_json::from_str(
        &std::fs::read_to_string(d.state.path().join("banners.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(saved["break_area"], area);
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": false}))
        .await;
}

#[tokio::test]
async fn the_break_mutes_mic_and_game_and_brings_back_only_what_was_on() {
    let d = desk().await;
    // the plain voice on air (Mic on, Mic FX off); the fake OBS keeps mute states, Desktop sound starts on
    let (code, body) = d
        .room
        .post("/api/live/mic", json!({"mode": "normal"}))
        .await;
    assert_eq!(code, 200, "{body}");
    d.fake.requests.lock().unwrap().clear();
    let mutes = |f: &FakeObs| -> Vec<(String, bool)> {
        f.of("SetInputMute")
            .iter()
            .map(|r| {
                (
                    r["requestData"]["inputName"].as_str().unwrap().into(),
                    r["requestData"]["inputMuted"] == true,
                )
            })
            .collect()
    };
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": true}))
        .await;
    assert_eq!(
        mutes(&d.fake),
        [("Mic".into(), true), ("Desktop sound".into(), true)]
    );
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": false}))
        .await;
    assert_eq!(
        mutes(&d.fake),
        [("Mic".into(), false), ("Desktop sound".into(), false)]
    );
    // a second end of break turns nothing on
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/banner", json!({"which": "break", "on": false}))
        .await;
    assert!(mutes(&d.fake).is_empty());
}
