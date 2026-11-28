//! The stream layout: the game fitted to its rect, strips with window pieces, hide/show, drags. Against the fake OBS.

mod common;

use common::{room_with, FakeObs, Room};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

struct Desk {
    room: Room,
    fake: FakeObs,
    state: tempfile::TempDir,
}

fn items(with_piece: bool) -> Value {
    let mut v = vec![
        json!({"sourceName": "Game Screen", "sceneItemId": 1, "sceneItemIndex": 0, "sceneItemEnabled": true}),
        json!({"sourceName": "Game Capture", "sceneItemId": 3, "sceneItemIndex": 1, "sceneItemEnabled": false}),
        json!({"sourceName": "OV Be right back", "sceneItemId": 4, "sceneItemIndex": 3, "sceneItemEnabled": false}),
        json!({"sourceName": "OV AI Workshop", "sceneItemId": 6, "sceneItemIndex": 4, "sceneItemEnabled": true}),
    ];
    if with_piece {
        v.insert(2, json!({"sourceName": "AL Konsole", "inputKind": "xcomposite_input", "sceneItemId": 9, "sceneItemIndex": 2, "sceneItemEnabled": true}));
    }
    json!({ "sceneItems": v })
}

async fn desk() -> Desk {
    let fake = FakeObs::start(None).await;
    let state = tempfile::tempdir().unwrap();
    let s = state.path().to_string_lossy().into_owned();
    let room = room_with(&fake.addr, true, false, |c| c.live.state_dir = s).await;
    fake.answer("GetSceneItemList:Stream", items(false));
    fake.answer("GetSceneItemIndex", json!({"sceneItemIndex": 2})); // a piece's index is asked fresh, not taken from an old list
    for k in [
        "SetSceneItemEnabled",
        "SetSceneItemTransform",
        "SetSceneItemIndex",
        "RemoveInput",
        "SetInputSettings",
    ] {
        fake.answer(k, json!({}));
    }
    fake.answer("CreateInput", json!({"sceneItemId": 9}));
    fake.answer(
        "GetVideoSettings",
        json!({"baseWidth": 2560, "baseHeight": 1440}),
    );
    fake.answer(
        "GetInputPropertiesListPropertyItems",
        json!({"propertyItems": [
            {"itemName": "DP-6 (3440x1440 @ 0,0)", "itemValue": 0},
            {"itemName": "DP-1-4 (2560x1440 @ 3440,0)", "itemValue": 1}]}),
    );
    // Konsole sits on the second screen
    room.say(
        "wmctrl -lx",
        "0x04a00007  0 konsole.konsole  host    user@host: ~\n",
    );
    room.say(
        "wmctrl -lGx",
        "0x04a00007  0 3500 20 800 600 konsole.konsole  host    user@host: ~\n",
    );
    room.alive.store(true, Ordering::SeqCst);
    room.wait_status("running").await;
    fake.requests.lock().unwrap().clear();
    Desk { room, fake, state }
}

fn transforms(fake: &FakeObs) -> Vec<(i64, Value)> {
    fake.of("SetSceneItemTransform")
        .iter()
        .map(|r| {
            (
                r["requestData"]["sceneItemId"].as_i64().unwrap(),
                r["requestData"]["sceneItemTransform"].clone(),
            )
        })
        .collect()
}

#[tokio::test]
async fn top_mode_fits_the_game_to_the_shape_of_its_screen() {
    let d = desk().await;
    let (code, body) = d
        .room
        .post("/api/live/layout", json!({"mode": "top"}))
        .await;
    assert_eq!(code, 200, "{body}");
    // nothing attached yet: the game keeps the whole canvas
    assert_eq!(
        body["game"],
        json!({"x": 0.0, "y": 0.0, "w": 1.0, "h": 1.0})
    );
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    assert_eq!(code, 200, "{body}");
    // 3440x1440 game on a 2560x1440 canvas: 2560x1072 under a 368 px strip
    let moved = transforms(&d.fake);
    for (id, t) in moved.iter().filter(|t| [1, 3].contains(&t.0)) {
        assert_eq!(
            (t["positionX"].as_i64(), t["positionY"].as_i64()),
            (Some(0), Some(368)),
            "item {id}"
        );
        assert_eq!(
            (t["boundsWidth"].as_i64(), t["boundsHeight"].as_i64()),
            (Some(2560), Some(1072))
        );
        assert_eq!(t["boundsType"], "OBS_BOUNDS_SCALE_INNER");
        assert_eq!(t["boundsAlignment"], 0);
    }
    assert_eq!(moved.iter().filter(|t| [1, 3].contains(&t.0)).count(), 2);
    assert_eq!(body["auto"], true);
    assert!((body["game"]["h"].as_f64().unwrap() - 1072.0 / 1440.0).abs() < 1e-9);
    // the slider holds the size and is remembered
    let (_, body) = d
        .room
        .post("/api/live/layout", json!({"mode": "right", "size": 0.9}))
        .await;
    assert_eq!(
        (body["size"].as_f64(), body["auto"].clone()),
        (Some(0.5), json!(false))
    );
    let got: Value = d
        .room
        .http
        .get(format!("{}/api/live/layout", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(got["mode"], "right");
}

#[tokio::test]
async fn a_window_piece_is_a_window_capture_under_the_cards() {
    let d = desk().await;
    d.room
        .post("/api/live/layout", json!({"mode": "top"}))
        .await;
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    assert_eq!(code, 200, "{body}");
    let made = d.fake.of("CreateInput");
    assert_eq!(made.len(), 1);
    let m = &made[0]["requestData"];
    assert_eq!(
        (
            m["inputName"].as_str(),
            m["inputKind"].as_str(),
            m["sceneName"].as_str()
        ),
        (Some("AL Konsole"), Some("xcomposite_input"), Some("Stream"))
    );
    // the window itself (id 0x04a00007 in decimal), covered or not; Konsole's tool bar cut off
    assert_eq!(
        m["inputSettings"]["capture_window"],
        "77594631\r\nuser@host: ~\r\nkonsole"
    );
    assert_eq!(m["inputSettings"]["cut_top"], 46);
    // under the lowest card (index 3), so the cards stay on top
    assert_eq!(
        d.fake.of("SetSceneItemIndex")[0]["requestData"]["sceneItemIndex"],
        3
    );
    // nothing cropped from a screen any more
    let c = transforms(&d.fake)
        .into_iter()
        .find(|t| t.0 == 9)
        .unwrap()
        .1;
    assert!(c["cropLeft"].is_null() && c["cropTop"].is_null());
    // the single piece fills the strip above the game
    let t = transforms(&d.fake)
        .into_iter()
        .find(|t| t.0 == 9)
        .unwrap()
        .1;
    assert_eq!(
        (
            t["positionY"].as_i64(),
            t["boundsWidth"].as_i64(),
            t["boundsHeight"].as_i64()
        ),
        (Some(0), Some(2560), Some(368))
    );
    assert_eq!(body["pieces"][0]["name"], "Konsole");
    assert!((body["pieces"][0]["rect"]["h"].as_f64().unwrap() - 368.0 / 1440.0).abs() < 1e-9);
    // a closed window is refused in plain words
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x0dead"}))
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("That window is closed."));
}

#[tokio::test]
async fn hiding_a_piece_disables_it_and_showing_brings_it_back() {
    let d = desk().await;
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    d.fake.answer("GetSceneItemList:Stream", items(true)); // the input exists now
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "visible": false}))
        .await;
    assert_eq!(code, 200, "{body}");
    let en = d.fake.of("SetSceneItemEnabled");
    assert_eq!(
        (
            en[0]["requestData"]["sceneItemId"].as_i64(),
            en[0]["requestData"]["sceneItemEnabled"].as_bool()
        ),
        (Some(9), Some(false))
    );
    assert!(d.fake.of("RemoveInput").is_empty() && d.fake.of("CreateInput").is_empty());
    assert_eq!(body["pieces"][0]["rect"], Value::Null);
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "visible": true}))
        .await;
    assert!(d.fake.of("CreateInput").is_empty());
    assert_eq!(
        d.fake.of("SetSceneItemEnabled").last().unwrap()["requestData"]["sceneItemEnabled"],
        true
    );
    assert_eq!(transforms(&d.fake).iter().filter(|t| t.0 == 9).count(), 1);
    // remove drops the input
    let (_, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "remove": true}))
        .await;
    assert_eq!(body["pieces"], json!([]));
    assert_eq!(
        d.fake.of("RemoveInput")[0]["requestData"]["inputName"],
        "AL Konsole"
    );
}

#[tokio::test]
async fn a_drag_is_saved_per_mode_and_kept_on_the_canvas() {
    let d = desk().await;
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await; // float mode
    d.fake.answer("GetSceneItemList:Stream", items(true));
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post(
            "/api/live/piece",
            json!({"id": "p1", "box": {"x": 0.9, "y": 0.1, "w": 0.3, "h": 0.2}}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    let r = &body["pieces"][0]["rect"];
    assert_eq!(
        (r["x"].as_f64(), r["y"].as_f64(), r["w"].as_f64()),
        (Some(0.7), Some(0.1), Some(0.3))
    ); // pushed back inside
    let t = transforms(&d.fake)
        .into_iter()
        .find(|t| t.0 == 9)
        .unwrap()
        .1;
    assert_eq!(
        (t["positionX"].as_i64(), t["positionY"].as_i64()),
        (Some(1792), Some(144))
    );
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(d.state.path().join("layout.json")).unwrap())
            .unwrap();
    assert_eq!(saved["pieces"][0]["box"]["x"], 0.7);
    // in a split mode the drag is that mode's own box and the piece leaves the strip; the strip stays and
    // the game does not grow back under the pieces
    d.room
        .post("/api/live/layout", json!({"mode": "right"}))
        .await;
    let (_, body) = d
        .room
        .post(
            "/api/live/piece",
            json!({"id": "p1", "box": {"x": 0.1, "y": 0.1, "w": 0.2, "h": 0.2}}),
        )
        .await;
    assert_eq!(body["pieces"][0]["slot"], false);
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(d.state.path().join("layout.json")).unwrap())
            .unwrap();
    assert_eq!(saved["pieces"][0]["boxes"]["right"]["x"], 0.1);
    assert_eq!(saved["pieces"][0]["box"]["x"], 0.7); // float box untouched
    assert!((body["game"]["w"].as_f64().unwrap() - 0.75).abs() < 1e-9);
    // back into the strip
    let (_, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "slot": true}))
        .await;
    assert_eq!(body["pieces"][0]["slot"], true);
    assert!((body["game"]["w"].as_f64().unwrap() - 0.75).abs() < 1e-9);
}

#[tokio::test]
async fn with_obs_down_the_answer_is_a_plain_sentence_and_nothing_is_saved() {
    let fake = FakeObs::start(None).await;
    let state = tempfile::tempdir().unwrap();
    let s = state.path().to_string_lossy().into_owned();
    let room = room_with(&fake.addr, true, false, |c| c.live.state_dir = s).await; // OBS is not running
    for (path, body) in [
        ("/api/live/layout", json!({"mode": "top"})),
        ("/api/live/piece", json!({"add": "0x1"})),
    ] {
        let (code, b) = room.post(path, body).await;
        assert_eq!(code, 400);
        assert!(b.to_string().contains("Start OBS first."), "{b}");
    }
    let r = room
        .http
        .get(format!("{}/api/live/layout", room.base))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400);
    assert!(!state.path().join("layout.json").exists());
    assert!(fake.kinds().is_empty());
}

/// The Stream scene with a styled piece: the piece (9), its panel (10) and its frame (11) under the cards.
fn styled_items() -> Value {
    json!({"sceneItems": [
        {"sourceName": "Game Screen", "sceneItemId": 1, "sceneItemIndex": 0, "sceneItemEnabled": true},
        {"sourceName": "AL Konsole panel", "sceneItemId": 10, "sceneItemIndex": 1, "sceneItemEnabled": true},
        {"sourceName": "AL Konsole", "inputKind": "xcomposite_input", "sceneItemId": 9, "sceneItemIndex": 2, "sceneItemEnabled": true},
        {"sourceName": "AL Konsole frame", "sceneItemId": 11, "sceneItemIndex": 3, "sceneItemEnabled": true},
        {"sourceName": "OV Be right back", "sceneItemId": 4, "sceneItemIndex": 4, "sceneItemEnabled": false},
        {"sourceName": "OV AI Workshop", "sceneItemId": 6, "sceneItemIndex": 5, "sceneItemEnabled": true}]})
}

#[tokio::test]
async fn a_styled_piece_gets_a_panel_and_a_frame_around_the_window_shape() {
    let d = desk().await;
    d.room.say("python3", "ok /x.png\n");
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    d.fake.answer("GetSceneItemList:Stream", items(true)); // the piece exists, the cards sit above it (index 3)
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "style": "bot"}))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["pieces"][0]["style"], "bot");
    assert!(body["styles"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s["key"] == "agent" && s["color"] == "#D97757"));
    // panel (a colour source) first, then the frame (a picture), both new
    let made = d.fake.of("CreateInput");
    let kinds: Vec<_> = made
        .iter()
        .map(|m| {
            (
                m["requestData"]["inputName"].as_str().unwrap(),
                m["requestData"]["inputKind"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("AL Konsole panel", "color_source_v3"),
            ("AL Konsole frame", "image_source")
        ]
    );
    // the piece is at index 2: the panel takes 2 (the piece moves to 3), the frame goes over the piece at 4
    let at: Vec<_> = d
        .fake
        .of("SetSceneItemIndex")
        .iter()
        .map(|r| r["requestData"]["sceneItemIndex"].as_i64().unwrap())
        .collect();
    assert_eq!(at, [2, 4]);
    // 800x600 window in the 768x576 box (float): the piece keeps 4:3 inside it, 13 px of room all round
    let t: Vec<_> = transforms(&d.fake)
        .into_iter()
        .filter(|t| ![1, 3].contains(&t.0))
        .collect(); // not the game
    let (pane, panel, frame) = (&t[0].1, &t[1].1, &t[2].1);
    assert_eq!(pane["boundsType"], "OBS_BOUNDS_SCALE_INNER");
    // the 800x600 Konsole shows 800x554 without its tool bar
    let (pw, ph) = (
        pane["boundsWidth"].as_i64().unwrap(),
        pane["boundsHeight"].as_i64().unwrap(),
    );
    assert!((pw * 554 - ph * 800).abs() <= 800 * 2, "{pw}x{ph}");
    let pos = |t: &Value| {
        (
            t["positionX"].as_i64().unwrap(),
            t["positionY"].as_i64().unwrap(),
        )
    };
    let (px, py) = pos(pane);
    assert_eq!(
        (pos(panel), pos(frame)),
        ((px - 5, py - 5), (px - 13, py - 13))
    );
    assert_eq!(panel["boundsType"], "OBS_BOUNDS_NONE");
    let size = made[0]["requestData"]["inputSettings"].clone();
    assert_eq!(
        (size["width"].as_i64(), size["height"].as_i64()),
        (Some(pw + 10), Some(ph + 10))
    );
    // the frame picture is drawn by the maker with the label and colour, 13 px outside the window
    let draws: Vec<_> = d
        .room
        .runner
        .calls()
        .into_iter()
        .filter(|c| c[0] == "python3")
        .collect();
    assert_eq!(draws.len(), 1);
    let a = &draws[0];
    assert_eq!(a[1], d.state.path().join("frame_card.py").to_string_lossy());
    assert!(a[2].ends_with(
        "frame-p1-%Wx%H-bot.png"
            .replace("%W", &(pw + 26).to_string())
            .replace("%H", &(ph + 26).to_string())
            .as_str()
    ));
    assert_eq!(
        a[3..],
        [
            (pw + 26).to_string(),
            (ph + 26).to_string(),
            "8".into(),
            "8".into(),
            (pw + 10).to_string(),
            (ph + 10).to_string(),
            "BOT".into(),
            "#3DFFC0".into(),
            "#CFFFEF".into()
        ]
    );
    assert_eq!(
        made[1]["requestData"]["inputSettings"]["file"],
        a[2].as_str()
    );
    // an unknown style is refused
    let (code, _) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "style": "pink"}))
        .await;
    assert_eq!(code, 400);
}

#[tokio::test]
async fn hiding_a_styled_piece_disables_all_three_and_no_style_removes_the_look() {
    let d = desk().await;
    d.room.say("python3", "ok /x.png\n");
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    d.room
        .post("/api/live/piece", json!({"id": "p1", "style": "agent"}))
        .await;
    d.fake.answer("GetSceneItemList:Stream", styled_items());
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "visible": false}))
        .await;
    let off: Vec<_> = d
        .fake
        .of("SetSceneItemEnabled")
        .iter()
        .map(|r| {
            (
                r["requestData"]["sceneItemId"].as_i64().unwrap(),
                r["requestData"]["sceneItemEnabled"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(off, [(9, false), (10, false), (11, false)]);
    assert!(d.fake.of("CreateInput").is_empty() && d.fake.of("RemoveInput").is_empty());
    // shown again: nothing new is made, all three are on and the existing ones are moved
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "visible": true}))
        .await;
    assert!(d.fake.of("CreateInput").is_empty());
    assert_eq!(
        transforms(&d.fake)
            .iter()
            .filter(|t| ![1, 3].contains(&t.0))
            .count(),
        3
    );
    assert!(d
        .fake
        .of("SetSceneItemEnabled")
        .iter()
        .all(|r| r["requestData"]["sceneItemEnabled"] == true));
    // style none: the panel and the frame go, the piece stays
    d.fake.requests.lock().unwrap().clear();
    let (_, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "style": "none"}))
        .await;
    assert_eq!(body["pieces"][0]["style"], Value::Null);
    let gone: Vec<_> = d
        .fake
        .of("RemoveInput")
        .iter()
        .map(|r| r["requestData"]["inputName"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(gone, ["AL Konsole panel", "AL Konsole frame"]);
    // and the piece is back to filling its box, not the fitted one
    let t: Vec<_> = transforms(&d.fake)
        .into_iter()
        .filter(|t| t.0 == 9)
        .collect();
    assert_eq!(
        (
            t[0].1["boundsWidth"].as_i64(),
            t[0].1["boundsHeight"].as_i64()
        ),
        (Some(768), Some(576))
    );
    // removing the piece takes its panel and frame too
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "remove": true}))
        .await;
    assert_eq!(d.fake.of("RemoveInput").len(), 3);
}

#[tokio::test]
async fn user_gives_a_frame_their_own_title_and_colour_and_can_go_back() {
    let d = desk().await;
    d.room.say("python3", "ok /x.png\n");
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    d.room
        .post("/api/live/piece", json!({"id": "p1", "style": "agent"}))
        .await;
    d.fake.answer("GetSceneItemList:Stream", styled_items());
    let draws = || {
        d.room
            .runner
            .calls()
            .into_iter()
            .filter(|c| c[0] == "python3")
            .collect::<Vec<_>>()
    };
    let before = draws().len();
    let (code, body) = d
        .room
        .post(
            "/api/live/piece",
            json!({"id": "p1", "title": "  My agent ", "color": "#00ff88"}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        (&body["pieces"][0]["title"], &body["pieces"][0]["color"]),
        (&json!("My agent"), &json!("#00FF88"))
    );
    // a new picture with the user's words, their colour and a pale tint of it for the chip text
    let all = draws();
    assert_eq!(all.len(), before + 1);
    let a = all.last().unwrap();
    assert_eq!(
        a[9..],
        ["My agent".to_string(), "#00FF88".into(), "#B2FFDB".into()]
    );
    assert!(!a[2].ends_with("-agent.png"), "{}", a[2]); // its own file, so OBS loads the new one
                                                        // wrong input is refused and changes nothing
    for bad in [
        json!({"id": "p1", "color": "green"}),
        json!({"id": "p1", "color": "#12345"}),
        json!({"id": "p1", "title": "x".repeat(33)}),
        json!({"id": "p1", "title": "a\nb"}),
    ] {
        assert_eq!(
            d.room.post("/api/live/piece", bad.clone()).await.0,
            400,
            "{bad}"
        );
    }
    // empty = the style's own again
    let (_, body) = d
        .room
        .post(
            "/api/live/piece",
            json!({"id": "p1", "title": "", "color": ""}),
        )
        .await;
    assert_eq!(
        (&body["pieces"][0]["title"], &body["pieces"][0]["color"]),
        (&Value::Null, &Value::Null)
    );
    let a = draws().last().cloned().unwrap();
    assert_eq!(
        a[9..],
        ["AI AGENT".to_string(), "#D97757".into(), "#FFD9C7".into()]
    );
    assert!(a[2].ends_with("-agent.png"));
}

#[tokio::test]
async fn the_solid_slider_fades_a_piece_and_its_panel_but_not_the_frame() {
    let d = desk().await;
    d.room.say("python3", "ok /x.png\n");
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    d.room
        .post("/api/live/piece", json!({"id": "p1", "style": "agent"}))
        .await;
    d.fake.answer("GetSceneItemList:Stream", styled_items());
    d.fake.answer("CreateSourceFilter", json!({}));
    d.fake.requests.lock().unwrap().clear();
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"id": "p1", "opacity": 60}))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(body["pieces"][0]["opacity"], 60);
    // no filter yet (OBS refuses the change): one is made on the piece and its panel, never on the frame
    let made: Vec<(String, f64)> = d
        .fake
        .of("CreateSourceFilter")
        .iter()
        .map(|r| {
            (
                r["requestData"]["sourceName"].as_str().unwrap().into(),
                r["requestData"]["filterSettings"]["opacity"]
                    .as_f64()
                    .unwrap(),
            )
        })
        .collect();
    assert_eq!(
        made,
        [("AL Konsole".into(), 0.6), ("AL Konsole panel".into(), 0.6)]
    );
    // held at 20 % at least; back to 100 % changes the filters and makes none
    d.fake.answer("SetSourceFilterSettings", json!({}));
    assert_eq!(
        d.room
            .post("/api/live/piece", json!({"id": "p1", "opacity": 5}))
            .await
            .1["pieces"][0]["opacity"],
        20
    );
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "opacity": 100}))
        .await;
    let set: Vec<f64> = d
        .fake
        .of("SetSourceFilterSettings")
        .iter()
        .map(|r| {
            r["requestData"]["filterSettings"]["opacity"]
                .as_f64()
                .unwrap()
        })
        .collect();
    assert_eq!(set, [1.0, 1.0]);
    assert!(d.fake.of("CreateSourceFilter").is_empty());
}

#[tokio::test]
async fn a_capture_that_lost_its_scene_item_is_put_back_and_a_window_is_added_once() {
    let d = desk().await;
    d.fake.answer(
        "GetInputSettings:AL Konsole",
        json!({"inputSettings": {"screen": 0}}),
    );
    d.fake.answer("CreateSceneItem", json!({"sceneItemId": 12}));
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    assert_eq!(code, 200, "{body}");
    assert!(d.fake.of("CreateInput").is_empty());
    let put = d.fake.of("CreateSceneItem");
    assert_eq!(put.len(), 1);
    assert_eq!(put[0]["requestData"]["sourceName"], "AL Konsole");
    assert_eq!(put[0]["requestData"]["sceneName"], "Stream");
    assert!(d
        .fake
        .of("SetInputSettings")
        .iter()
        .any(|r| r["requestData"]["inputName"] == "AL Konsole"
            && r["requestData"]["inputSettings"]["capture_window"]
                .as_str()
                .unwrap()
                .starts_with("77594631\r\n")));
    assert!(transforms(&d.fake).iter().any(|t| t.0 == 12));

    // the same window again: still one piece
    let (_, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    assert_eq!(body["pieces"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_removed_source_obs_still_holds_is_renamed_away_and_made_anew() {
    // RemoveInput said yes, "AL Konsole" stayed, CreateSceneItem and CreateInput both failed
    let d = desk().await;
    d.fake
        .answer("GetInputSettings:AL Konsole", json!({"inputSettings": {}}));
    d.fake.answer("SetInputName", json!({}));
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    assert_eq!(code, 200, "{body}");
    let renamed = d.fake.of("SetInputName");
    assert_eq!(renamed.len(), 1);
    assert_eq!(renamed[0]["requestData"]["inputName"], "AL Konsole");
    assert!(renamed[0]["requestData"]["newInputName"]
        .as_str()
        .unwrap()
        .starts_with("AL Konsole (old "));
    let made = d.fake.of("CreateInput");
    assert_eq!(made.len(), 1);
    assert_eq!(made[0]["requestData"]["inputName"], "AL Konsole");
}

#[tokio::test]
async fn the_vm_screen_is_a_piece_that_is_placed_and_hidden_never_made_or_deleted() {
    let d = desk().await;
    let mut it = items(false);
    it["sceneItems"].as_array_mut().unwrap().push(
        json!({"sourceName": "AI Screen (VM)", "sceneItemId": 46, "sceneItemIndex": 5, "sceneItemEnabled": false}));
    d.fake.answer("GetSceneItemList:Stream", it);
    d.room
        .post("/api/live/layout", json!({"mode": "right", "size": 0.25}))
        .await;
    let (code, body) = d
        .room
        .post("/api/live/piece", json!({"add_input": "AI Screen (VM)"}))
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        body["inputs"],
        json!(["AI Screen (VM)", "AI Screen 2 (VM)", "AI Screen 3 (VM)"])
    );
    let p = &body["pieces"][0];
    assert_eq!(
        (&p["kind"], &p["name"], &p["slot"]),
        (&json!("input"), &json!("AI Screen (VM)"), &json!(true))
    );
    assert!(d.fake.of("CreateInput").is_empty());
    let t = transforms(&d.fake)
        .into_iter()
        .rfind(|t| t.0 == 46)
        .expect("placed");
    assert_eq!(
        (&t.1["positionX"], &t.1["boundsWidth"]),
        (&json!(1920), &json!(640))
    );
    assert!(d
        .fake
        .of("SetSceneItemEnabled")
        .iter()
        .any(|r| r["requestData"]["sceneItemId"] == 46
            && r["requestData"]["sceneItemEnabled"] == true));

    // only the sources on the list
    assert_eq!(
        d.room
            .post("/api/live/piece", json!({"add_input": "Mic"}))
            .await
            .0,
        400
    );

    // Remove hides it and leaves the user's source alone
    d.fake.requests.lock().unwrap().clear();
    let id = p["id"].as_str().unwrap();
    d.room
        .post("/api/live/piece", json!({"id": id, "remove": true}))
        .await;
    assert!(d.fake.of("RemoveInput").is_empty());
    assert!(d
        .fake
        .of("SetSceneItemEnabled")
        .iter()
        .any(|r| r["requestData"]["sceneItemId"] == 46
            && r["requestData"]["sceneItemEnabled"] == false));
}

#[tokio::test]
async fn an_old_screen_crop_piece_becomes_a_window_capture() {
    let d = desk().await;
    d.room
        .post("/api/live/piece", json!({"add": "0x04a00007"}))
        .await;
    let mut it = items(true);
    it["sceneItems"][2]["inputKind"] = json!("xshm_input");
    d.fake.answer("GetSceneItemList:Stream", it);
    d.fake.requests.lock().unwrap().clear();
    d.room
        .post("/api/live/piece", json!({"id": "p1", "visible": true}))
        .await;
    assert_eq!(
        d.fake.of("RemoveInput")[0]["requestData"]["inputName"],
        "AL Konsole"
    );
    assert_eq!(
        d.fake.of("CreateInput")[0]["requestData"]["inputKind"],
        "xcomposite_input"
    );
}

#[tokio::test]
async fn the_work_board_reads_each_agents_lane_file() {
    let d = desk().await;
    let dir = d.state.path().join("work");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("website.json"),
        r#"{"agent":"Website","steps":[{"text":"hero","state":"now"}]}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("art-lab.json"),
        r#"{"agent":"Art Lab","steps":[]}"#,
    )
    .unwrap();
    std::fs::write(dir.join("half.json"), "{\"agent\":").unwrap(); // a broken file is left out
    std::fs::write(dir.join("x.json.tmp"), "{}").unwrap(); // so is a file being written
    let got: Value = d
        .room
        .http
        .get(format!("{}/api/live/work", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let names: Vec<_> = got
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["agent"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Art Lab", "Website"]);
    assert_eq!(got[1]["steps"][0]["state"], "now");
    // another machine shows the board: this one read-only route answers another machine, the rest of the room does not
    let far = |path: &str| {
        d.room
            .http
            .get(format!("{}{path}", d.room.base))
            .header("origin", "http://192.168.1.21:9")
    };
    let board = far("/api/live/work").send().await.unwrap();
    assert_eq!(board.status().as_u16(), 200);
    assert!(board.headers()["x-artlab-build"]
        .to_str()
        .unwrap()
        .parse::<u128>()
        .is_ok()); // the page reloads when it changes
    assert_eq!(
        far("/api/live/layout")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        403
    );
}
