//! The speech maker's text side against a fake OpenAI compatible MiniMax: no network, no real key.

mod common;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use common::{room_with, Room};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const KEY: &str = "mm-secret-key-12345";

#[derive(Default)]
struct Fake {
    /// Scripted answers (status, body); then a normal one.
    script: Mutex<VecDeque<(u16, Value)>>,
    /// (Authorization header, body) of each request.
    seen: Mutex<Vec<(String, Value)>>,
}

async fn fake() -> (String, Arc<Fake>) {
    let f = Arc::new(Fake::default());
    let app = Router::new()
        .route(
            "/v1/chat/completions",
            post(|State(f): State<Arc<Fake>>, h: HeaderMap, Json(b): Json<Value>| async move {
                let auth = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                f.seen.lock().unwrap().push((auth.clone(), b));
                if auth != format!("Bearer {KEY}") {
                    return (StatusCode::UNAUTHORIZED, Json(json!({"error": {"message": "bad key"}})));
                }
                let next = f.script.lock().unwrap().pop_front();
                match next {
                    Some((s, v)) => (StatusCode::from_u16(s).unwrap(), Json(v)),
                    None => (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{"message": {
                                "content": "<think>plan it</think>\n\nHello, chat. Welcome back.",
                                "reasoning_content": "secret thoughts"}}],
                            "usage": {"prompt_tokens": 1000, "completion_tokens": 500}
                        })),
                    ),
                }
            }),
        )
        .with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/chat/completions", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, f)
}

struct Desk {
    room: Room,
    fake: Arc<Fake>,
    _dir: tempfile::TempDir,
}

async fn desk(key: Option<&str>) -> Desk {
    let (url, fake) = fake().await;
    let dir = tempfile::tempdir().unwrap();
    let keyfile = dir.path().join("minimax");
    if let Some(k) = key {
        std::fs::write(&keyfile, format!("{k}\n")).unwrap();
    }
    let room = room_with("127.0.0.1:1", true, false, |c| {
        c.live.minimax_url = url;
        c.live.languages.insert("fr".into(), "Français".into());
        c.live.minimax_key_file = keyfile.to_string_lossy().into_owned();
    })
    .await;
    Desk {
        room,
        fake,
        _dir: dir,
    }
}

async fn text(d: &Desk, mode: &str, text: &str, lang: &str) -> (u16, Value) {
    d.room
        .post(
            "/api/live/speech/text",
            json!({"mode": mode, "text": text, "lang": lang}),
        )
        .await
}

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl std::io::Write for Capture {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn write_sends_the_documented_call_strips_thinking_and_prices_it() {
    let log = Capture::default();
    let sink = log.clone();
    let _g = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish(),
    );
    let d = desk(Some(KEY)).await;
    let (c, b) = text(&d, "write", "  welcome the raid  ", "fr").await;
    assert_eq!(c, 200);
    assert_eq!(b["text"], "Hello, chat. Welcome back.");
    assert!((b["usd"].as_f64().unwrap() - 0.00045).abs() < 1e-12);
    assert!(!b.to_string().contains("secret thoughts"));

    let (auth, body) = d.fake.seen.lock().unwrap()[0].clone();
    assert_eq!(auth, format!("Bearer {KEY}"));
    assert_eq!(body["model"], "MiniMax-M3.1-Flash");
    assert_eq!(body["reasoning_effort"], "low");
    assert_eq!(body["max_completion_tokens"], 2000);
    assert_eq!(body["stream"], false);
    let sys = body["messages"][0]["content"].as_str().unwrap();
    assert!(sys.contains("40 to 120 words") && sys.contains("Français"));
    assert_eq!(
        body["messages"][1],
        json!({"role": "user", "content": "welcome the raid"})
    );

    // the history holds input, output, model and cost, and no key
    let h: Value = d
        .room
        .http
        .get(format!("{}/api/live/speech/history", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h.as_array().unwrap().len(), 1);
    assert_eq!(h[0]["kind"], "speech_write");
    assert_eq!(
        (h[0]["input"].as_str(), h[0]["output"].as_str()),
        (Some("welcome the raid"), Some("Hello, chat. Welcome back."))
    );
    assert_eq!(h[0]["lang"], "fr");
    // the page offers English and every language added under [live.languages]
    let langs: Value = d
        .room
        .http
        .get(format!("{}/api/live/speech/languages", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(langs, json!([["en", "English"], ["fr", "Français"]]));
    assert!(!h.to_string().contains(KEY));
    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    assert!(!logged.contains(KEY));
}

#[tokio::test]
async fn improve_keeps_their_words_in_the_prompt() {
    let d = desk(Some(KEY)).await;
    let (c, _) = text(&d, "improve", "me and chat was having fun", "en").await;
    assert_eq!(c, 200);
    let body = d.fake.seen.lock().unwrap()[0].1.clone();
    let sys = body["messages"][0]["content"].as_str().unwrap();
    assert!(sys.contains("Fix grammar") && sys.contains("Add no new facts"));
    assert_eq!(body["messages"][1]["content"], "me and chat was having fun");
    let h: Value = d
        .room
        .http
        .get(format!("{}/api/live/speech/history", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(h[0]["kind"], "speech_improve");
}

#[tokio::test]
async fn upstream_trouble_is_a_plain_sentence_and_never_echoes_the_key() {
    let log = Capture::default();
    let sink = log.clone();
    let _g = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish(),
    );
    let d = desk(Some(KEY)).await;
    // an upstream that echoes the key in its error body
    d.fake.script.lock().unwrap().push_back((
        503,
        json!({"error": {"message": format!("down, key {KEY}")}}),
    ));
    let (c, b) = text(&d, "write", "x", "en").await;
    assert_eq!(c, 502);
    assert_eq!(
        b["error"],
        "MiniMax is not answering right now. Try again in a moment."
    );
    d.fake.script.lock().unwrap().push_back((429, json!({})));
    let (_, b) = text(&d, "write", "x", "en").await;
    assert_eq!(b["error"], "MiniMax is busy. Try again in a moment.");
    // an error inside a 200
    d.fake.script.lock().unwrap().push_back((
        200,
        json!({"base_resp": {"status_code": 1004, "status_msg": KEY}}),
    ));
    let (c, b) = text(&d, "write", "x", "en").await;
    assert_eq!(c, 502);
    assert!(!b.to_string().contains(KEY));
    // nothing but thinking
    d.fake.script.lock().unwrap().push_back((
        200,
        json!({"choices": [{"message": {"content": "<think>only"}}]}),
    ));
    let (_, b) = text(&d, "write", "x", "en").await;
    assert_eq!(b["error"], "MiniMax sent back nothing. Try again.");
    // nothing was saved for the failures
    let h: Value = d
        .room
        .http
        .get(format!("{}/api/live/speech/history", d.room.base))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(h.as_array().unwrap().is_empty());
    assert!(!String::from_utf8_lossy(&log.0.lock().unwrap()).contains(KEY));
}

#[tokio::test]
async fn a_wrong_key_is_said_plainly_and_a_missing_key_never_calls_out() {
    let d = desk(Some("wrong-key")).await;
    let (c, b) = text(&d, "write", "x", "en").await;
    assert_eq!(
        (c, b["error"].as_str()),
        (502, Some("MiniMax did not accept the key."))
    );
    assert!(!b.to_string().contains("wrong-key"));

    let d = desk(None).await;
    let (c, b) = text(&d, "write", "x", "en").await;
    assert_eq!(
        (c, b["error"].as_str()),
        (409, Some("No MiniMax key found."))
    );
    assert!(d.fake.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_model_without_reasoning_effort_is_asked_again_without_it() {
    let d = desk(Some(KEY)).await;
    d.fake.script.lock().unwrap().push_back((
        400,
        json!({"error": {"message": "unknown field reasoning_effort"}}),
    ));
    let (c, b) = text(&d, "write", "x", "en").await;
    assert_eq!(
        (c, b["text"].as_str()),
        (200, Some("Hello, chat. Welcome back."))
    );
    let seen = d.fake.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(
        seen[0].1.get("reasoning_effort").is_some() && seen[1].1.get("reasoning_effort").is_none()
    );
}

#[tokio::test]
async fn bad_requests_are_refused_before_any_call() {
    let d = desk(Some(KEY)).await;
    for (mode, t, lang) in [
        ("shout", "x", "en"),
        ("write", "   ", "en"),
        ("write", "x", "xx"),
    ] {
        let (c, _) = text(&d, mode, t, lang).await;
        assert_eq!(c, 400, "{mode} {t:?} {lang}");
    }
    let (c, _) = text(&d, "improve", &"a".repeat(4001), "en").await;
    assert_eq!(c, 400);
    assert!(d.fake.seen.lock().unwrap().is_empty());
}
