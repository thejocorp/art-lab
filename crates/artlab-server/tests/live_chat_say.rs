//! The user writes in their own chat: Art Lab joins as them over a WebSocket, sends the line after Twitch confirms the join,
//! and waits for Twitch's answer. Against a fake Twitch chat server, no network.

mod common;

use common::room_with;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use std::sync::{Arc, Mutex};
use tokio_tungstenite::tungstenite::Message;

/// Answers like Twitch: USERSTATE after JOIN and after each PRIVMSG; a NOTICE for the token "bad".
async fn fake_twitch() -> (String, Arc<Mutex<Vec<String>>>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = seen.clone();
    tokio::spawn(async move {
        while let Ok((tcp, _)) = l.accept().await {
            let s = s.clone();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
                while let Some(Ok(m)) = ws.next().await {
                    let Ok(t) = m.to_text() else { continue };
                    for line in t.lines() {
                        s.lock().unwrap().push(line.to_string());
                        let answer = if line == "PASS oauth:bad" {
                            Some(":tmi.twitch.tv NOTICE * :Login authentication failed".to_string())
                        } else if line.starts_with("JOIN #") || line.starts_with("PRIVMSG #") {
                            Some(
                                "@badges=broadcaster/1 :tmi.twitch.tv USERSTATE #streamer_one"
                                    .to_string(),
                            )
                        } else {
                            None
                        };
                        if let Some(a) = answer {
                            let _ = ws.send(Message::text(a)).await;
                        }
                    }
                }
            });
        }
    });
    (url, seen)
}

#[tokio::test]
async fn user_writes_in_their_chat_and_a_new_line_cannot_start_a_command() {
    let (url, seen) = fake_twitch().await;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("twitch.json");
    let auth = |token: &str| {
        json!({"token": token, "refresh_token": "", "client_id": "c1", "user_id": "42", "login": "streamer_one", "scopes": ["chat:edit"]}).to_string()
    };
    std::fs::write(&file, auth("good")).unwrap();
    let f = file.to_string_lossy().into_owned();
    let room = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.twitch_token_file = f;
        c.live.twitch_irc_ws = url;
    })
    .await;

    let (code, body) = room
        .post(
            "/api/live/chat",
            json!({"text": "  gg all\r\nJOIN #other  "}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    let lines = seen.lock().unwrap().clone();
    assert_eq!(
        &lines[1..],
        [
            "PASS oauth:good",
            "NICK streamer_one",
            "JOIN #streamer_one",
            "PRIVMSG #streamer_one :gg all  JOIN #other"
        ]
    );
    assert!(!body.to_string().contains("good")); // the token never comes back

    for bad in ["", "   ", &"x".repeat(501)] {
        assert_eq!(
            room.post("/api/live/chat", json!({"text": bad})).await.0,
            400
        );
    }
    // a token Twitch refuses (and no refresh token): a plain sentence, nothing sent
    std::fs::write(&file, auth("bad")).unwrap();
    seen.lock().unwrap().clear();
    let (code, body) = room.post("/api/live/chat", json!({"text": "hello"})).await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("refused the token"), "{body}");
    assert!(!seen
        .lock()
        .unwrap()
        .iter()
        .any(|l| l.starts_with("PRIVMSG")));
}

/// The real Twitch chat over TLS, anonymously (reads only, posts nothing): proves the TLS setup works at run time.
/// `cargo test --test live_chat_say -- --ignored` (needs the network).
#[tokio::test]
#[ignore]
async fn the_real_twitch_chat_answers_over_tls() {
    let (mut ws, _) = tokio_tungstenite::connect_async("wss://irc-ws.chat.twitch.tv:443")
        .await
        .unwrap();
    ws.send(Message::text("NICK justinfan41234")).await.unwrap();
    let first = tokio::time::timeout(std::time::Duration::from_secs(8), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(
        first.to_text().unwrap().contains(" 001 justinfan41234 "),
        "{first}"
    );
}
