//! YouTube connect: the user pastes a Google Desktop client, Connect gives Google's consent address (loopback redirect,
//! PKCE S256, a one-time state), and the code that comes back is swapped for a refresh token kept in a 0600 file.
//! Against a fake Google, no network.

mod common;

use axum::{
    extract::{Form, Query},
    http::HeaderMap,
    routing::{get, post, put},
    Json, Router,
};
use base64::Engine;
use common::room_with;
use serde_json::{json, Value};
use sha2::Digest;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Seen<T> = Arc<Mutex<Vec<T>>>;
/// One upload at a time in the whole server process (youtube.rs BUSY): the upload tests take turns.
static UPLOADS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Code "good" gives tokens and refresh token "r1" an access token; anything else is refused like Google does.
/// The upload takes the details, gives a session address and takes the file there.
async fn fake_google() -> (String, Seen<HashMap<String, String>>, Seen<Value>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    let seen: Seen<HashMap<String, String>> = Default::default();
    let ups: Seen<Value> = Default::default();
    let (s, u, u2, b2) = (seen.clone(), ups.clone(), ups.clone(), base.clone());
    let app = Router::new()
        .route(
            "/token",
            post(move |Form(f): Form<HashMap<String, String>>| async move {
                if f.get("grant_type").map(String::as_str) == Some("refresh_token") {
                    return if f.get("refresh_token").map(String::as_str) == Some("r1") {
                        (axum::http::StatusCode::OK, Json(json!({"access_token": "a2", "expires_in": 3599})))
                    } else {
                        (axum::http::StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "error_description": "Token has been expired or revoked."})))
                    };
                }
                let good = f.get("code").map(String::as_str) == Some("good");
                s.lock().unwrap().push(f);
                if good {
                    (axum::http::StatusCode::OK, Json(json!({"access_token": "a1", "refresh_token": "r1", "expires_in": 3599})))
                } else {
                    (axum::http::StatusCode::BAD_REQUEST, Json(json!({"error": "invalid_grant", "error_description": "Bad Request"})))
                }
            }),
        )
        .route(
            "/youtube/v3/channels",
            get(|h: HeaderMap| async move {
                let ok = h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer a1");
                Json(if ok { json!({"items": [{"snippet": {"title": "Test Channel"}}]}) } else { json!({}) })
            }),
        )
        .route(
            "/upload/youtube/v3/videos",
            post(move |Query(q): Query<HashMap<String, String>>, h: HeaderMap, Json(meta): Json<Value>| async move {
                let hv = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                u.lock().unwrap().push(json!({"query": q, "auth": hv("authorization"), "length": hv("x-upload-content-length"), "meta": meta}));
                ([("location", format!("{b2}/session/1"))], "")
            }),
        )
        .route(
            "/session/1",
            put(move |h: HeaderMap, body: axum::body::Bytes| async move {
                let kind = h.get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
                u2.lock().unwrap().push(json!({"put": body.len(), "type": kind}));
                Json(json!({"id": "vid123", "status": {"privacyStatus": "private"}}))
            }),
        );
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (base, seen, ups)
}

#[tokio::test]
async fn user_connects_youtube_once_and_the_login_stays_private() {
    let (g, seen, _) = fake_google().await;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().to_string_lossy().into_owned();
    let room = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.state_dir = d;
        c.live.youtube_auth = format!("{g}/auth");
        c.live.youtube_token = format!("{g}/token");
        c.live.youtube_api = format!("{g}/youtube/v3");
    })
    .await;
    let view = || async {
        room.http
            .get(format!("{}/api/live/youtube", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };
    let id = "123-abc.apps.googleusercontent.com";

    assert_eq!(
        view().await,
        json!({"client": false, "connected": false, "channel": ""})
    );
    assert_eq!(
        room.post("/api/live/youtube/connect", json!({})).await.0,
        400
    ); // no client yet
    for (bad_id, bad_secret) in [
        ("123-abc", "s3cret"),
        (id, ""),
        (id, "two words"),
        ("x\".apps.googleusercontent.com", "s"),
    ] {
        assert_eq!(
            room.post(
                "/api/live/youtube",
                json!({"client_id": bad_id, "client_secret": bad_secret})
            )
            .await
            .0,
            400,
            "{bad_id} {bad_secret}"
        );
    }
    let (code, body) = room
        .post(
            "/api/live/youtube",
            json!({"client_id": format!(" {id} "), "client_secret": "GOCSPX-s3cret"}),
        )
        .await;
    assert_eq!(
        (code, body),
        (
            200,
            json!({"client": true, "connected": false, "channel": ""})
        )
    );

    // Connect: Google's address with the loopback redirect, PKCE S256, offline access and a state
    let (code, body) = room.post("/api/live/youtube/connect", json!({})).await;
    assert_eq!(code, 200, "{body}");
    let url = reqwest::Url::parse(body["url"].as_str().unwrap()).unwrap();
    let q: HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(url.path(), "/auth");
    assert_eq!(q["client_id"], id);
    assert_eq!(
        q["redirect_uri"],
        format!("http://127.0.0.1:{}/", room.port)
    );
    assert_eq!(
        (
            q["response_type"].as_str(),
            q["code_challenge_method"].as_str(),
            q["access_type"].as_str()
        ),
        ("code", "S256", "offline")
    );
    assert!(q["scope"].contains("youtube.upload"));
    let state = q["state"].clone();

    // a wrong state is refused and does not spoil the real one
    assert_eq!(
        room.post(
            "/api/live/youtube/callback",
            json!({"code": "good", "state": "nope"})
        )
        .await
        .0,
        400
    );
    let (code, body) = room
        .post(
            "/api/live/youtube/callback",
            json!({"code": "good", "state": state}),
        )
        .await;
    assert_eq!(
        (code, body),
        (
            200,
            json!({"client": true, "connected": true, "channel": "Test Channel"})
        )
    );
    // the token swap proved the code with the verifier behind the challenge
    let f = seen.lock().unwrap().last().cloned().unwrap();
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(f["code_verifier"].as_bytes()));
    assert_eq!(challenge, q["code_challenge"]);
    assert_eq!(
        (
            f["grant_type"].as_str(),
            f["redirect_uri"].as_str(),
            f["client_secret"].as_str()
        ),
        (
            "authorization_code",
            q["redirect_uri"].as_str(),
            "GOCSPX-s3cret"
        )
    );
    // a state works once; nothing secret ever comes back
    assert_eq!(
        room.post(
            "/api/live/youtube/callback",
            json!({"code": "good", "state": state})
        )
        .await
        .0,
        400
    );
    let v = view().await.to_string();
    assert!(!v.contains("r1") && !v.contains("s3cret"), "{v}");
    let file = dir.path().join("youtube.json");
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // The user said no on Google's page, or Google refused the code: plain sentences, still connected from before
    let state_of = |b: Value| {
        reqwest::Url::parse(b["url"].as_str().unwrap())
            .unwrap()
            .query_pairs()
            .find(|p| p.0 == "state")
            .unwrap()
            .1
            .into_owned()
    };
    let s2 = state_of(room.post("/api/live/youtube/connect", json!({})).await.1);
    let (code, body) = room
        .post(
            "/api/live/youtube/callback",
            json!({"error": "access_denied", "state": s2}),
        )
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("did not allow"), "{body}");
    let s3 = state_of(room.post("/api/live/youtube/connect", json!({})).await.1);
    let (code, body) = room
        .post(
            "/api/live/youtube/callback",
            json!({"code": "stale", "state": s3}),
        )
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("refused the sign-in"), "{body}");
    assert_eq!(view().await["connected"], true);

    assert_eq!(
        room.post("/api/live/youtube", json!({"remove": true}))
            .await
            .1,
        json!({"client": false, "connected": false, "channel": ""})
    );
    assert!(!file.exists());
}

#[tokio::test]
async fn a_finished_reel_goes_up_once_as_a_private_short() {
    let _turn = UPLOADS.lock().await;
    let (g, _, ups) = fake_google().await;
    let (state, reels) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(reels.path().join("Reel_01_EN.mp4"), vec![7u8; 4096]).unwrap();
    // the FR file is missing and a path that leaves the folder is ignored
    let manifest = json!({"reels": [{"reel": 1, "title_en": "Short one", "summary_en": "Why it works", "title_fr": "Court", "summary_fr": "Pourquoi",
        "files": {"EN": {"file": "Reel_01_EN.mp4", "duration": 44.1}, "FR": {"file": "Reel_01_FR.mp4"}, "XX": {"file": "../../etc/passwd"}}}]});
    std::fs::write(
        reels.path().join("reels_manifest.json"),
        manifest.to_string(),
    )
    .unwrap();
    let signed_in = |token: &str| {
        json!({"client_id": "1-a.apps.googleusercontent.com", "client_secret": "s", "refresh_token": token, "channel": "Test Channel"}).to_string()
    };
    std::fs::write(state.path().join("youtube.json"), signed_in("r1")).unwrap();
    let (d, r) = (
        state.path().to_string_lossy().into_owned(),
        reels.path().to_string_lossy().into_owned(),
    );
    let room = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.state_dir = d;
        c.live.reels_dir = r;
        c.live.youtube_token = format!("{g}/token");
        c.live.youtube_upload = format!("{g}/upload/youtube/v3");
    })
    .await;
    let list = || async {
        room.http
            .get(format!("{}/api/live/youtube/reels", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    let l = list().await;
    assert_eq!(l["reels"].as_array().unwrap().len(), 1, "{l}");
    assert_eq!(
        (&l["reels"][0]["title"], &l["reels"][0]["uploaded"]),
        (&json!("Short one"), &Value::Null)
    );
    for bad in [
        json!({"file": "Reel_09_EN.mp4", "title": "x"}),
        json!({"file": "../../etc/passwd", "title": "x"}),
        json!({"file": "Reel_01_EN.mp4", "title": " "}),
        json!({"file": "Reel_01_EN.mp4", "title": "a <b>"}),
    ] {
        assert_eq!(
            room.post("/api/live/youtube/upload", bad.clone()).await.0,
            400,
            "{bad}"
        );
    }
    assert!(ups.lock().unwrap().is_empty());

    let (code, body) = room
        .post(
            "/api/live/youtube/upload",
            json!({"file": "Reel_01_EN.mp4", "title": "Short one", "description": "Why it works"}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    assert_eq!(
        body["studio"],
        "https://studio.youtube.com/video/vid123/edit"
    );
    let u = ups.lock().unwrap().clone();
    assert_eq!(
        (
            u[0]["query"]["uploadType"].as_str(),
            u[0]["auth"].as_str(),
            u[0]["length"].as_str()
        ),
        (Some("resumable"), Some("Bearer a2"), Some("4096"))
    );
    let meta = &u[0]["meta"];
    assert_eq!(meta["status"]["privacyStatus"], "private"); // never public from here
    assert_eq!(meta["snippet"]["description"], "Why it works\n\n#Shorts");
    assert_eq!(meta["snippet"]["defaultLanguage"], "en");
    assert_eq!(u[1], json!({"put": 4096, "type": "video/mp4"}));
    // marked, and not sent twice
    assert_eq!(list().await["reels"][0]["uploaded"], "vid123");
    let (code, body) = room
        .post(
            "/api/live/youtube/upload",
            json!({"file": "Reel_01_EN.mp4", "title": "Short one"}),
        )
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("already"), "{body}");

    // Google ended the login (7 days in test mode): a plain sentence and the card offers Connect again
    std::fs::write(state.path().join("youtube.json"), signed_in("dead")).unwrap();
    let (code, body) = room
        .post(
            "/api/live/youtube/upload",
            json!({"file": "Reel_01_EN.mp4", "title": "Short one"}),
        )
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("Click Connect"), "{body}");
    let v = room
        .http
        .get(format!("{}/api/live/youtube", room.base))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap();
    assert_eq!(v["connected"], false);
    assert_eq!(ups.lock().unwrap().len(), 2); // nothing more went to YouTube
}

#[tokio::test]
async fn a_reel_builder_reel_is_offered_and_goes_up_once() {
    let _turn = UPLOADS.lock().await;
    let (g, _, ups) = fake_google().await;
    let (state, reels) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let at = |name: &str, secs: u64| {
        let f = std::fs::File::create(reels.path().join(name)).unwrap();
        f.set_len(2048).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    at("Reel_20261110_Old_one.mp4", 1_000); // made before reels_built.json: the title comes from the name
    at("Reel_20261111_Boss_fight.mp4", 2_000);
    at(".Reel_20261111_Copying.mp4", 3_000); // still being copied in
    at("Reel_2026_short.mp4", 3_000); // not a Reel Builder name
    std::fs::write(
        state.path().join("reels_built.json"),
        json!({"Reel_20261111_Boss_fight.mp4": {"title": "Boss fight: round 2!", "seconds": 33.0}})
            .to_string(),
    )
    .unwrap();
    std::fs::write(state.path().join("youtube.json"), json!({"client_id": "1-a.apps.googleusercontent.com", "client_secret": "s", "refresh_token": "r1"}).to_string()).unwrap();
    let (d, r) = (
        state.path().to_string_lossy().into_owned(),
        reels.path().to_string_lossy().into_owned(),
    );
    let room = room_with("127.0.0.1:1", true, false, move |c| {
        c.live.state_dir = d;
        c.live.reels_dir = r;
        c.live.youtube_token = format!("{g}/token");
        c.live.youtube_upload = format!("{g}/upload/youtube/v3");
    })
    .await;
    let list = || async {
        room.http
            .get(format!("{}/api/live/youtube/reels", room.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()
    };

    // newest first, with the title it was built with
    let l = list().await;
    let got: Vec<(&str, &str)> = l["reels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| (r["file"].as_str().unwrap(), r["title"].as_str().unwrap()))
        .collect();
    assert_eq!(
        got,
        [
            ("Reel_20261111_Boss_fight.mp4", "Boss fight: round 2!"),
            ("Reel_20261110_Old_one.mp4", "Old one")
        ],
        "{l}"
    );
    assert_eq!(l["reels"][0]["seconds"], 33.0);

    let (code, body) = room
        .post(
            "/api/live/youtube/upload",
            json!({"file": "Reel_20261111_Boss_fight.mp4", "title": "Boss fight: round 2!"}),
        )
        .await;
    assert_eq!(code, 200, "{body}");
    let meta = ups.lock().unwrap()[0]["meta"].clone();
    assert_eq!(meta["status"]["privacyStatus"], "private");
    assert!(
        meta["snippet"].get("defaultLanguage").is_none(),
        "no language of its own: {meta}"
    );
    assert_eq!(list().await["reels"][0]["uploaded"], "vid123");
    let (code, body) = room
        .post(
            "/api/live/youtube/upload",
            json!({"file": "Reel_20261111_Boss_fight.mp4", "title": "Again"}),
        )
        .await;
    assert_eq!(code, 400);
    assert!(body.to_string().contains("already"), "{body}");
    for bad in [".Reel_20261111_Copying.mp4", "Reel_2026_short.mp4"] {
        let (code, body) = room
            .post(
                "/api/live/youtube/upload",
                json!({"file": bad, "title": "x"}),
            )
            .await;
        assert_eq!(
            (code, body["error"].as_str()),
            (400, Some("That reel is not among the finished reels.")),
            "{bad}"
        );
    }
    assert_eq!(ups.lock().unwrap().len(), 2); // one upload: the details and the file
}
