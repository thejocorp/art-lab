//! Say it with your own ElevenLabs voice clone, against a fake ElevenLabs: their own voices only, the key in a header, the line
//! saved and served by plain name, bad input refused before any (paid) call.

mod common;

use axum::routing::{get, post};
use axum::{Json, Router};
use common::{room_with, FakeObs};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[tokio::test]
async fn user_says_a_line_with_their_pro_clone() {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let (s1, s2) = (seen.clone(), seen.clone());
    let app = Router::new()
        .route("/v1/voices", get(move |h: axum::http::HeaderMap| async move {
            s1.lock().unwrap().push(format!("voices {}", h["xi-api-key"].to_str().unwrap()));
            Json(json!({"voices": [
                {"voice_id": "prem1", "name": "Rachel", "category": "premade", "is_owner": false},
                {"voice_id": "lib1", "name": "Arabella", "category": "professional", "is_owner": false},
                {"voice_id": "ivc1", "name": "My quick", "category": "cloned", "is_owner": true},
                {"voice_id": "pvc1", "name": "My Pro English", "category": "professional", "is_owner": true}]}))
        }))
        .route("/v1/text-to-speech/{id}", post(move |axum::extract::Path(id): axum::extract::Path<String>, Json(b): Json<Value>| async move {
            s2.lock().unwrap().push(format!("tts {id} {} {}", b["text"], b["model_id"]));
            b"ID3fake-mp3".to_vec()
        }));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    let keydir = tempfile::tempdir().unwrap();
    let keyfile = keydir.path().join("elevenlabs");
    std::fs::write(&keyfile, "test-key\n").unwrap();
    let fake = FakeObs::start(None).await;
    let k = keyfile.to_string_lossy().into_owned();
    let room = room_with(&fake.addr, true, false, move |c| {
        c.live.eleven_url = url;
        c.live.eleven_key_file = k;
    })
    .await;

    let v: Value = room
        .http
        .get(format!("{}/api/live/speech/voices", room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        v,
        json!([{"id": "pvc1", "name": "My Pro English"}, {"id": "ivc1", "name": "My quick"}])
    );

    let (code, body) = room
        .post(
            "/api/live/speech/eleven",
            json!({"text": " Hello chat ", "voice": "pvc1", "folder": "📍 IRL"}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    // the paid line lands in the setup's Voice folder of the library and is listed there
    assert_eq!(body["path"], "Voice/IRL/Hello chat (ElevenLabs).mp3");
    let lib: Value = room
        .http
        .get(format!("{}/api/live/library", room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(lib["voice"][0]["group"], "IRL");
    assert!(lib["folders"].as_array().unwrap().contains(&json!("IRL")));
    assert_eq!(lib["setups"]["irl"], json!("IRL"));
    let r = room
        .http
        .get(format!("{}/api/live/library/file", room.base))
        .query(&[("path", body["path"].as_str().unwrap())])
        .send()
        .await
        .unwrap();
    assert_eq!(r.headers()["content-type"], "audio/mpeg");
    assert_eq!(&r.bytes().await.unwrap()[..], b"ID3fake-mp3");
    assert_eq!(lib["voice"][0]["text"], "Hello chat");
    // a named line: the name is the file, the words without their tags are beside it
    let (_, named) = room
        .post(
            "/api/live/speech/eleven",
            json!({"text": "[excited] Hi all", "voice": "pvc1", "name": "01 Intro - Welcome"}),
        )
        .await;
    assert_eq!(
        named["path"],
        "Voice/General/01 Intro - Welcome (ElevenLabs).mp3"
    );
    let lib: Value = room
        .http
        .get(format!("{}/api/live/library", room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        (
            lib["voice"][0]["path"].as_str(),
            lib["voice"][0]["text"].as_str()
        ),
        (named["path"].as_str(), Some("Hi all"))
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "voices test-key",
            "tts pvc1 \"Hello chat\" \"eleven_v4\"",
            "tts pvc1 \"[excited] Hi all\" \"eleven_v4\""
        ]
    );

    // refused before any call
    for bad in [
        json!({"text": "", "voice": "pvc1"}),
        json!({"text": "hi", "voice": "../x"}),
    ] {
        assert_eq!(room.post("/api/live/speech/eleven", bad).await.0, 400);
    }
    assert_eq!(seen.lock().unwrap().len(), 3);
    let r = room
        .http
        .get(format!(
            "{}/api/live/library/file?path=..%2Fmusic.json",
            room.base
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 404);

    // sorting: Random is always the second area; a line moves to another area with its words
    assert_eq!(lib["folders"][1], "Random");
    let (code, moved) = room
        .post(
            "/api/live/library/move",
            json!({"path": body["path"], "folder": "Random"}),
        )
        .await;
    assert_eq!(code, 200, "{moved}");
    assert_eq!(moved["path"], "Voice/Random/Hello chat (ElevenLabs).mp3");
    let lib: Value = room
        .http
        .get(format!("{}/api/live/library", room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let line = lib["voice"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["path"] == moved["path"])
        .expect("listed in Random");
    assert_eq!(
        (line["group"].as_str(), line["text"].as_str()),
        (Some("Random"), Some("Hello chat"))
    );
    assert_eq!(
        room.post(
            "/api/live/library/move",
            json!({"path": "Voice/Random/none.mp3", "folder": "Retro"})
        )
        .await
        .0,
        404
    );
}
