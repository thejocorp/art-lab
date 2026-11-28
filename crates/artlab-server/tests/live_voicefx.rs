//! Voice effects and the noise filter: the presets go to the effect node, the noise step to the clean
//! node, both into the voice state file; an effect switches the stream to Mic FX. Fake OBS, scripted pw-dump.

mod common;

use common::{room_with, FakeObs};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;

const DUMP: &str = r#"[{"id": 31, "info": {"props": {"node.name": "alsa_input.usb"}}},
  {"id": 76, "info": {"props": {"node.name": "artlab_voice_in"}}},
  {"id": 77, "info": {"props": {"node.name": "artlab_voice_fx_in"}}}]"#;

#[tokio::test]
async fn user_picks_an_effect_and_a_noise_step() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("studio.json");
    std::fs::write(
        &file,
        r#"{"preset": "Autotune hard", "use_fx": false, "enh": {"ai": 60.0, "volume_db": 2.0}}"#,
    )
    .unwrap();
    let fake = FakeObs::start(None).await;
    for k in ["SetInputMute", "SetSourceFilterEnabled"] {
        fake.answer(k, json!({}));
    }
    fake.answer("GetSourceFilter", json!({"filterEnabled": true}));
    let f = file.to_string_lossy().into_owned();
    let room = room_with(&fake.addr, true, false, move |c| {
        c.live.voice_studio_file = f
    })
    .await;
    room.say("pw-dump", DUMP);
    room.say("pw-cli", "");
    room.alive.store(true, Ordering::SeqCst);
    room.wait_status("running").await;

    let v: Value = room
        .http
        .get(format!("{}/api/live/voice", room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (&v["preset"], &v["noise"], &v["chain"], &v["keyboard"]),
        (
            &json!("Autotune hard"),
            &json!(60.0),
            &json!(true),
            &json!(true)
        )
    );
    assert_eq!(v["presets"].as_array().unwrap().len(), 14);

    fake.requests.lock().unwrap().clear();
    let (code, body) = room
        .post("/api/live/voice", json!({"preset": "Robot"}))
        .await;
    assert_eq!(code, 200, "{body}");
    let sets: Vec<Vec<String>> = room
        .runner
        .calls()
        .into_iter()
        .filter(|c| c[0] == "pw-cli")
        .collect();
    let fx = sets.last().unwrap();
    assert_eq!(&fx[..4], ["pw-cli", "set-param", "77", "Props"]);
    // every control is sent (the rest at rest), floats keep their point
    assert!(
        fx[4].contains(r#""ring:Modulation depth (0=none, 1=AM, 2=RM)" 2.0"#)
            && fx[4].contains(r#""crush:Bit depth" 24.0"#),
        "{}",
        fx[4]
    );
    let mutes: Vec<_> = fake
        .of("SetInputMute")
        .iter()
        .map(|r| {
            (
                r["requestData"]["inputName"].clone(),
                r["requestData"]["inputMuted"].clone(),
            )
        })
        .collect();
    assert_eq!(
        mutes,
        [(json!("Mic FX"), json!(false)), (json!("Mic"), json!(true))]
    );

    let (code, _) = room.post("/api/live/voice", json!({"noise": 100.0})).await;
    assert_eq!(code, 200);
    let clean = room
        .runner
        .calls()
        .into_iter()
        .rfind(|c| c[0] == "pw-cli")
        .unwrap();
    assert_eq!(
        (clean[2].as_str(), clean[4].as_str()),
        (
            "76",
            r#"{ params = [ "ai:Attenuation Limit (dB)" 100.0 ] }"#
        )
    );
    let st: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(
        (
            &st["preset"],
            &st["use_fx"],
            &st["enh"]["ai"],
            &st["enh"]["volume_db"]
        ),
        (&json!("Robot"), &json!(true), &json!(100.0), &json!(2.0))
    );
    assert_eq!(st["fx"]["pitch:Semitones"], 0.0);

    assert_eq!(v["sound"], "Custom");
    let (code, body) = room
        .post("/api/live/voice", json!({"sound": "Radio"}))
        .await;
    assert_eq!((code, &body["sound"]), (200, &json!("Radio")), "{body}");
    let eq = room
        .runner
        .calls()
        .into_iter()
        .rfind(|c| c[0] == "pw-cli")
        .unwrap();
    assert_eq!(
        (eq[2].as_str(), eq[4].as_str()),
        (
            "76",
            r#"{ params = [ "presence:Gain" 3.0 "air:Gain" 0.0 "mud:Gain" -3.0 "lowcut:Freq" 100.0 ] }"#
        )
    );
    let st: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    // the EQ moves, the level stays the user's
    assert_eq!(
        (
            &st["enh"]["presence"],
            &st["enh"]["volume_db"],
            &st["enh"]["ai"]
        ),
        (&json!(3.0), &json!(2.0), &json!(100.0))
    );

    room.post("/api/live/voice", json!({"keyboard": false}))
        .await;
    let kb: Vec<_> = fake
        .of("SetSourceFilterEnabled")
        .iter()
        .map(|r| r["requestData"]["sourceName"].clone())
        .collect();
    assert_eq!(kb, [json!("Mic"), json!("Mic FX")]);

    for bad in [
        json!({"preset": "Nope"}),
        json!({"noise": 150.0}),
        json!({"sound": "Loud"}),
    ] {
        assert_eq!(room.post("/api/live/voice", bad).await.0, 400);
    }
}

#[tokio::test]
async fn a_mic_check_that_records_nothing_says_so_and_only_known_checks_run() {
    let state = tempfile::tempdir().unwrap();
    let s = state.path().to_string_lossy().into_owned();
    let fake = FakeObs::start(None).await;
    let room = room_with(&fake.addr, true, false, move |c| c.live.state_dir = s).await;
    room.say("ffmpeg", ""); // runs, but writes no recording
    let (code, body) = room
        .post("/api/live/voice/check", json!({"label": "silence"}))
        .await;
    assert_eq!(code, 502, "{body}");
    let rec = room
        .runner
        .calls()
        .into_iter()
        .find(|c| c[0] == "ffmpeg")
        .unwrap();
    assert!(
        rec.iter().any(|a| a.ends_with("voicetest/check_raw.wav"))
            && rec.contains(&"artlab_voice".to_string())
            && rec.contains(&"artlab_voice_fx".to_string()),
        "{rec:?}"
    );

    let (code, _) = room
        .post("/api/live/voice/check", json!({"label": "whistle"}))
        .await;
    assert_eq!(code, 400);
    // nothing was recorded, so there is nothing to hear, and only the three known recordings can be asked for
    for src in ["clean", "studio.json"] {
        let (code, body) = room
            .post("/api/live/voice/check/play", json!({"src": src}))
            .await;
        assert_eq!(code, 400, "{src}: {body}");
    }
}
