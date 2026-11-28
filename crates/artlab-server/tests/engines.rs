//! One engine per job kind: voice jobs open the card with Voice Lab, picture
//! jobs with ComfyUI, never both at once. Real server, the built-in worker for
//! pictures, an HTTP worker played by the test for the voice kinds, fake
//! engines that log every start and stop, the keeper's files in a temp folder.

use artlab_card::signal;
use artlab_card::store::ProcLiveness;
use artlab_core::{
    ChatEngine, EngineError, EngineResult, ImageEngine, OutputImage, Progress, VoiceEngine,
};
use artlab_server::config::Config;
use artlab_server::keeper_gate::PAUSED_FOR_GAME;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x08\0\0\0\x08\x08\x06\0\0\0";
const WAV: &[u8] = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x08\0\0\0\0\0\0\0\0\0\0\0";
const VOICE_KINDS: &str = include_str!("../../../deploy/jobkinds.voice.toml.example");
const VOICE_BUSY: &str = "Waiting for the card: the voice engine is busy";
const IMAGE_BUSY: &str = "Waiting for the card: the image engine is busy";

/// What the fake engines did, in order, and whether both ever held the card together.
#[derive(Default)]
struct Card {
    image_up: AtomicBool,
    voice_up: AtomicBool,
    both_up: AtomicBool,
    log: Mutex<Vec<String>>,
}
impl Card {
    fn note(&self, what: &str) {
        self.log.lock().unwrap().push(what.to_string());
        if self.image_up.load(Ordering::SeqCst) && self.voice_up.load(Ordering::SeqCst) {
            self.both_up.store(true, Ordering::SeqCst);
        }
    }
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

struct FakeChat {
    up: AtomicBool,
    stops: AtomicUsize,
    starts: AtomicUsize,
}
#[async_trait]
impl ChatEngine for FakeChat {
    async fn is_up(&self) -> bool {
        self.up.load(Ordering::SeqCst)
    }
    async fn stop(&self) -> EngineResult<()> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.up.store(false, Ordering::SeqCst);
        Ok(())
    }
    async fn start(&self) -> EngineResult<()> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.up.store(true, Ordering::SeqCst);
        Ok(())
    }
}

struct FakeImage {
    card: Arc<Card>,
    slow: AtomicBool,
    stop_run: AtomicBool,
    runs: AtomicUsize,
}
#[async_trait]
impl ImageEngine for FakeImage {
    async fn is_up(&self) -> bool {
        self.card.image_up.load(Ordering::SeqCst)
    }
    async fn start(&self) -> EngineResult<()> {
        self.card.image_up.store(true, Ordering::SeqCst);
        self.card.note("image.start");
        Ok(())
    }
    async fn stop(&self) -> EngineResult<()> {
        self.card.image_up.store(false, Ordering::SeqCst);
        self.card.note("image.stop");
        Ok(())
    }
    async fn upload_image(&self, name: &str, _bytes: Vec<u8>) -> EngineResult<String> {
        Ok(name.to_string())
    }
    async fn run(
        &self,
        _graph: Value,
        _progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>> {
        let n = self.runs.fetch_add(1, Ordering::SeqCst);
        self.stop_run.store(false, Ordering::SeqCst);
        while self.slow.load(Ordering::SeqCst) {
            if self.stop_run.swap(false, Ordering::SeqCst) {
                return Err(EngineError::Failed("the job was interrupted".into()));
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let mut bytes = PNG.to_vec();
        bytes.push(n as u8);
        Ok(vec![OutputImage {
            filename: format!("out{n}.png"),
            bytes,
        }])
    }
    async fn unload(&self) -> EngineResult<()> {
        Ok(())
    }
    async fn interrupt(&self) -> EngineResult<()> {
        self.stop_run.store(true, Ordering::SeqCst);
        Ok(())
    }
}

struct FakeVoice {
    card: Arc<Card>,
    fail_start: AtomicBool,
}
#[async_trait]
impl VoiceEngine for FakeVoice {
    async fn is_up(&self) -> bool {
        self.card.voice_up.load(Ordering::SeqCst)
    }
    async fn start(&self) -> EngineResult<()> {
        if self.fail_start.load(Ordering::SeqCst) {
            return Err(EngineError::Timeout);
        }
        self.card.voice_up.store(true, Ordering::SeqCst);
        self.card.note("voice.start");
        Ok(())
    }
    async fn stop(&self) -> EngineResult<()> {
        self.card.voice_up.store(false, Ordering::SeqCst);
        self.card.note("voice.stop");
        Ok(())
    }
}

struct Client {
    http: reqwest::Client,
    base: String,
    cookie: Mutex<Option<String>>,
    token: Mutex<Option<String>>,
}

impl Client {
    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(c) = self.cookie.lock().unwrap().as_ref() {
            r = r.header("cookie", c);
        }
        r
    }
    fn wreq(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(t) = self.token.lock().unwrap().as_ref() {
            r = r.header("authorization", format!("Bearer {t}"));
        }
        r
    }
    async fn get(&self, path: &str) -> (u16, Value) {
        let r = self.req(reqwest::Method::GET, path).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .req(reqwest::Method::POST, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        let s = r.status().as_u16();
        if let Some(c) = r.headers().get("set-cookie") {
            let c = c.to_str().unwrap().split(';').next().unwrap().to_string();
            *self.cookie.lock().unwrap() = Some(c);
        }
        (s, r.json().await.unwrap_or(Value::Null))
    }
    async fn wpost(&self, path: &str, body: Value) -> (u16, Value) {
        let r = self
            .wreq(reqwest::Method::POST, path)
            .json(&body)
            .send()
            .await
            .unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn job(&self, id: &str) -> Value {
        self.get(&format!("/api/jobs/{id}")).await.1
    }
    async fn picture(&self, words: &str) -> String {
        let (s, job) = self.post("/api/jobs", json!({"prompt": words})).await;
        assert_eq!(s, 200, "{job}");
        job["id"].as_str().unwrap().to_string()
    }
    async fn speech(&self, text: &str) -> String {
        let (s, job) = self
            .post(
                "/api/jobs",
                json!({"kind": "speech", "params": {"text": text}}),
            )
            .await;
        assert_eq!(s, 200, "{job}");
        job["id"].as_str().unwrap().to_string()
    }
    /// The voice worker asks for a job; `None` when there is none.
    async fn claim(&self, wait_secs: u64) -> Option<Value> {
        let r = self
            .wreq(reqwest::Method::POST, "/api/v1/workers/claim")
            .json(&json!({"wait_secs": wait_secs}))
            .send()
            .await
            .unwrap();
        match r.status().as_u16() {
            204 => None,
            200 => Some(r.json().await.unwrap()),
            s => panic!("claim answered {s}"),
        }
    }
    /// The voice worker hands in a wav.
    async fn finish(&self, id: &str) {
        let form = reqwest::multipart::Form::new().part(
            "file",
            reqwest::multipart::Part::bytes(WAV.to_vec())
                .file_name("speech")
                .mime_str("application/octet-stream")
                .unwrap(),
        );
        let r = self
            .wreq(
                reqwest::Method::POST,
                &format!("/api/v1/workers/jobs/{id}/result"),
            )
            .multipart(form)
            .send()
            .await
            .unwrap();
        let s = r.status().as_u16();
        let body: Value = r.json().await.unwrap_or(Value::Null);
        assert_eq!(s, 200, "{body}");
    }
    async fn progress_status(&self, id: &str) -> u16 {
        self.wpost(
            &format!("/api/v1/workers/jobs/{id}/progress"),
            json!({"percent": 10}),
        )
        .await
        .0
    }
}

async fn wait_for(c: &Client, id: &str, what: &str, ok: impl Fn(&Value) -> bool) -> Value {
    let mut last = Value::Null;
    for _ in 0..300 {
        last = c.job(id).await;
        if ok(&last) {
            return last;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {id} never got to {what}: {last}");
}

async fn wait_status(c: &Client, id: &str, want: &str) -> Value {
    wait_for(c, id, want, |j| {
        if j["status"] == "failed" && want != "failed" {
            panic!("job {id} failed: {}", j["status_line"]);
        }
        j["status"] == want
    })
    .await
}

async fn wait_line(c: &Client, id: &str, line: &str) -> Value {
    wait_for(c, id, line, |j| j["status_line"] == line).await
}

async fn wait_until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..300 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never happened: {what}");
}

struct Lab {
    c: Client,
    chat: Arc<FakeChat>,
    image: Arc<FakeImage>,
    voice: Arc<FakeVoice>,
    card: Arc<Card>,
    card_dir: std::path::PathBuf,
    _dir: tempfile::TempDir,
    _workers: artlab_server::Workers,
}

impl Lab {
    /// A server with the voice kinds file, the built-in worker (pictures), fake
    /// engines, a voice worker registered for the test to play.
    async fn start(chat_up: bool, idle_secs: i64, kinds: &str) -> Lab {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "warn".into()),
            )
            .with_test_writer()
            .try_init();
        let dir = tempfile::tempdir().unwrap();
        let kinds_path = dir.path().join("jobkinds.toml");
        std::fs::write(&kinds_path, kinds).unwrap();
        let card_dir = dir.path().join("card");
        let cfg = Config {
            listen: "127.0.0.1:0".into(),
            data_dir: dir.path().join("data"),
            password_hash: artlab_server::auth::hash_password("pw").unwrap(),
            engine_helper: "none".into(),
            idle_secs,
            lease_ttl_secs: 600,
            jobkinds_file: Some(kinds_path),
            card_dir: Some(card_dir.clone()),
            card_ttl_secs: 60,
            ..Config::default()
        };
        let card = Arc::new(Card::default());
        let chat = Arc::new(FakeChat {
            up: AtomicBool::new(chat_up),
            stops: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
        });
        let image = Arc::new(FakeImage {
            card: card.clone(),
            slow: AtomicBool::new(false),
            stop_run: AtomicBool::new(false),
            runs: AtomicUsize::new(0),
        });
        let voice = Arc::new(FakeVoice {
            card: card.clone(),
            fail_start: AtomicBool::new(false),
        });
        let state = artlab_server::build_state_with_voice(
            cfg,
            chat.clone(),
            image.clone(),
            voice.clone(),
            Arc::new(artlab_server::control::NoControl),
        )
        .await
        .unwrap();
        let workers = artlab_server::spawn_worker(state.clone());
        let app = artlab_server::app(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let c = Client {
            http: reqwest::Client::new(),
            base: format!("http://{addr}"),
            cookie: Mutex::new(None),
            token: Mutex::new(None),
        };
        let (s, _) = c.post("/api/login", json!({"password": "pw"})).await;
        assert_eq!(s, 200);
        let (_, w) = c
            .post(
                "/api/workers",
                json!({"id": "voice-1", "name": "Voice test"}),
            )
            .await;
        *c.token.lock().unwrap() = Some(w["token"].as_str().unwrap().to_string());
        let (s, reg) = c
            .wpost(
                "/api/v1/workers/register",
                json!({"classes": ["voice"], "capacity": 1}),
            )
            .await;
        assert_eq!(s, 200, "{reg}");
        Lab {
            c,
            chat,
            image,
            voice,
            card,
            card_dir,
            _dir: dir,
            _workers: workers,
        }
    }

    fn keeper_cfg(&self) -> artlab_card::Config {
        artlab_card::Config::in_dir(&self.card_dir)
    }
    fn game_begin(&self) {
        signal::game_begin(&self.keeper_cfg(), std::process::id()).unwrap();
    }
    fn game_end(&self) {
        let left = signal::game_end(&self.keeper_cfg(), std::process::id(), &ProcLiveness).unwrap();
        assert_eq!(left, 0);
    }
    fn image_up(&self) -> bool {
        self.card.image_up.load(Ordering::SeqCst)
    }
    fn voice_up(&self) -> bool {
        self.card.voice_up.load(Ordering::SeqCst)
    }
}

/// A voice job stops ComfyUI and starts Voice Lab (after the user's OK for Heretic),
/// is claimable by a voice worker only then; a picture job waits for the voice
/// job and then gets the card back with ComfyUI.
#[tokio::test]
async fn a_voice_job_takes_the_card_with_voice_lab_and_a_picture_job_waits_for_it() {
    let lab = Lab::start(true, 600, VOICE_KINDS).await;
    let c = &lab.c;
    // ComfyUI runs already (another tool started it, say)
    lab.card.image_up.store(true, Ordering::SeqCst);

    // the voice job: Heretic is up, so the user's OK is needed, as for a picture job
    let v = c.speech("hello there").await;
    wait_status(c, &v, "waiting_ok").await;
    assert!(
        c.claim(0).await.is_none(),
        "nothing claimable before the OK"
    );
    let (s, _) = c.post(&format!("/api/jobs/{v}/ok"), json!({})).await;
    assert_eq!(s, 200);
    wait_until("Voice Lab is up", || lab.voice_up()).await;
    assert!(!lab.image_up(), "ComfyUI was stopped first");
    assert_eq!(lab.chat.stops.load(Ordering::SeqCst), 1, "Heretic paused");
    let claimed = c.claim(5).await.expect("the voice worker gets the job");
    assert_eq!(claimed["id"], json!(v));
    assert_eq!(claimed["kind"], json!("speech"));

    // a picture job arrives while the voice job runs: it waits and says why
    let p = c.picture("a lamp").await;
    wait_line(c, &p, VOICE_BUSY).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let j = c.job(&p).await;
    assert_eq!(j["status"], json!("queued"));
    assert_eq!(j["status_line"], json!(VOICE_BUSY));
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 0);
    assert!(lab.voice_up() && !lab.image_up());

    // the voice job ends: Voice Lab is stopped, ComfyUI started, the picture runs
    c.finish(&v).await;
    wait_status(c, &p, "done").await;
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 1);
    assert!(!lab.voice_up() && lab.image_up());
    assert_eq!(
        lab.card.log(),
        vec!["image.stop", "voice.start", "voice.stop", "image.start"]
    );
    assert!(!lab.card.both_up.load(Ordering::SeqCst), "never together");
    assert_eq!(lab.chat.stops.load(Ordering::SeqCst), 1);
    assert_eq!(
        lab.chat.starts.load(Ordering::SeqCst),
        0,
        "Heretic stays paused while we hold the card"
    );
    assert!(c.claim(0).await.is_none());
}

/// A voice job waits for a running picture job; a picture job made after the
/// voice job does not jump the line; the voice worker gets nothing meanwhile.
#[tokio::test]
async fn a_voice_job_waits_for_a_running_picture_job_and_keeps_its_place() {
    let lab = Lab::start(false, 600, VOICE_KINDS).await;
    let c = &lab.c;
    lab.image.slow.store(true, Ordering::SeqCst);

    let a = c.picture("first").await;
    wait_until("A reaches the engine", || {
        lab.image.runs.load(Ordering::SeqCst) == 1
    })
    .await;
    assert!(lab.image_up());

    let v = c.speech("second in line").await;
    wait_line(c, &v, IMAGE_BUSY).await;
    // a picture job made after the voice job (a later second: jobs made in the same
    // second are ordered by their random ids): the card is not given to pictures any more
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let p = c.picture("third in line").await;
    assert!(c.claim(0).await.is_none(), "the voice worker waits");
    assert!(!lab.voice_up());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        c.job(&p).await["status"],
        json!("queued"),
        "the picture made later does not take the card first"
    );
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 1);

    // A ends: the voice job is next, Voice Lab starts, the image engine is stopped
    lab.image.slow.store(false, Ordering::SeqCst);
    wait_status(c, &a, "done").await;
    wait_until("Voice Lab is up", || lab.voice_up()).await;
    assert!(!lab.image_up());
    let claimed = c.claim(5).await.expect("now the voice worker gets it");
    assert_eq!(claimed["id"], json!(v));
    wait_line(c, &p, VOICE_BUSY).await;
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 1);

    c.finish(&v).await;
    wait_status(c, &p, "done").await;
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 2);
    assert!(!lab.card.both_up.load(Ordering::SeqCst), "never together");
    assert_eq!(
        lab.card.log(),
        vec![
            "image.start",
            "image.stop",
            "voice.start",
            "voice.stop",
            "image.start"
        ]
    );
}

/// The idle release stops whichever engine is open, and gives Heretic back.
#[tokio::test]
async fn the_idle_release_stops_the_open_engine() {
    let lab = Lab::start(true, 1, VOICE_KINDS).await;
    let c = &lab.c;
    let v = c.speech("short").await;
    wait_status(c, &v, "waiting_ok").await;
    c.post(&format!("/api/jobs/{v}/ok"), json!({})).await;
    wait_until("Voice Lab is up", || lab.voice_up()).await;
    let claimed = c.claim(5).await.unwrap();
    c.finish(claimed["id"].as_str().unwrap()).await;
    wait_status(c, &v, "done").await;
    wait_until("the idle release stops Voice Lab", || !lab.voice_up()).await;
    wait_until("Heretic comes back", || {
        lab.chat.starts.load(Ordering::SeqCst) == 1
    })
    .await;
    let (_, st) = c.get("/api/status").await;
    assert!(st["lease"].is_null(), "{st}");
    // a chat engine that names no model: the page falls back to "Local model"
    assert!(st["heretic_name"].is_null(), "{st}");
    assert_eq!(lab.card.log(), vec!["voice.start", "voice.stop"]);
    assert_eq!(lab.image.runs.load(Ordering::SeqCst), 0);
}

/// A game starting during a voice job: the job goes back in line, Voice Lab is
/// stopped, Heretic is left to the game; after the game the job runs again.
#[tokio::test]
async fn a_game_during_a_voice_job_puts_it_back_and_stops_voice_lab() {
    let lab = Lab::start(false, 600, VOICE_KINDS).await;
    let c = &lab.c;
    let v = c.speech("long speech").await;
    wait_until("Voice Lab is up", || lab.voice_up()).await;
    let claimed = c.claim(5).await.expect("claimed");
    assert_eq!(claimed["id"], json!(v));
    assert_eq!(c.progress_status(&v).await, 200);

    lab.game_begin();
    let j = wait_status(c, &v, "queued").await;
    let line = j["status_line"].as_str().unwrap().to_string();
    assert!(
        line == PAUSED_FOR_GAME || line == "Waiting for the card: a game is running",
        "{line}"
    );
    wait_until("Voice Lab is stopped", || !lab.voice_up()).await;
    assert_eq!(c.progress_status(&v).await, 409, "the worker hears it");
    assert!(
        c.claim(0).await.is_none(),
        "no voice job while the game runs"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!lab.voice_up());
    assert_eq!(lab.chat.starts.load(Ordering::SeqCst), 0);

    lab.game_end();
    wait_until("Voice Lab is back", || lab.voice_up()).await;
    let again = c.claim(5).await.expect("claimed again");
    assert_eq!(again["id"], json!(v));
    c.finish(&v).await;
    let done = wait_status(c, &v, "done").await;
    assert_eq!(
        done["attempts"],
        json!(1),
        "the game put it back, that was no try"
    );
    assert!(!lab.card.both_up.load(Ordering::SeqCst));
}

/// Voice Lab that does not start: the job fails in plain words, nothing stays
/// half open.
#[tokio::test]
async fn a_voice_engine_that_does_not_start_fails_the_job_and_gives_the_card_back() {
    let lab = Lab::start(false, 600, VOICE_KINDS).await;
    let c = &lab.c;
    lab.voice.fail_start.store(true, Ordering::SeqCst);
    lab.card.image_up.store(true, Ordering::SeqCst);
    let v = c.speech("no luck").await;
    let j = wait_status(c, &v, "failed").await;
    assert!(
        j["status_line"]
            .as_str()
            .unwrap()
            .contains("Could not get the card"),
        "{j}"
    );
    assert!(!lab.voice_up());
    let (_, st) = c.get("/api/status").await;
    assert!(st["lease"].is_null(), "{st}");
    // a picture job still works afterwards
    let p = c.picture("after the failure").await;
    wait_status(c, &p, "done").await;
    assert!(lab.image_up());
}

/// A kinds file from before this change (no `engine`) gives picture jobs
/// ComfyUI, as it always did; a file that names an engine for a kind without
/// the card is refused when the server starts.
#[tokio::test]
async fn old_kinds_files_work_and_an_engine_without_the_card_is_refused() {
    let old = artlab_core::JobKinds::builtin()
        .to_toml()
        .replace("engine = \"comfyui\"\n", "");
    assert!(!old.contains("engine"));
    let lab = Lab::start(false, 600, &old).await;
    let p = lab.c.picture("as before").await;
    wait_status(&lab.c, &p, "done").await;
    assert_eq!(lab.card.log(), vec!["image.start"]);

    let bad = format!(
        "{}\n[[kind]]\nid = \"oops\"\nlabel = \"Oops\"\nworker_class = \"x\"\nengine = \"voicelab\"\n",
        artlab_core::JobKinds::builtin().to_toml()
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("jobkinds.toml");
    std::fs::write(&path, bad).unwrap();
    let cfg = Config {
        jobkinds_file: Some(path),
        ..Config::default()
    };
    let e = artlab_server::load_kinds(&cfg).unwrap_err();
    let text = format!("{e:#}");
    assert!(text.contains("job kind oops"), "{text}");
    assert!(text.contains("needs_card is false"), "{text}");
}
