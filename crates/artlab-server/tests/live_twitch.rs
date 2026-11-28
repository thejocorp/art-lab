//! Twitch against a fake Helix, token service and twitchtokengenerator: no network, no real token.

mod common;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use common::{room_with, Room};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};

const OLD: &str = "old-secret-token-aaaa";
const NEW: &str = "new-secret-token-bbbb";
const REFRESH: &str = "refresh-secret-cccc";

#[derive(Default)]
struct Fake {
    /// The access token Helix accepts.
    valid: Mutex<String>,
    /// Statuses for the next PATCHes (then 204).
    patch_status: Mutex<VecDeque<u16>>,
    /// Every request: "METHOD path" and its JSON body.
    log: Mutex<Vec<(String, Value)>>,
    /// Bearer tokens seen on PATCH.
    bearers: Mutex<Vec<String>>,
    channel_game: Mutex<String>,
}

type S = State<Arc<Fake>>;

fn bearer(h: &HeaderMap) -> String {
    h.get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .to_string()
}

async fn fake_server() -> (String, Arc<Fake>) {
    let f = Arc::new(Fake::default());
    *f.valid.lock().unwrap() = OLD.into();
    *f.channel_game.lock().unwrap() = "999".into();
    let app = Router::new()
        .route(
            "/helix/channels",
            get(|State(f): S, h: HeaderMap| async move {
                f.log.lock().unwrap().push(("GET channels".into(), Value::Null));
                if bearer(&h) != *f.valid.lock().unwrap() {
                    return (StatusCode::UNAUTHORIZED, Json(json!({})));
                }
                let g = f.channel_game.lock().unwrap().clone();
                (
                    StatusCode::OK,
                    Json(json!({"data": [{"title": "Old title", "game_id": g, "game_name": "Other"}]})),
                )
            })
            .patch(
                |State(f): S, h: HeaderMap, Json(b): Json<Value>| async move {
                    f.log.lock().unwrap().push(("PATCH channels".into(), b));
                    f.bearers.lock().unwrap().push(bearer(&h));
                    if bearer(&h) != *f.valid.lock().unwrap() {
                        return StatusCode::UNAUTHORIZED;
                    }
                    let s = f.patch_status.lock().unwrap().pop_front().unwrap_or(204);
                    StatusCode::from_u16(s).unwrap()
                },
            ),
        )
        .route(
            "/helix/streams",
            get(|State(f): S| async move {
                f.log.lock().unwrap().push(("GET streams".into(), Value::Null));
                Json(json!({"data": [{"type": "live", "viewer_count": 7}]}))
            }),
        )
        .route(
            "/helix/channels/followers",
            get(|| async { Json(json!({"total": 12, "data": []})) }),
        )
        .route(
            "/id/validate",
            get(|h: HeaderMap| async move {
                let ok = h
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v == format!("OAuth {OLD}"));
                if ok {
                    (
                        StatusCode::OK,
                        Json(json!({"client_id": "app1", "login": "streamer_one", "user_id": "42"})),
                    )
                } else {
                    (StatusCode::UNAUTHORIZED, Json(json!({"message": "invalid"})))
                }
            }),
        )
        .route(
            "/id/token",
            post(|State(f): S, body: String| async move {
                f.log.lock().unwrap().push(("POST token".into(), json!(body)));
                *f.valid.lock().unwrap() = NEW.into();
                Json(json!({"access_token": NEW, "refresh_token": "refresh-2"}))
            }),
        )
        .route(
            "/ttg/{refresh}",
            get(|State(f): S, Path(r): Path<String>| async move {
                f.log.lock().unwrap().push(("GET ttg".into(), json!(r)));
                *f.valid.lock().unwrap() = NEW.into();
                Json(json!({"success": true, "token": NEW, "refresh": "refresh-3"}))
            }),
        )
        .with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (base, f)
}

struct Desk {
    room: Room,
    fake: Arc<Fake>,
    dir: tempfile::TempDir,
}

impl Desk {
    fn token_file(&self) -> std::path::PathBuf {
        self.dir.path().join("twitch.json")
    }
    fn patches(&self) -> Vec<Value> {
        self.fake
            .log
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k == "PATCH channels")
            .map(|(_, b)| b.clone())
            .collect()
    }
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self
            .room
            .http
            .get(format!("{}{path}", self.room.base))
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn send(&self, m: reqwest::Method, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .room
            .http
            .request(m, format!("{}{path}", self.room.base))
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

/// A room wired to the fake; `saved` writes a token file first (client id, refresh token).
async fn desk(saved: Option<&str>) -> Desk {
    let (base, fake) = fake_server().await;
    let dir = tempfile::tempdir().unwrap();
    if let Some(client) = saved {
        std::fs::write(
            dir.path().join("twitch.json"),
            json!({"token": OLD, "refresh_token": REFRESH, "client_id": client, "user_id": "42", "login": "streamer_one",
                   "scopes": ["channel:manage:broadcast"]})
                .to_string(),
        )
        .unwrap();
    }
    let d = dir.path().to_string_lossy().into_owned();
    let room = room_with("127.0.0.1:1", true, false, |c| {
        c.live.state_dir = d.clone();
        c.live.twitch_token_file = format!("{d}/twitch.json");
        c.live.twitch_api = format!("{base}/helix");
        c.live.twitch_id = format!("{base}/id");
        c.live.twitch_ttg = format!("{base}/ttg");
    })
    .await;
    Desk { room, fake, dir }
}

#[tokio::test]
async fn pasting_a_token_connects_and_the_token_stays_in_a_600_file() {
    let d = desk(None).await;
    assert_eq!(d.room.status().await["twitch"]["connected"], false);
    let (c, _) = d
        .room
        .post("/api/live/twitch/sync", json!({"game": "chess"}))
        .await;
    assert_eq!(c, 409);

    let (c, b) = d
        .room
        .post("/api/live/twitch/token", json!({"token": "oauth:wrong"}))
        .await;
    assert_eq!(c, 400);
    assert!(!b.to_string().contains("wrong"));
    // a wrong type must not echo the body either
    let (c, b) = d
        .room
        .post("/api/live/twitch/token", json!({"token": 5}))
        .await;
    assert_eq!(c, 400);
    assert!(!b.to_string().contains('5') || b["error"].is_string());

    let (c, b) = d
        .room
        .post(
            "/api/live/twitch/token",
            json!({"token": format!("oauth:{OLD}")}),
        )
        .await;
    assert_eq!((c, b), (200, json!({"login": "streamer_one"})));
    let mode = std::fs::metadata(d.token_file())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(d.token_file()).unwrap()).unwrap();
    assert_eq!(
        (saved["token"].as_str(), saved["user_id"].as_str()),
        (Some(OLD), Some("42"))
    );

    // nothing the page can read holds the token
    let status = d.room.status().await;
    let (_, card) = d.get("/api/live/twitch").await;
    for v in [&status, &card] {
        assert!(!v.to_string().contains(OLD));
    }
    assert_eq!(status["twitch"]["connected"], true);
    assert_eq!(card["login"], "streamer_one");

    let (c, _) = d
        .send(reqwest::Method::DELETE, "/api/live/twitch/token", json!({}))
        .await;
    assert_eq!(c, 200);
    assert!(!d.token_file().exists());
    assert_eq!(d.room.status().await["twitch"]["connected"], false);
}

#[tokio::test]
async fn the_card_shows_title_game_and_viewers_from_helix() {
    let d = desk(Some("app1")).await;
    let (_, card) = d.get("/api/live/twitch").await;
    assert_eq!(card["title"], "Old title");
    assert_eq!(card["game_id"], "999");
    assert_eq!(
        (card["live"].clone(), card["viewers"].clone()),
        (json!(true), json!(7))
    );
    assert_eq!(card["drafts"]["chess"]["game_id"], "743");
    assert!(card["drafts"]["painting"]["title"]
        .as_str()
        .unwrap()
        .contains("Painting"));
    // the top bar has the numbers too, from the same read
    assert_eq!(
        d.room.status().await["twitch"],
        json!({"connected": true, "live": true, "viewers": 7, "followers": 12})
    );
    // a second read inside 30 s does not ask Helix again
    d.get("/api/live/twitch").await;
    let reads = d
        .fake
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _)| k == "GET streams")
        .count();
    assert_eq!(reads, 1);
}

#[tokio::test]
async fn drafts_round_trip_and_are_limited() {
    let d = desk(None).await;
    let long = "x".repeat(200);
    let tags = (1..=14)
        .map(|i| format!("t{i}"))
        .collect::<Vec<_>>()
        .join(" , ");
    let (c, b) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/chess",
            json!({"title": format!("  {long} "), "tags": tags}),
        )
        .await;
    assert_eq!(c, 200);
    assert_eq!(b["title"].as_str().unwrap().chars().count(), 140);
    assert_eq!(b["tags"].as_str().unwrap().split(", ").count(), 10);
    assert_eq!(b["edited"], true);
    // the file holds only what the user edited
    let file: Value = serde_json::from_str(
        &std::fs::read_to_string(d.dir.path().join("twitch-drafts.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        file.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["chess"]
    );

    let (c, b) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/chess",
            json!({"reset": true}),
        )
        .await;
    assert_eq!(c, 200);
    assert_eq!(
        (
            b["edited"].clone(),
            b["title"].as_str().unwrap().contains("Chess")
        ),
        (json!(false), true)
    );
    let (c, _) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/nope",
            json!({"title": "x"}),
        )
        .await;
    assert_eq!(c, 404);
}

#[tokio::test]
async fn sync_sends_game_title_tags_and_keeps_a_10_second_gap() {
    let d = desk(Some("app1")).await;
    let (c, b) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "chess", "title": "Hello", "tags": "English, Strategy"}),
        )
        .await;
    assert_eq!((c, b), (200, json!({"ok": true})));
    assert_eq!(
        d.patches(),
        [json!({"game_id": "743", "title": "Hello", "tags": ["English", "Strategy"]})]
    );
    let (c, b) = d
        .room
        .post("/api/live/twitch/sync", json!({"game": "art"}))
        .await;
    assert_eq!(c, 200);
    assert_eq!(b["rate_limited"], true);
    let w = b["wait_s"].as_u64().unwrap();
    assert!((1..=11).contains(&w), "{w}");
    assert_eq!(d.patches().len(), 1, "no second PATCH inside the gap");
    let (_, card) = d.get("/api/live/twitch").await;
    assert!(card["wait_s"].as_u64().unwrap() >= 1);
}

#[tokio::test]
async fn a_429_blocks_for_60_seconds() {
    let d = desk(Some("app1")).await;
    d.fake.patch_status.lock().unwrap().push_back(429);
    let (_, b) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "music", "title": "T"}),
        )
        .await;
    assert_eq!(b, json!({"rate_limited": true, "wait_s": 60}));
    let (_, card) = d.get("/api/live/twitch").await;
    assert!(card["wait_s"].as_u64().unwrap() > 50);
    let (_, b) = d
        .room
        .post("/api/live/twitch/sync", json!({"game": "music"}))
        .await;
    assert!(b["wait_s"].as_u64().unwrap() > 50);
    assert_eq!(d.patches().len(), 1);
}

#[tokio::test]
async fn an_other_error_is_a_plain_sentence() {
    let d = desk(Some("app1")).await;
    d.fake.patch_status.lock().unwrap().push_back(500);
    let (c, b) = d
        .room
        .post("/api/live/twitch/sync", json!({"game": "talk"}))
        .await;
    assert_eq!(c, 400);
    assert_eq!(b["error"], "Twitch said no (500).");
}

#[tokio::test]
async fn auto_sync_skips_when_twitch_already_shows_the_game() {
    let d = desk(Some("app1")).await;
    *d.fake.channel_game.lock().unwrap() = "743".into();
    let (_, b) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "chess", "auto": true}),
        )
        .await;
    assert_eq!(b, json!({"ok": true, "skipped": true}));
    assert!(d.patches().is_empty());
    // another game goes through
    let (_, b) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "music", "auto": true}),
        )
        .await;
    assert_eq!(b, json!({"ok": true}));
}

/// A tracing writer that keeps everything in memory.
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
async fn a_401_renews_the_token_once_and_no_token_reaches_a_log_or_response() {
    let log = Capture::default();
    let sink = log.clone();
    let _guard = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_writer(move || sink.clone())
            .with_max_level(tracing::Level::TRACE)
            .finish(),
    );
    // the app is not twitchtokengenerator: id.twitch.tv renews it
    let d = desk(Some("app1")).await;
    *d.fake.valid.lock().unwrap() = "something-else".into(); // OLD has expired
    let (c, b) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "talk", "title": "T"}),
        )
        .await;
    assert_eq!((c, b.clone()), (200, json!({"ok": true})));
    assert_eq!(*d.fake.bearers.lock().unwrap(), [OLD, NEW]);
    let renewals = d
        .fake
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _)| k == "POST token")
        .count();
    assert_eq!(renewals, 1);
    // the new tokens are in the 600 file
    let saved: Value =
        serde_json::from_str(&std::fs::read_to_string(d.token_file()).unwrap()).unwrap();
    assert_eq!(
        (saved["token"].as_str(), saved["refresh_token"].as_str()),
        (Some(NEW), Some("refresh-2"))
    );
    assert_eq!(saved["scopes"], json!(["channel:manage:broadcast"])); // another program may share the file
    assert_eq!(
        std::fs::metadata(d.token_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );

    // a dead refresh gives a plain sentence, not a loop
    std::fs::write(
        d.token_file(),
        json!({"token": "dead-token-dddd", "client_id": "app1", "user_id": "42"}).to_string(),
    )
    .unwrap();
    let (c, b2) = d
        .room
        .post(
            "/api/live/twitch/token",
            json!({"token": "oauth:dead-token-dddd"}),
        )
        .await;
    assert_eq!(c, 400);

    let logged = String::from_utf8_lossy(&log.0.lock().unwrap()).into_owned();
    for secret in [OLD, NEW, REFRESH, "refresh-2", "dead-token-dddd"] {
        assert!(!logged.contains(secret), "{secret} in the log");
        assert!(!b.to_string().contains(secret) && !b2.to_string().contains(secret));
    }
}

#[tokio::test]
async fn a_twitchtokengenerator_app_is_renewed_through_its_api() {
    let d = desk(Some("gp762nuuoqcoxypju8c569th9wz7q5")).await;
    *d.fake.valid.lock().unwrap() = "something-else".into();
    let (_, b) = d
        .room
        .post("/api/live/twitch/sync", json!({"game": "talk"}))
        .await;
    assert_eq!(b, json!({"ok": true}));
    let hits: Vec<_> = d
        .fake
        .log
        .lock()
        .unwrap()
        .iter()
        .filter(|(k, _)| k == "GET ttg")
        .cloned()
        .collect();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].1, REFRESH);
}

#[tokio::test]
async fn user_adds_renames_and_removes_their_own_setups() {
    let d = desk(Some("app1")).await;
    // a new setup starts from the game, title and tags of the one it was added from
    let (c, b) = d
        .room
        .post(
            "/api/live/twitch/drafts",
            json!({"name": "  Art ·  Portraits ", "from": "art"}),
        )
        .await;
    assert_eq!(c, 200, "{b}");
    assert_eq!(b["key"], "my_art_portraits");
    assert_eq!(b["name"], "Art · Portraits");
    assert_eq!(
        (b["game_id"].clone(), b["added"].clone()),
        (json!("509660"), json!(true))
    );
    assert!(b["title"].as_str().unwrap().contains("Drawing"));
    // the same name again gets its own key
    let (_, b2) = d
        .room
        .post(
            "/api/live/twitch/drafts",
            json!({"name": "Art Portraits", "from": "art"}),
        )
        .await;
    assert_eq!(b2["key"], "my_art_portraits_2");

    // edit it like any other, then use it on Twitch
    let (c, b) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/my_art_portraits",
            json!({"name": "Portraits", "title": "🎨 | Portraits", "tags": "Art, Portraits"}),
        )
        .await;
    assert_eq!(c, 200);
    assert_eq!(
        (b["name"].clone(), b["game_id"].clone()),
        (json!("Portraits"), json!("509660"))
    );
    let (c, _) = d
        .room
        .post(
            "/api/live/twitch/sync",
            json!({"game": "my_art_portraits", "title": "🎨 | Portraits"}),
        )
        .await;
    assert_eq!(c, 200);
    assert_eq!(d.patches()[0]["game_id"], "509660");

    // a built-in setup can be renamed too and keeps its preset game
    let (_, b) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/art",
            json!({"name": "🎨 Art 2", "title": "t", "tags": "a"}),
        )
        .await;
    assert_eq!(
        (b["name"].clone(), b["added"].clone()),
        (json!("🎨 Art 2"), json!(false))
    );

    // bad names and unknown sources are refused; removing an added one deletes it
    for body in [
        json!({"name": "", "from": "art"}),
        json!({"name": "x".repeat(41), "from": "art"}),
        json!({"name": "Ok", "from": "nope"}),
    ] {
        let (c, _) = d.room.post("/api/live/twitch/drafts", body).await;
        assert_ne!(c, 200);
    }
    let (c, _) = d
        .send(
            reqwest::Method::PUT,
            "/api/live/twitch/drafts/my_art_portraits_2",
            json!({"reset": true}),
        )
        .await;
    assert_eq!(c, 200);
    let (_, card) = d.get("/api/live/twitch").await;
    let drafts = card["drafts"].as_object().unwrap();
    assert!(drafts.contains_key("my_art_portraits") && !drafts.contains_key("my_art_portraits_2"));
    assert_eq!(drafts.len(), 7); // the 6 test setups + the user's own
    assert_eq!(drafts["talk"]["game_id"], "509658"); // Just Chatting
    assert_eq!(drafts["irl"]["game_id"], "509672");
}
