//! Keys on the Social cards: kept in a 0600 file per platform, secrets never come back to the page, plain
//! fields are checked, unknown platforms and fields are refused, Remove forgets them.

mod common;

use common::room_with;
use serde_json::{json, Value};

#[tokio::test]
async fn user_pastes_keys_and_they_stay_private() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_string_lossy().into_owned();
    let room = room_with("127.0.0.1:1", true, false, move |c| c.live.state_dir = d).await;
    let view = || async {
        room.http
            .get(format!("{}/api/live/keys", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    assert_eq!(
        view().await["x"],
        json!({"api_key": false, "api_secret": false, "access_token": false, "access_secret": false})
    );
    assert_eq!(
        room.post("/api/live/keys/myspace", json!({"a": "b"}))
            .await
            .0,
        400
    );
    assert_eq!(
        room.post("/api/live/keys/x", json!({"password": "b"}))
            .await
            .0,
        400
    );
    assert_eq!(
        room.post("/api/live/keys/x", json!({"api_key": "two words"}))
            .await
            .0,
        400
    );
    assert_eq!(
        room.post(
            "/api/live/keys/matrix",
            json!({"homeserver": "http://plain.example"})
        )
        .await
        .0,
        400
    );
    assert_eq!(
        room.post(
            "/api/live/keys/matrix",
            json!({"room": "#lobby:matrix.org"})
        )
        .await
        .0,
        400
    );

    let (code, body) = room
        .post(
            "/api/live/keys/x",
            json!({"api_key": " ak-SECRET1 ", "access_secret": "as-SECRET2"}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        body["x"],
        json!({"api_key": true, "api_secret": false, "access_token": false, "access_secret": true})
    );
    // an empty box keeps what was saved
    assert_eq!(
        room.post(
            "/api/live/keys/x",
            json!({"api_key": "", "api_secret": "s-SECRET3"})
        )
        .await
        .1["x"]["api_key"],
        true
    );
    let file = dir.path().join("keys-x.json");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(
        serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap()["api_key"],
        "ak-SECRET1"
    );

    room.post("/api/live/keys/matrix", json!({"homeserver": "https://matrix-client.matrix.org", "room": "!abc:matrix.org", "token": "syt_SECRET4"})).await;
    let all = view().await.to_string();
    assert!(!all.contains("SECRET"), "{all}"); // no secret ever comes back
    assert!(all.contains("!abc:matrix.org")); // plain fields do

    assert_eq!(
        room.post("/api/live/keys/x", json!({"remove": true}))
            .await
            .1["x"]["api_key"],
        false
    );
    assert!(!file.exists());
}

/// X posts only with all four keys and only text it takes; nothing here reaches X (it bills each call).
#[tokio::test]
async fn x_posts_need_all_keys_and_real_text() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_string_lossy().into_owned();
    let room = room_with("127.0.0.1:1", true, false, move |c| c.live.state_dir = d).await;
    let x = || async {
        room.http
            .get(format!("{}/api/live/x", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    assert_eq!(
        x().await,
        json!({"keys": false, "on_live": false, "user": ""})
    );
    let (code, body) = room
        .post("/api/live/x/post", json!({"text": "hello"}))
        .await;
    assert_eq!(code, 400, "{body}");
    assert!(body.to_string().contains("four X keys"), "{body}");

    room.post(
        "/api/live/keys/x",
        json!({"api_key": "a", "api_secret": "b", "access_token": "c", "access_secret": "d"}),
    )
    .await;
    assert_eq!(x().await["keys"], true);
    assert!(room
        .post("/api/live/x/post", json!({"text": "   "}))
        .await
        .1
        .to_string()
        .contains("Write something"));
    assert!(room
        .post("/api/live/x/post", json!({"text": "x".repeat(281)}))
        .await
        .1
        .to_string()
        .contains("280"));
    assert_eq!(
        room.post("/api/live/x", json!({"on_live": true})).await.1["on_live"],
        true
    ); // The user's switch, off until the user sets it
}
