//! Scenes, go live, profile, key, pin screens, closing OBS: against the fake OBS and a recording runner.

mod common;

use artlab_server::live::cmd::{Output, RecordingRunner};
use artlab_server::live::obs::{self, Obs};
use artlab_server::live::scenes;
use common::{room, FakeObs, Room};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// A room connected to a fake OBS, with only the connection running (no ticker, no loops).
async fn connected() -> (FakeObs, Room) {
    let fake = FakeObs::start(None).await;
    let r = room(&fake.addr, true, false).await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    fake.requests.lock().unwrap().clear(); // the wait above asked for a status
    (fake, r)
}

fn not_live(fake: &FakeObs) {
    fake.answer("GetStreamStatus", json!({"outputActive": false}));
}

#[tokio::test]
async fn status_has_the_stream_state_but_never_the_key() {
    let fake = FakeObs::start(None).await;
    fake.answer("GetStreamStatus", json!({"outputActive": true, "outputReconnecting": false, "outputTimecode": "01:02:03.456"}));
    fake.answer(
        "GetRecordStatus",
        json!({"outputActive": true, "outputTimecode": "00:00:09.000"}),
    );
    fake.answer(
        "GetCurrentProgramScene",
        json!({"currentProgramSceneName": "Stream"}),
    );
    fake.answer(
        "GetSceneList",
        json!({"scenes": [
        {"sceneIndex": 0, "sceneName": "Just talking"}, {"sceneIndex": 2, "sceneName": "Stream"},
        {"sceneIndex": 1, "sceneName": "Screen and mic"}]}),
    );
    fake.answer(
        "GetProfileList",
        json!({"currentProfileName": "Twitch", "profiles": ["Twitch", "Main"]}),
    );
    fake.answer(
        "GetStreamServiceSettings",
        json!({"streamServiceSettings": {"service": "Twitch", "key": "live_TOPSECRETKEY"}}),
    );
    let r = room(&fake.addr, true, false).await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    let s = r.status().await;
    assert_eq!(s["live"], true);
    assert_eq!(s["live_time"], "01:02:03");
    assert_eq!(s["rec"], true);
    assert_eq!(s["rec_time"], "00:00:09");
    assert_eq!(s["scene"], "Stream");
    assert_eq!(s["scenes"], json!(["Stream", "Just talking"])); // top first, merged scene hidden
    assert_eq!(s["profile"], "Twitch");
    assert_eq!(s["profiles"], json!(["Twitch", "Main"]));
    assert_eq!(s["service"], "Twitch");
    assert_eq!(s["key_set"], true);
    assert!(!s.to_string().contains("TOPSECRET"));
    // scenes, profiles and key are cached: a second status does not ask again
    let n = fake.of("GetSceneList").len();
    r.status().await;
    assert_eq!(fake.of("GetSceneList").len(), n);
}

#[tokio::test]
async fn go_live_end_live_and_record_send_one_request_each() {
    let (fake, r) = connected().await;
    for k in ["StartStream", "StopStream", "StartRecord", "StopRecord"] {
        fake.answer(k, json!({}));
    }
    for (action, text) in [
        ("go_live", "Going live..."),
        ("end_live", "Live ended."),
        ("rec_on", "Recording started."),
        ("rec_off", "Recording saved in Videos/OBS."),
    ] {
        let (code, body) = r.post("/api/live/stream", json!({"action": action})).await;
        assert_eq!((code, body["text"].as_str()), (200, Some(text)));
    }
    // after End the server asks GetStreamStatus to close OBS soon; only the actions count here
    let actions: Vec<String> = fake
        .kinds()
        .into_iter()
        .filter(|k| !k.starts_with("Get"))
        .collect();
    assert_eq!(
        actions,
        ["StartStream", "StopStream", "StartRecord", "StopRecord"]
    );
    assert_eq!(
        r.post("/api/live/stream", json!({"action": "boom"}))
            .await
            .0,
        400
    );
}

#[tokio::test]
async fn actions_say_so_when_obs_is_closed() {
    let r = room("127.0.0.1:1", true, false).await;
    let (code, body) = r
        .post("/api/live/stream", json!({"action": "go_live"}))
        .await;
    assert_eq!(code, 409);
    assert_eq!(body["error"], "OBS is not open. Start OBS first.");
}

#[tokio::test]
async fn scene_switch_sends_the_scene_name() {
    let (fake, r) = connected().await;
    fake.answer("SetCurrentProgramScene", json!({}));
    assert_eq!(
        r.post("/api/live/scene", json!({"name": "Side Screen"}))
            .await
            .0,
        200
    );
    assert_eq!(
        fake.of("SetCurrentProgramScene")[0]["requestData"],
        json!({"sceneName": "Side Screen"})
    );
    assert_eq!(r.post("/api/live/scene", json!({"name": " "})).await.0, 400);
    assert_eq!(fake.of("SetCurrentProgramScene").len(), 1);
}

#[tokio::test]
async fn profile_switch_fits_only_the_captures_and_is_refused_while_live() {
    let (fake, r) = connected().await;
    for (k, v) in [
        ("SetCurrentProfile", json!({})),
        ("SetSceneItemTransform", json!({})),
        (
            "GetVideoSettings",
            json!({"baseWidth": 1920, "baseHeight": 1080}),
        ),
        (
            "GetSceneList",
            json!({"scenes": [{"sceneName": "Stream"}, {"sceneName": "Terminal"}]}),
        ),
        (
            "GetSceneItemList:Stream",
            json!({"sceneItems": [
            {"inputKind": "xshm_input", "sceneItemId": 5}, {"inputKind": "image_source", "sceneItemId": 6}]}),
        ),
        (
            "GetSceneItemList:Terminal",
            json!({"sceneItems": [{"inputKind": "xcomposite_input", "sceneItemId": 9}]}),
        ),
    ] {
        fake.answer(k, v);
    }
    fake.answer("GetStreamStatus", json!({"outputActive": true}));
    let (code, _) = r
        .post("/api/live/profile", json!({"name": "YouTube"}))
        .await;
    assert_eq!(code, 409);
    assert!(fake.of("SetCurrentProfile").is_empty());

    not_live(&fake);
    fake.requests.lock().unwrap().clear();
    let (code, body) = r
        .post("/api/live/profile", json!({"name": "YouTube"}))
        .await;
    assert_eq!(
        (code, body["text"].as_str()),
        (200, Some("Switched profile to YouTube."))
    );
    assert_eq!(
        fake.kinds(),
        [
            "GetStreamStatus",
            "SetCurrentProfile",
            "GetVideoSettings",
            "GetSceneList",
            "GetSceneItemList",
            "SetSceneItemTransform",
            "GetSceneItemList",
            "SetSceneItemTransform"
        ]
    );
    let sets = fake.of("SetSceneItemTransform");
    let want = |scene: &str, id: i64| {
        json!({"sceneName": scene, "sceneItemId": id, "sceneItemTransform": {
        "positionX": 0, "positionY": 0, "alignment": 5, "boundsType": "OBS_BOUNDS_SCALE_INNER",
        "boundsAlignment": 0, "boundsWidth": 1920, "boundsHeight": 1080}})
    };
    assert_eq!(sets[0]["requestData"], want("Stream", 5));
    assert_eq!(sets[1]["requestData"], want("Terminal", 9));
}

#[tokio::test]
async fn stream_key_goes_to_obs_only() {
    let (fake, r) = connected().await;
    fake.answer("SetStreamServiceSettings", json!({}));
    fake.answer(
        "GetStreamServiceSettings",
        json!({"streamServiceSettings": {"service": "YouTube - RTMPS"}}),
    );
    let (code, body) = r.post("/api/live/key", json!({"key": "short"})).await;
    assert_eq!(
        (code, body["error"].as_str()),
        (400, Some("That does not look like a stream key."))
    );
    // a wrong type is refused without echoing what was sent
    let (code, body) = r
        .post("/api/live/key", json!({"key": 1234567890123u64}))
        .await;
    assert_eq!(code, 400);
    assert!(!body.to_string().contains("1234567890123"));
    assert!(fake.of("SetStreamServiceSettings").is_empty());

    // the shape live_ means Twitch, whatever OBS has now
    let (code, body) = r
        .post("/api/live/key", json!({"key": "live_0123456789abcdef"}))
        .await;
    assert_eq!((code, body.clone()), (200, json!({"service": "Twitch"})));
    assert!(!body.to_string().contains("0123456789"));
    assert_eq!(
        fake.of("SetStreamServiceSettings")[0]["requestData"],
        json!({
        "streamServiceType": "rtmp_common",
        "streamServiceSettings": {"service": "Twitch", "server": "rtmp://ingest.global-contribute.live-video.net/app", "key": "live_0123456789abcdef"}})
    );
    // any other key goes to YouTube while OBS has YouTube
    let (_, body) = r
        .post("/api/live/key", json!({"key": "abcd-efgh-ijkl-mnop"}))
        .await;
    assert_eq!(body["service"], "YouTube");
    assert_eq!(
        fake.of("SetStreamServiceSettings")[1]["requestData"]["streamServiceSettings"]["service"],
        "YouTube - RTMPS"
    );
}

#[tokio::test]
async fn close_is_refused_while_live_and_otherwise_closes_in_the_background() {
    let (fake, r) = connected().await;
    fake.answer("GetStreamStatus", json!({"outputActive": true}));
    let (code, body) = r.post("/api/live/obs", json!({"action": "close"})).await;
    assert_eq!(
        (code, body["error"].as_str()),
        (409, Some("You are live. End the live first."))
    );
    assert!(r.runner.calls().iter().all(|c| c[0] == "pgrep"));

    not_live(&fake);
    let (code, body) = r.post("/api/live/obs", json!({"action": "close"})).await;
    assert_eq!(
        (code, body["text"].as_str()),
        (200, Some("OBS is closing."))
    );
    for _ in 0..100 {
        if r.runner.calls().iter().any(|c| c[0] == "pkill") {
            return; // no tray menu in the fake: SIGINT
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("OBS was never asked to close");
}

#[tokio::test]
async fn obs_window_starts_the_launcher_without_the_tray_flag() {
    let r = room("127.0.0.1:1", true, false).await;
    assert_eq!(
        r.post("/api/live/obs", json!({"action": "window"})).await.0,
        200
    );
    assert_eq!(r.runner.calls().last().unwrap(), &["/opt/obs"]);
}

// ---- pin_screens ------------------------------------------------------------------------------

fn screen_of() -> BTreeMap<String, String> {
    [("Game Screen", "DP-6"), ("Second Screen", "DP-1-4")]
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .into()
}

async fn obs_for(fake: &FakeObs) -> Arc<Obs> {
    let obs = Arc::new(Obs::new());
    let alive = Arc::new(AtomicBool::new(true));
    let runner = Arc::new(RecordingRunner::new(move |_| Output {
        ok: alive.load(Ordering::SeqCst),
        stdout: String::new(),
    }));
    tokio::spawn(obs.clone().run(fake.addr.clone(), "none".into(), runner));
    for _ in 0..100 {
        if obs.up() {
            return obs;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no connection");
}

#[tokio::test]
async fn pin_screens_sets_only_the_numbers_that_changed() {
    let fake = FakeObs::start(None).await;
    // OBS numbered the game screen 1 and the second screen 0 (a game made the game screen primary)
    fake.answer(
        "GetInputPropertiesListPropertyItems",
        json!({"propertyItems": [
        {"itemName": "DP-1-4 (2560x1440 @ 3440,0)", "itemValue": 0},
        {"itemName": "DP-6 (3440x1440 @ 0,0)", "itemValue": 1},
        {"itemName": "not a screen", "itemValue": 7}]}),
    );
    fake.answer(
        "GetInputSettings:Game Screen",
        json!({"inputSettings": {"screen": 0}}),
    );
    fake.answer(
        "GetInputSettings:Second Screen",
        json!({"inputSettings": {"screen": 0}}),
    );
    fake.answer("SetInputSettings", json!({}));
    let obs = obs_for(&fake).await;

    let moved = obs::pin_screens(&obs, &screen_of()).await.unwrap();
    assert_eq!(moved, BTreeMap::from([("Game Screen".to_string(), 1)]));
    let sets = fake.of("SetInputSettings");
    assert_eq!(sets.len(), 1);
    assert_eq!(
        sets[0]["requestData"],
        json!({"inputName": "Game Screen", "inputSettings": {"screen": 1}})
    );

    // now OBS has them right: a second round sets nothing
    fake.answer(
        "GetInputSettings:Game Screen",
        json!({"inputSettings": {"screen": 1}}),
    );
    assert!(obs::pin_screens(&obs, &screen_of())
        .await
        .unwrap()
        .is_empty());
    assert_eq!(fake.of("SetInputSettings").len(), 1);

    // a connector OBS does not list is left alone
    fake.answer(
        "GetInputPropertiesListPropertyItems",
        json!({"propertyItems": []}),
    );
    assert!(obs::pin_screens(&obs, &screen_of())
        .await
        .unwrap()
        .is_empty());
}

// ---- closing OBS ------------------------------------------------------------------------------

const LAYOUT: &str = "(uint32 4, (0, {'children-display': <'submenu'>}, [<(1, {'label': <'Hide'>, 'enabled': <true>}, @av [])>, \
    <(3, {'label': <'Show'>}, @av [])>, <(7, {'label': <'Exit'>}, @av [])>]))";

/// A fake desktop: OBS (pid 4242) with a tray item on bus :1.55; it vanishes when the item with `exit_id` is clicked.
fn desktop(
    tray: bool,
    exits_on_sigint: bool,
    exit_works: bool,
) -> (Arc<RecordingRunner>, Arc<AtomicBool>) {
    let gone = Arc::new(AtomicBool::new(false));
    let g = gone.clone();
    let runner = Arc::new(RecordingRunner::new(move |a| {
        let s = |t: &str| Output {
            ok: true,
            stdout: t.to_string(),
        };
        match a[0].as_str() {
            "pgrep" if g.load(Ordering::SeqCst) => Output::default(),
            "pgrep" => s("4242\n"),
            "qdbus6" if a[1] == "org.kde.StatusNotifierWatcher" && tray => {
                s(":1.9/StatusNotifierItem :1.55/StatusNotifierItem\n")
            }
            "qdbus6" if a.get(4).map(String::as_str) == Some(":1.9") => s("1111\n"),
            "qdbus6" if a.get(4).map(String::as_str) == Some(":1.55") => s("4242\n"),
            "gdbus" if a.contains(&"com.canonical.dbusmenu.GetLayout".to_string()) => s(LAYOUT),
            "gdbus" => {
                if exit_works && a.contains(&"7".to_string()) {
                    g.store(true, Ordering::SeqCst); // Exit clicked
                }
                s("()")
            }
            "pkill" => {
                if exits_on_sigint {
                    g.store(true, Ordering::SeqCst);
                }
                s("")
            }
            _ => Output::default(),
        }
    }));
    (runner, gone)
}

fn names(r: &RecordingRunner, prog: &str) -> Vec<Vec<String>> {
    r.calls().into_iter().filter(|c| c[0] == prog).collect()
}

#[tokio::test]
async fn quit_shows_the_window_then_uses_the_tray_exit_and_never_sigint() {
    let (runner, _) = desktop(true, false, true);
    assert!(obs::quit_obs(runner.as_ref(), Duration::from_millis(1)).await);
    let clicks: Vec<String> = names(&runner, "gdbus")
        .iter()
        .filter(|c| c.contains(&"com.canonical.dbusmenu.Event".to_string()))
        .map(|c| c[c.iter().position(|x| x == "--").unwrap() + 1].clone())
        .collect();
    assert_eq!(clicks, ["3", "7"]); // Show, then Exit
    assert!(names(&runner, "pkill").is_empty());
}

#[tokio::test]
async fn quit_without_a_tray_menu_falls_back_to_one_sigint() {
    let (runner, _) = desktop(false, true, true);
    assert!(obs::quit_obs(runner.as_ref(), Duration::from_millis(1)).await);
    assert_eq!(names(&runner, "pkill"), [["pkill", "-INT", "-x", "obs"]]);
}

#[tokio::test]
async fn quit_that_does_not_work_ends_with_sigint_as_the_last_try_and_says_no() {
    let (runner, _) = desktop(true, false, false);
    assert!(!obs::quit_obs(runner.as_ref(), Duration::from_millis(1)).await);
    assert_eq!(names(&runner, "pkill"), [["pkill", "-INT", "-x", "obs"]]);
    // never a kill
    assert!(runner
        .calls()
        .iter()
        .all(|c| c[0] != "kill" && !c.contains(&"-9".to_string())));
}

#[tokio::test]
async fn owner_file_decides_who_runs_the_loops() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = artlab_server::config::Config::default();
    cfg.live.state_dir = dir.path().to_string_lossy().into_owned();
    let live = artlab_server::live::LiveState::build(
        &cfg,
        Arc::new(RecordingRunner::new(|_| Output::default())),
    );
    assert!(live.owns_loops()); // no file: Art Lab runs them
    std::fs::write(dir.path().join("owner"), "other_app\n").unwrap();
    assert!(!live.owns_loops());
    std::fs::write(dir.path().join("owner"), "art_lab\n").unwrap();
    assert!(live.owns_loops());
}

#[tokio::test]
async fn background_round_pins_screens() {
    let (fake, r) = connected().await;
    fake.answer(
        "GetInputPropertiesListPropertyItems",
        json!({"propertyItems": [{"itemName": "DP-6 (3440x1440 @ 0,0)", "itemValue": 1}]}),
    );
    fake.answer(
        "GetInputSettings:Game Screen",
        json!({"inputSettings": {"screen": 0}}),
    );
    fake.answer("SetInputSettings", json!({}));
    fake.answer("GetStreamStatus", json!({"outputActive": false}));
    fake.answer("GetRecordStatus", json!({"outputActive": false}));
    let mut after = obs::AfterLive::default();
    scenes::background_round(&r.live, &mut after).await;
    let sets = fake.of("SetInputSettings");
    assert_eq!(sets.len(), 1);
    assert_eq!(
        sets[0]["requestData"]["inputSettings"],
        json!({"screen": 1})
    );
}

// ---- Stream and Window, Screen setup ----------------------------------------------------------------

const WMCTRL: &str = "0x02000003 -1 plasmashell.plasmashell  host    Desktop @ QRect(0,0 6000x1440)
0x04a00007  0 okular.okular         host    Art Lab: the plan  ·  Okular
0x05200004  0 obs.obs               host    OBS 32.0.1 - Profile: Twitch
0x06400010  0 Navigator.firefox     host    A  page   with  spaces
";

/// A connected room whose state files go to a temporary folder.
async fn connected_in(dir: &std::path::Path) -> (FakeObs, Room) {
    let fake = FakeObs::start(None).await;
    let d = dir.to_string_lossy().into_owned();
    let r = common::room_with(&fake.addr, true, false, move |c| c.live.state_dir = d).await;
    r.alive.store(true, Ordering::SeqCst);
    r.wait_status("running").await;
    r.script
        .lock()
        .unwrap()
        .push(("wmctrl -lx".into(), WMCTRL.into()));
    fake.requests.lock().unwrap().clear();
    (fake, r)
}

async fn get(r: &Room, path: &str) -> (u16, serde_json::Value) {
    let res = r
        .http
        .get(format!("{}{path}", r.base))
        .send()
        .await
        .unwrap();
    (res.status().as_u16(), res.json().await.unwrap())
}

#[test]
fn the_window_list_leaves_out_panels_and_obs() {
    let w = scenes::parse_windows(WMCTRL);
    assert_eq!(w.len(), 2);
    assert_eq!(
        (w[0].id.as_str(), w[0].app.as_str(), w[0].title.as_str()),
        ("0x04a00007", "okular", "Art Lab: the plan  ·  Okular")
    );
    assert_eq!(w[1].app, "firefox");
    assert_eq!(w[1].title, "A  page   with  spaces"); // the title keeps its own spaces
    assert!(scenes::parse_windows("garbage\n\n").is_empty());
}

#[tokio::test]
async fn window_lists_the_windows_and_shows_the_picked_one() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, r) = connected_in(dir.path()).await;
    // OBS shows Okular now: its id 0x04a00007 is 77594631
    fake.answer(
        "GetInputSettings:Shown window",
        json!({"inputSettings": {"capture_window": "77594631\r\nold title\r\nokular"}}),
    );
    let (code, body) = get(&r, "/api/live/windows").await;
    assert_eq!(code, 200);
    assert_eq!(body["shown"], "0x04a00007");
    assert_eq!(body["windows"].as_array().unwrap().len(), 2);

    fake.answer("SetInputSettings", json!({}));
    fake.answer("SetCurrentProgramScene", json!({}));
    let (code, _) = r
        .post("/api/live/window", json!({"id": "0x06400010"}))
        .await;
    assert_eq!(code, 200);
    assert_eq!(
        fake.of("SetInputSettings")[0]["requestData"],
        json!({"inputName": "Shown window", "inputSettings": {
            "capture_window": "104857616\r\nA  page   with  spaces\r\nfirefox", "cut_top": 0}})
    );
    assert_eq!(
        fake.of("SetCurrentProgramScene")[0]["requestData"],
        json!({"sceneName": "Show window"})
    );
    // Okular's toolbar is cut off
    r.post("/api/live/window", json!({"id": "0x04a00007"}))
        .await;
    assert_eq!(
        fake.of("SetInputSettings")[1]["requestData"]["inputSettings"]["cut_top"],
        76
    );
    // a closed window or OBS itself: refused, nothing sent
    for id in ["0x0badbeef", "0x05200004", "nonsense"] {
        let (code, body) = r.post("/api/live/window", json!({"id": id})).await;
        assert_eq!(code, 400);
        assert_eq!(body["error"], "That window is closed.");
    }
    assert_eq!(fake.of("SetInputSettings").len(), 2);
}

#[tokio::test]
async fn screen_setup_streams_the_picked_monitor_and_remembers_it() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, r) = connected_in(dir.path()).await;
    fake.answer(
        "GetInputPropertiesListPropertyItems",
        json!({"propertyItems": [
        {"itemName": "DP-1-4 (2560x1440 @ 3440,0)", "itemValue": 0},
        {"itemName": "DP-6 (3440x1440 @ 0,0)", "itemValue": 1}]}),
    );
    let (code, body) = get(&r, "/api/live/screens").await;
    assert_eq!(code, 200);
    assert_eq!(body["streamed"], "DP-6"); // the config's pin until the user picks
    assert_eq!(
        body["screens"][0],
        json!({"connector": "DP-1-4", "name": "Side", "w": 2560, "h": 1440, "x": 3440, "y": 0})
    );

    fake.answer("SetInputSettings", json!({}));
    fake.answer("SetCurrentProgramScene", json!({}));
    let (code, body) = r
        .post("/api/live/screen", json!({"connector": "DP-1-4"}))
        .await;
    assert_eq!(code, 200);
    assert_eq!(body["text"], "Streaming the Side screen.");
    assert_eq!(
        fake.of("SetInputSettings")[0]["requestData"],
        json!({"inputName": "Game Screen", "inputSettings": {"screen": 0, "cut_left": 0, "cut_right": 0}})
    );
    assert_eq!(
        fake.of("SetCurrentProgramScene")[0]["requestData"],
        json!({"sceneName": "Stream"})
    );
    assert_eq!(get(&r, "/api/live/screens").await.1["streamed"], "DP-1-4");
    // the pinning keeps the choice: the game screen capture stays on the second screen
    let map = scenes::screen_map(&r.live);
    assert_eq!(map["Game Screen"], "DP-1-4");
    assert_eq!(map["Second Screen"], "DP-1-4");

    let (code, body) = r
        .post("/api/live/screen", json!({"connector": "HDMI-9"}))
        .await;
    assert_eq!(
        (code, body["error"].as_str()),
        (400, Some("That screen is not connected."))
    );
    assert_eq!(fake.of("SetInputSettings").len(), 1);
}
