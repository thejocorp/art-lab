//! The OBS client against a fake obs-websocket server.

mod common;

use artlab_server::live::cmd::{Output, RecordingRunner};
use artlab_server::live::obs::{auth_string, Obs, ObsError};
use common::FakeObs;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

fn runner(alive: Arc<AtomicBool>) -> Arc<RecordingRunner> {
    Arc::new(RecordingRunner::new(move |_| Output {
        ok: alive.load(Ordering::SeqCst),
        stdout: String::new(),
    }))
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn start(fake: &FakeObs, pw_file: std::path::PathBuf, alive: Arc<AtomicBool>) -> Arc<Obs> {
    let obs = Arc::new(Obs::new());
    tokio::spawn(obs.clone().run(fake.addr.clone(), pw_file, runner(alive)));
    obs
}

fn up() -> Arc<AtomicBool> {
    Arc::new(AtomicBool::new(true))
}

#[tokio::test]
async fn ten_concurrent_calls_get_their_own_answers() {
    let fake = FakeObs::start(None).await;
    fake.answer("Echo", json!("echo"));
    let obs = start(&fake, "none".into(), up());
    until("connect", || obs.up()).await;
    let calls = (0..10u64).map(|n| {
        let obs = obs.clone();
        // the first calls answer last, so the order of answers is reversed
        tokio::spawn(async move {
            (
                n,
                obs.call("Echo", json!({"n": n, "delay_ms": (10 - n) * 20}))
                    .await,
            )
        })
    });
    for h in calls.collect::<Vec<_>>() {
        let (n, r) = h.await.unwrap();
        assert_eq!(r.unwrap()["n"], n);
    }
    let ids: std::collections::HashSet<String> = fake
        .requests
        .lock()
        .unwrap()
        .iter()
        .map(|r| r["requestId"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids.len(), 10);
}

#[tokio::test]
async fn auth_challenge_is_answered_from_the_password_file() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("config.json");
    std::fs::write(&cfg, r#"{"server_password":"hunter2"}"#).unwrap();
    let fake = FakeObs::start(Some("hunter2")).await;
    let obs = start(&fake, cfg, up());
    until("connect", || obs.up()).await;
    assert_eq!(
        fake.identifies.lock().unwrap()[0].as_deref(),
        Some(auth_string("hunter2", "c2FsdHNhbHQ=", "Y2hhbGxlbmdl").as_str())
    );
}

#[tokio::test]
async fn wrong_password_never_connects() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = dir.path().join("config.json");
    std::fs::write(&cfg, r#"{"server_password":"wrong"}"#).unwrap();
    let fake = FakeObs::start(Some("right")).await;
    let obs = start(&fake, cfg, up());
    until("a try", || !fake.identifies.lock().unwrap().is_empty()).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!obs.up());
}

#[tokio::test]
async fn drop_fails_waiting_calls_and_reconnects_within_two_seconds() {
    let fake = FakeObs::start(None).await;
    let obs = start(&fake, "none".into(), up());
    until("connect", || obs.up()).await;
    let waiting = {
        let obs = obs.clone();
        tokio::spawn(async move { obs.call("Hang", json!({})).await })
    };
    until("request seen", || !fake.requests.lock().unwrap().is_empty()).await;
    fake.drop_connections();
    assert!(matches!(waiting.await.unwrap(), Err(ObsError::Dropped)));
    let t = std::time::Instant::now();
    until("second connection", || {
        fake.connections.load(Ordering::SeqCst) == 2 && obs.up()
    })
    .await;
    assert!(t.elapsed() < Duration::from_secs(2), "{:?}", t.elapsed());
}

#[tokio::test]
async fn refusals_timeouts_and_closed_obs() {
    let fake = FakeObs::start(None).await;
    let mut o = Obs::new();
    o.timeout = Duration::from_millis(300);
    let obs = Arc::new(o);
    assert!(matches!(
        obs.call("GetVersion", json!({})).await,
        Err(ObsError::NotOpen)
    ));
    assert!(obs.safe("GetVersion", json!({})).await.is_none());
    tokio::spawn(
        obs.clone()
            .run(fake.addr.clone(), "none".into(), runner(up())),
    );
    until("connect", || obs.up()).await;
    match obs.call("Nope", json!({})).await {
        Err(ObsError::Refused(why)) => assert_eq!(why, "no such request"),
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        obs.call("Hang", json!({})).await,
        Err(ObsError::Timeout)
    ));
    fake.answer("GetVersion", json!({"obsVersion": "30.2"}));
    assert_eq!(
        obs.call("GetVersion", json!({})).await.unwrap()["obsVersion"],
        "30.2"
    );
}

#[tokio::test]
async fn no_obs_process_means_no_connection() {
    let fake = FakeObs::start(None).await;
    let alive = Arc::new(AtomicBool::new(false));
    let obs = start(&fake, "none".into(), alive.clone());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!obs.up() && !obs.process_running());
    assert_eq!(fake.connections.load(Ordering::SeqCst), 0);
    alive.store(true, Ordering::SeqCst);
    until("connect once OBS runs", || obs.up()).await;
    assert!(obs.process_running());
}

#[tokio::test]
async fn levels_and_events_arrive() {
    let fake = FakeObs::start(None).await;
    let obs = start(&fake, "none".into(), up());
    until("connect", || obs.up()).await;
    let mut ev = obs.subscribe();
    fake.push(
        json!({"op": 5, "d": {"eventType": "InputVolumeMeters", "eventData": {"inputs": [
        {"inputName": "Mic", "inputLevelsMul": [[0.2, 0.1, 0.1]]},
        {"inputName": "Mic FX", "inputLevelsMul": []}]}}}),
    );
    fake.push(json!({"op": 5, "d": {"eventType": "StreamStateChanged", "eventData": {"outputActive": true}}}));
    let e = tokio::time::timeout(Duration::from_secs(2), ev.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(e.kind, "StreamStateChanged");
    assert_eq!(e.data["outputActive"], true);
    let lv = obs.levels();
    assert_eq!(lv["Mic"], -20.0);
    assert_eq!(lv["Mic FX"], -100.0);
    fake.drop_connections();
    until("levels cleared", || obs.levels().is_empty()).await;
}
