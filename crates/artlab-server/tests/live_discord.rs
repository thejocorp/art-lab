//! Discord "Live now": the user pastes a channel webhook link once; Art Lab keeps it private, posts only to Discord's
//! webhook links, never pings @everyone, and says plainly when Discord forgot the link. Against a fake Discord.

mod common;

use axum::{extract::Path, http::StatusCode, routing::post, Json, Router};
use common::room_with;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// Webhook 1/good answers 204 like Discord; any other is unknown (404).
async fn fake_discord() -> (String, Arc<Mutex<Vec<Value>>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = format!("http://{}/api/webhooks/", l.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Value>>> = Default::default();
    let s = seen.clone();
    let app = Router::new().route(
        "/api/webhooks/{id}/{token}",
        post(
            move |Path((id, token)): Path<(String, String)>, Json(b): Json<Value>| async move {
                s.lock().unwrap().push(b);
                if (id.as_str(), token.as_str()) == ("1", "good") {
                    StatusCode::NO_CONTENT
                } else {
                    StatusCode::NOT_FOUND
                }
            },
        ),
    );
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (host, seen)
}

#[tokio::test]
async fn user_connects_discord_tests_it_and_the_link_stays_private() {
    let (host, seen) = fake_discord().await;
    let dir = tempfile::tempdir().unwrap();
    let (h, d) = (host.clone(), dir.path().to_string_lossy().into_owned());
    let room = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.discord_hosts = vec![h];
        c.live.state_dir = d;
    })
    .await;
    let view = || async {
        room.http
            .get(format!("{}/api/live/discord", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    assert_eq!(view().await, json!({"connected": false, "on_live": false}));
    assert_eq!(room.post("/api/live/discord/test", json!({})).await.0, 400); // nothing to test yet
                                                                             // only Discord's own webhook links
    for bad in [
        "https://evil.example/api/webhooks/1/good".to_string(),
        format!("{host}x/good"),
        format!("{host}1/"),
        format!("{host}1/a/b"),
    ] {
        assert_eq!(
            room.post("/api/live/discord", json!({"webhook": bad}))
                .await
                .0,
            400,
            "{bad}"
        );
    }

    let (code, body) = room
        .post(
            "/api/live/discord",
            json!({"webhook": format!(" {host}1/good ")}),
        )
        .await;
    assert_eq!(
        (code, &body),
        (200, &json!({"connected": true, "on_live": true}))
    );
    let file = dir.path().join("discord.json");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let (code, body) = room.post("/api/live/discord/test", json!({})).await;
    assert_eq!(code, 200, "{body}");
    let sent = seen.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["allowed_mentions"], json!({"parse": []})); // never @everyone
    assert!(!view().await.to_string().contains("good")); // the link never comes back to the page

    assert_eq!(
        room.post("/api/live/discord", json!({"on_live": false}))
            .await
            .1,
        json!({"connected": true, "on_live": false})
    );

    // Discord deleted the webhook: a plain sentence
    std::fs::write(
        &file,
        json!({"webhook": format!("{host}2/gone"), "on_live": true}).to_string(),
    )
    .unwrap();
    let (code, body) = room.post("/api/live/discord/test", json!({})).await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("Paste a new link"), "{body}");

    assert_eq!(
        room.post("/api/live/discord", json!({"remove": true}))
            .await
            .1,
        json!({"connected": false, "on_live": false})
    );
    assert!(!file.exists());
}
