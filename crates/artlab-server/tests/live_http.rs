//! The Live room's HTTP face: guard, status, start OBS, events.

mod common;

use common::{room, FakeObs, Room};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::time::Duration;

#[tokio::test]
async fn status_closed_starting_running() {
    // nothing listens on this address: OBS "starts" but never answers
    let dead = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead.local_addr().unwrap().to_string();
    drop(dead);
    let r = room(&dead_addr, true, true).await;
    let mut status = r.status().await;
    // the break music folder sits under the home of whoever runs the test
    let from = status["music"]
        .as_object_mut()
        .unwrap()
        .remove("playing_from")
        .unwrap();
    assert!(
        from.as_str().unwrap().ends_with("/Music/Break music"),
        "{from}"
    );
    assert_eq!(
        status,
        json!({"obs": "closed", "music": {"on": false, "stream_db": -8.0, "pc": false, "now": "", "shuffle": true, "song_started_ms": 0, "song_length_s": 0.0}, "twitch": {"connected": false, "live": false, "viewers": 0, "followers": 0}})
    );
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("starting").await;

    let fake = FakeObs::start(None).await;
    let r = room(&fake.addr, true, true).await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
}

#[tokio::test]
async fn guard_refuses_other_hosts_origins_sites_and_unknown_peers() {
    let r = room("127.0.0.1:1", true, true).await;
    let url = format!("{}/api/live/status", r.base);
    let code =
        |req: reqwest::RequestBuilder| async move { req.send().await.unwrap().status().as_u16() };
    assert_eq!(code(r.http.get(&url)).await, 200);
    let origin = format!("http://127.0.0.1:{}", r.port);
    assert_eq!(
        code(
            r.http
                .get(&url)
                .header("origin", &origin)
                .header("sec-fetch-site", "same-origin")
        )
        .await,
        200
    );
    assert_eq!(code(r.http.get(&url).header("host", "evil.com")).await, 403);
    assert_eq!(
        code(r.http.get(&url).header("host", "192.168.1.20:8642")).await,
        403
    );
    assert_eq!(
        code(r.http.get(&url).header("origin", "https://evil.com")).await,
        403
    );
    assert_eq!(
        code(r.http.get(&url).header("sec-fetch-site", "cross-site")).await,
        403
    );
    assert_eq!(
        code(r.http.get(&url).header("sec-fetch-site", "same-site")).await,
        403
    );
    let post = format!("{}/api/live/obs", r.base);
    assert_eq!(
        code(
            r.http
                .post(&post)
                .header("origin", "https://evil.com")
                .json(&json!({"action": "start"}))
        )
        .await,
        403
    );
    // the connect loop runs pgrep by itself; a refused POST must not have started OBS
    assert!(r.runner.calls().iter().all(|c| c[0] == "pgrep"));
    let body: Value = r
        .http
        .get(&url)
        .header("host", "evil.com")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(body["error"].is_string());

    // served without peer addresses: the guard fails closed
    let blind = room("127.0.0.1:1", false, true).await;
    assert_eq!(
        code(blind.http.get(format!("{}/api/live/status", blind.base))).await,
        403
    );
}

#[tokio::test]
async fn start_obs_launches_in_the_tray_once() {
    let r = room("127.0.0.1:1", true, true).await;
    let post = |a: &'static str| {
        let req = r
            .http
            .post(format!("{}/api/live/obs", r.base))
            .json(&json!({ "action": a }));
        async move { req.send().await.unwrap() }
    };
    let res = post("start").await;
    assert_eq!(res.status(), 200);
    assert_eq!(
        res.json::<Value>().await.unwrap()["text"],
        "OBS is starting in the tray."
    );
    let spawned = |r: &Room| {
        r.runner
            .calls()
            .into_iter()
            .filter(|c| c[0] == "/opt/obs")
            .collect::<Vec<_>>()
    };
    assert_eq!(
        spawned(&r),
        vec![vec![
            "/opt/obs".to_string(),
            "--minimize-to-tray".to_string()
        ]]
    );
    // OBS already runs: no second start
    r.alive.store(true, Ordering::SeqCst);
    assert_eq!(post("start").await.status(), 200);
    assert_eq!(spawned(&r).len(), 1);
    assert_eq!(post("explode").await.status(), 400);
}

#[tokio::test]
async fn events_open_with_the_status() {
    let r = room("127.0.0.1:1", true, true).await;
    let res = r
        .http
        .get(format!("{}/api/live/events", r.base))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let mut s = res.bytes_stream();
    let mut text = String::new();
    while !text.contains(r#""obs":"closed""#) {
        let chunk = tokio::time::timeout(Duration::from_secs(2), s.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        text.push_str(&String::from_utf8_lossy(&chunk));
    }
    // the build id comes first: the open page reloads itself when a deploy changes it
    let hello = text.find("event: hello\ndata: ").expect(&text);
    assert!(hello < text.find("event: status").unwrap(), "{text}");
}
