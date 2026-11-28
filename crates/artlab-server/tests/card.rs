//! The card keeper in the server, through the HTTP API with fake engines:
//! a game makes card jobs wait in plain words (no button), a job that runs
//! when a game starts is put back and runs again after it, jobs that need no
//! card go on, and the keeper is only a helper: off by config or with an
//! unusable directory the GPU lease alone decides, as before.

use artlab_card::signal;
use artlab_card::store::ProcLiveness;
use artlab_core::{
    ChatEngine, EngineControl, EngineError, EngineResult, EngineVerb, ImageEngine, OutputImage,
    Progress,
};
use artlab_server::config::Config;
use artlab_server::keeper_gate::PAUSED_FOR_GAME;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x08\0\0\0\x08\x08\x06\0\0\0";
const GAMING: &str = "Waiting for the card: a game is running";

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

/// An image engine whose pictures can be made to take long: while `slow` is
/// set, `run` goes on until `interrupt` (then it fails like ComfyUI does) or
/// until the flag is cleared.
struct FakeImage {
    up: AtomicBool,
    slow: AtomicBool,
    stop: AtomicBool,
    /// `run` ends like a ComfyUI that crashed: the engine is down, the call fails.
    die: AtomicBool,
    runs: AtomicUsize,
    interrupts: AtomicUsize,
}
impl FakeImage {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            up: AtomicBool::new(false),
            slow: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            die: AtomicBool::new(false),
            runs: AtomicUsize::new(0),
            interrupts: AtomicUsize::new(0),
        })
    }
    fn runs(&self) -> usize {
        self.runs.load(Ordering::SeqCst)
    }
}
#[async_trait]
impl ImageEngine for FakeImage {
    async fn is_up(&self) -> bool {
        self.up.load(Ordering::SeqCst)
    }
    async fn start(&self) -> EngineResult<()> {
        self.up.store(true, Ordering::SeqCst);
        Ok(())
    }
    async fn stop(&self) -> EngineResult<()> {
        self.up.store(false, Ordering::SeqCst);
        Ok(())
    }
    async fn upload_image(&self, name: &str, _bytes: Vec<u8>) -> EngineResult<String> {
        Ok(name.to_string())
    }
    async fn run(
        &self,
        _graph: Value,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>> {
        let n = self.runs.fetch_add(1, Ordering::SeqCst);
        self.stop.store(false, Ordering::SeqCst);
        progress(Progress::Step { step: 1, total: 2 });
        while self.slow.load(Ordering::SeqCst) {
            if self.stop.swap(false, Ordering::SeqCst) {
                return Err(EngineError::Failed("the job was interrupted".into()));
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        if self.die.load(Ordering::SeqCst) {
            self.up.store(false, Ordering::SeqCst);
            return Err(EngineError::Failed("the engine died".into()));
        }
        progress(Progress::Step { step: 2, total: 2 });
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
        self.interrupts.fetch_add(1, Ordering::SeqCst);
        self.stop.store(true, Ordering::SeqCst);
        Ok(())
    }
}

/// rembg on the CPU: hands back a different PNG.
struct FakeTools {
    calls: AtomicUsize,
}
#[async_trait]
impl EngineControl for FakeTools {
    async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
        Err(EngineError::Other(format!("no {}", verb.as_str())))
    }
    async fn run_pipe(&self, _verb: EngineVerb, _stdin: Vec<u8>) -> EngineResult<Vec<u8>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut out = PNG.to_vec();
        out.extend_from_slice(b"cut-out-with-alpha-padding-so-it-is-long-enough-to-count-as-a-picture-0123456789-0123456789-0123456789");
        Ok(out)
    }
}

struct Client {
    http: reqwest::Client,
    base: String,
    cookie: Mutex<Option<String>>,
}

impl Client {
    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(c) = self.cookie.lock().unwrap().as_ref() {
            r = r.header("cookie", c);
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
    async fn job(&self, id: &str) -> Value {
        self.get(&format!("/api/jobs/{id}")).await.1
    }
    /// A picture job from words; returns its id.
    async fn picture(&self, words: &str) -> String {
        let (s, job) = self.post("/api/jobs", json!({"prompt": words})).await;
        assert_eq!(s, 200, "{job}");
        job["id"].as_str().unwrap().to_string()
    }
    /// Uploads one PNG and returns its asset id.
    async fn upload_png(&self, tag: u8) -> String {
        let mut bytes = PNG.to_vec();
        bytes.push(tag);
        let form = reqwest::multipart::Form::new().part(
            "file",
            reqwest::multipart::Part::bytes(bytes)
                .file_name(format!("in-{tag}.png"))
                .mime_str("image/png")
                .unwrap(),
        );
        let r = self
            .req(reqwest::Method::POST, "/api/upload")
            .multipart(form)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let up: Value = r.json().await.unwrap();
        up["added"][0]["id"].as_str().unwrap().to_string()
    }
    /// The job events of the SSE stream, collected in the background.
    async fn events(&self) -> Arc<Mutex<Vec<Value>>> {
        let events: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(vec![]));
        let ev2 = events.clone();
        let resp = self
            .req(reqwest::Method::GET, "/api/events")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 200);
        tokio::spawn(async move {
            let mut stream = resp.bytes_stream();
            let mut buf = String::new();
            while let Some(Ok(chunk)) = stream.next().await {
                buf.push_str(&String::from_utf8_lossy(&chunk));
                while let Some(pos) = buf.find("\n\n") {
                    let block = buf[..pos].to_string();
                    buf = buf[pos + 2..].to_string();
                    let mut name = String::new();
                    let mut data = String::new();
                    for line in block.lines() {
                        if let Some(v) = line.strip_prefix("event:") {
                            name = v.trim().to_string();
                        } else if let Some(v) = line.strip_prefix("data:") {
                            data.push_str(v.trim());
                        }
                    }
                    if name == "job" {
                        if let Ok(v) = serde_json::from_str::<Value>(&data) {
                            ev2.lock().unwrap().push(v);
                        }
                    }
                }
            }
        });
        events
    }
}

/// Polls the job until `ok` says yes; panics with the last job after 15 s.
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
    tools: Arc<FakeTools>,
    card_dir: PathBuf,
    _dir: tempfile::TempDir,
    _workers: artlab_server::Workers,
}

impl Lab {
    /// A server with the built-in worker, fake engines, the keeper's files in
    /// the test folder. `card_dir`: a different keeper folder, when given.
    async fn start(
        card_keeper: bool,
        chat_up: bool,
        idle_secs: i64,
        card_dir: Option<PathBuf>,
    ) -> Lab {
        Lab::start_with(card_keeper, chat_up, idle_secs, card_dir, |_, _| {}).await
    }

    /// `start`, and `edit` may change the config (it gets the test folder).
    /// The keeper's config file is `card.toml` in the test folder with the
    /// policy written out ("wait"), so the real ~/.config is never read.
    async fn start_with(
        card_keeper: bool,
        chat_up: bool,
        idle_secs: i64,
        card_dir: Option<PathBuf>,
        edit: impl FnOnce(&mut Config, &Path),
    ) -> Lab {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "warn".into()),
            )
            .with_test_writer()
            .try_init();
        let dir = tempfile::tempdir().unwrap();
        let card_dir = card_dir.unwrap_or_else(|| dir.path().join("card"));
        let card_toml = dir.path().join("card.toml");
        std::fs::write(&card_toml, "policy = \"wait\"\n").unwrap();
        let mut cfg = Config {
            listen: "127.0.0.1:0".into(),
            data_dir: dir.path().join("data"),
            password_hash: artlab_server::auth::hash_password("pw").unwrap(),
            engine_helper: "none".into(),
            idle_secs,
            lease_ttl_secs: 600,
            card_keeper,
            card_dir: Some(card_dir.clone()),
            card_config: Some(card_toml),
            card_ttl_secs: 60,
            ..Config::default()
        };
        edit(&mut cfg, dir.path());
        let chat = Arc::new(FakeChat {
            up: AtomicBool::new(chat_up),
            stops: AtomicUsize::new(0),
            starts: AtomicUsize::new(0),
        });
        let image = FakeImage::new();
        let tools = Arc::new(FakeTools {
            calls: AtomicUsize::new(0),
        });
        let state =
            artlab_server::build_state_with_tools(cfg, chat.clone(), image.clone(), tools.clone())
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
        };
        let (s, _) = c.post("/api/login", json!({"password": "pw"})).await;
        assert_eq!(s, 200);
        Lab {
            c,
            chat,
            image,
            tools,
            card_dir,
            _dir: dir,
            _workers: workers,
        }
    }

    fn keeper_cfg(&self) -> artlab_card::Config {
        artlab_card::Config::in_dir(&self.card_dir)
    }

    /// A game wrapper starts: its marker in game.d, named by a living pid (ours).
    fn game_begin(&self) {
        signal::game_begin(&self.keeper_cfg(), std::process::id()).unwrap();
    }

    fn game_end(&self) {
        let left = signal::game_end(&self.keeper_cfg(), std::process::id(), &ProcLiveness).unwrap();
        assert_eq!(left, 0);
    }
}

#[tokio::test]
async fn a_game_makes_card_jobs_wait_and_its_end_starts_them_without_a_click() {
    let lab = Lab::start(true, false, 600, None).await;
    let c = &lab.c;
    lab.game_begin();

    // the card job waits in plain words; nothing is started, no button
    let id = c.picture("a lamp").await;
    let j = wait_for(c, &id, GAMING, |j| j["status_line"] == GAMING).await;
    assert_eq!(j["status"], json!("queued"));
    assert!(!lab.image.is_up().await, "no engine for a job that waits");
    let (_, st) = c.get("/api/status").await;
    assert!(st["lease"].is_null());
    assert_eq!(st["waiting_ok"], json!(0), "it is not waiting for an OK");

    // a job that needs no card runs meanwhile
    let picture = c.upload_png(1).await;
    let (s, bg) = c
        .post(&format!("/api/assets/{picture}/remove-bg"), json!({}))
        .await;
    assert_eq!(s, 200, "{bg}");
    wait_status(c, bg["id"].as_str().unwrap(), "done").await;
    assert_eq!(lab.tools.calls.load(Ordering::SeqCst), 1);
    assert_eq!(lab.image.runs(), 0);
    let j = c.job(&id).await;
    assert_eq!(j["status"], json!("queued"));
    assert_eq!(j["status_line"], json!(GAMING));

    // the game ends: the job starts on the next round, nobody clicks anything
    lab.game_end();
    let j = wait_status(c, &id, "done").await;
    assert!(j["status_line"].as_str().unwrap().starts_with("Done in"));
    assert_eq!(lab.image.runs(), 1);
    assert_eq!(
        lab.chat.stops.load(Ordering::SeqCst),
        0,
        "Heretic was asleep"
    );
    let (_, st) = c.get("/api/status").await;
    assert!(!st["lease"].is_null(), "the card is ours now: {st}");
}

#[tokio::test]
async fn a_game_starting_during_a_job_puts_it_back_and_runs_it_after() {
    let lab = Lab::start(true, true, 1, None).await;
    let c = &lab.c;
    let events = c.events().await;
    lab.image.slow.store(true, Ordering::SeqCst);

    // job A: Heretic is up, so the user's OK is needed as before; then it runs
    let a = c.picture("a long one").await;
    wait_status(c, &a, "waiting_ok").await;
    let (s, _) = c.post(&format!("/api/jobs/{a}/ok"), json!({})).await;
    assert_eq!(s, 200);
    wait_status(c, &a, "running").await;
    wait_until("A reaches the engine", || lab.image.runs() == 1).await;
    assert_eq!(
        lab.chat.stops.load(Ordering::SeqCst),
        1,
        "Heretic paused by us"
    );
    // job B waits in line behind it (one job at a time in the built-in worker)
    let b = c.picture("a second one").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(c.job(&b).await["status"], json!("queued"));

    // the game starts: A is interrupted and put back, the card goes back, Heretic is left alone
    lab.game_begin();
    let j = wait_status(c, &a, "queued").await;
    assert!(
        j["status_line"] == PAUSED_FOR_GAME || j["status_line"] == GAMING,
        "{j}"
    );
    assert_eq!(lab.image.interrupts.load(Ordering::SeqCst), 1);
    wait_until("the image engine is stopped", || {
        !lab.image.up.load(Ordering::SeqCst)
    })
    .await;
    assert_eq!(
        lab.chat.starts.load(Ordering::SeqCst),
        0,
        "Heretic stays paused: the game wrapper brings it back after the game"
    );
    // the next card job in line asks again and says why it waits. A and B were made in the
    // same second, so which one is next depends on their ids (ORDER BY created_at, id).
    let mut gaming_seen = false;
    for _ in 0..300 {
        if c.job(&a).await["status_line"] == GAMING || c.job(&b).await["status_line"] == GAMING {
            gaming_seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(gaming_seen, "neither A nor B said: {GAMING}");
    // while the game runs nothing new starts
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(lab.image.runs(), 1, "no new card job while the game runs");
    assert_eq!(c.job(&a).await["status"], json!("queued"));
    assert_eq!(c.job(&b).await["status"], json!("queued"));
    assert!(!lab.image.is_up().await);
    let lines: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .filter(|v| v["id"] == json!(a))
        .map(|v| v["status_line"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(
        c.job(&a).await["attempts"],
        json!(0),
        "back in line, no try used"
    );
    assert!(
        lines.iter().any(|l| l == PAUSED_FOR_GAME),
        "the page saw the pause: {lines:?}"
    );

    // the game ends: both run, no click, Heretic is not asked again (it is down)
    lab.image.slow.store(false, Ordering::SeqCst);
    lab.game_end();
    let j = wait_status(c, &a, "done").await;
    assert_eq!(
        j["attempts"],
        json!(1),
        "the game took the first try away, it did not use it up"
    );
    wait_status(c, &b, "done").await;
    assert_eq!(
        lab.image.runs(),
        3,
        "A twice (interrupted, then done) and B"
    );
    assert_eq!(lab.chat.stops.load(Ordering::SeqCst), 1);

    // idle: the image engine goes to sleep; Heretic was down when the card was
    // taken the second time, so Art Lab does not start it (the game wrapper does)
    wait_until("the idle release", || !lab.image.up.load(Ordering::SeqCst)).await;
    assert_eq!(lab.chat.starts.load(Ordering::SeqCst), 0);
    let (_, st) = c.get("/api/status").await;
    assert!(st["lease"].is_null(), "{st}");
}

#[tokio::test]
async fn with_the_keeper_off_a_game_is_not_seen() {
    let lab = Lab::start(false, false, 600, None).await;
    lab.game_begin();
    let id = lab.c.picture("as before").await;
    wait_status(&lab.c, &id, "done").await;
    assert_eq!(lab.image.runs(), 1);
}

#[tokio::test]
async fn an_unusable_keeper_folder_falls_back_to_the_lease_alone() {
    use std::os::unix::fs::PermissionsExt;
    let outer = tempfile::tempdir().unwrap();
    let card_dir = outer.path().join("card");
    // a game marker is in place, but the folder cannot be written: the keeper is not used
    signal::game_begin(&artlab_card::Config::in_dir(&card_dir), std::process::id()).unwrap();
    std::fs::set_permissions(&card_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    if std::fs::File::create(card_dir.join("probe")).is_ok() {
        eprintln!("this user may write a read-only folder (root?); nothing to test here");
        restore(&card_dir);
        return;
    }
    let lab = Lab::start(true, false, 600, Some(card_dir.clone())).await;
    let id = lab.c.picture("still works").await;
    wait_status(&lab.c, &id, "done").await;
    assert_eq!(lab.image.runs(), 1);
    assert!(
        !Path::new(&card_dir).join("card.json").exists(),
        "the keeper wrote nothing"
    );
    restore(&card_dir);
}

fn restore(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
}

const TOO_BIG: &str =
    "Waiting for the card: a game is running (this job is too big to run next to the game)";

/// A server whose keeper config file says `card_toml` (written to the test
/// folder), a game already running, and the built-in kinds with every
/// `vram_gb` replaced by `vram` when given (14 GB = ComfyUI otherwise).
async fn gaming_lab(card_toml: &str, vram: Option<f32>) -> Lab {
    let text = card_toml.to_string();
    let lab = Lab::start_with(true, false, 600, None, move |cfg, dir| {
        let file = dir.join("policy.toml");
        std::fs::write(&file, text).unwrap();
        cfg.card_config = Some(file);
        if let Some(v) = vram {
            let kinds = dir.join("jobkinds.toml");
            let toml =
                artlab_core::kinds::BUILTIN_TOML.replace("vram_gb = 14", &format!("vram_gb = {v}"));
            std::fs::write(&kinds, toml).unwrap();
            cfg.jobkinds_file = Some(kinds);
        }
    })
    .await;
    lab.game_begin();
    lab
}

#[tokio::test]
async fn the_server_reads_the_card_config_file_and_small_jobs_run_next_to_the_game() {
    // small_only 8 GB, the picture kinds say 14 GB: too big, the job waits
    let lab = gaming_lab("[policy.small_only]\nmax_vram_gb = 8.0\n", None).await;
    let id = lab.c.picture("a big one").await;
    wait_for(&lab.c, &id, TOO_BIG, |j| j["status_line"] == TOO_BIG).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(lab.c.job(&id).await["status"], json!("queued"));
    assert_eq!(lab.image.runs(), 0);
    // the game ends and it runs
    lab.game_end();
    wait_status(&lab.c, &id, "done").await;

    // the kinds file says 3 GB for the same job: it runs while the game runs
    let lab = gaming_lab("[policy.small_only]\nmax_vram_gb = 8.0\n", Some(3.0)).await;
    let id = lab.c.picture("a small one").await;
    wait_status(&lab.c, &id, "done").await;
    assert_eq!(lab.image.runs(), 1);
    let (_, st) = lab.c.get("/api/status").await;
    assert!(!st["lease"].is_null(), "{st}");
}

#[tokio::test]
async fn a_kind_without_vram_gb_asks_for_the_whole_card() {
    // the kinds file leaves vram_gb out: 24 GB does not fit next to the game
    let lab = Lab::start_with(true, false, 600, None, |cfg, dir| {
        let file = dir.join("policy.toml");
        std::fs::write(&file, "[policy.small_only]\nmax_vram_gb = 20.0\n").unwrap();
        cfg.card_config = Some(file);
        let kinds = dir.join("jobkinds.toml");
        let toml = artlab_core::kinds::BUILTIN_TOML.replace("vram_gb = 14\n", "");
        std::fs::write(&kinds, toml).unwrap();
        cfg.jobkinds_file = Some(kinds);
    })
    .await;
    lab.game_begin();
    let id = lab.c.picture("unsized").await;
    wait_for(&lab.c, &id, TOO_BIG, |j| j["status_line"] == TOO_BIG).await;
    assert_eq!(lab.image.runs(), 0);
}

#[tokio::test]
async fn policy_wait_and_a_bad_card_config_both_wait_for_the_game() {
    // "wait" written out: even a 3 GB job waits
    let lab = gaming_lab("policy = \"wait\"\n", Some(3.0)).await;
    let id = lab.c.picture("waits").await;
    wait_for(&lab.c, &id, GAMING, |j| j["status_line"] == GAMING).await;
    assert_eq!(lab.image.runs(), 0);

    // a file that does not parse: the server starts, uses the defaults (wait)
    let lab = gaming_lab("policy = \"sometimes\"\n", Some(3.0)).await;
    let id = lab.c.picture("still waits").await;
    wait_for(&lab.c, &id, GAMING, |j| j["status_line"] == GAMING).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(lab.image.runs(), 0);
    lab.game_end();
    wait_status(&lab.c, &id, "done").await;
}

#[tokio::test]
async fn a_game_does_not_use_up_a_try_but_real_failures_do() {
    // two tries in all
    let lab = Lab::start_with(true, false, 600, None, |cfg, _| {
        cfg.worker_max_attempts = 2;
    })
    .await;
    let c = &lab.c;
    lab.image.slow.store(true, Ordering::SeqCst);
    let id = c.picture("unlucky").await;
    wait_until("the job reaches the engine", || lab.image.runs() == 1).await;
    assert_eq!(c.job(&id).await["attempts"], json!(1));

    // a game: back in line with its try given back
    lab.game_begin();
    wait_for(c, &id, "back in line", |j| {
        // the next round may already have said "Waiting for the card"
        j["status"] == "queued"
            && (j["status_line"] == PAUSED_FOR_GAME || j["status_line"] == GAMING)
    })
    .await;
    assert_eq!(c.job(&id).await["attempts"], json!(0));

    // the game ends; now the engine dies under the job, twice
    lab.image.slow.store(false, Ordering::SeqCst);
    lab.image.die.store(true, Ordering::SeqCst);
    lab.game_end();
    let failed = wait_for(c, &id, "failed", |j| j["status"] == "failed").await;
    assert_eq!(
        failed["attempts"],
        json!(2),
        "two real failures used both tries: {failed}"
    );
    assert_eq!(
        lab.image.runs(),
        3,
        "one run cut off by the game, then the two real tries"
    );
}

#[tokio::test]
async fn a_paused_job_goes_first_again_and_the_rest_follow_in_order() {
    let lab = Lab::start(true, false, 600, None).await;
    let c = &lab.c;
    lab.image.slow.store(true, Ordering::SeqCst);
    let a = c.picture("first").await;
    wait_until("A reaches the engine", || lab.image.runs() == 1).await;
    // made a second apart, so their order in line is exact
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let b = c.picture("second").await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let d = c.picture("third").await;

    lab.game_begin();
    wait_for(c, &a, "paused", |j| {
        j["status"] == "queued"
            && (j["status_line"] == PAUSED_FOR_GAME || j["status_line"] == GAMING)
    })
    .await;
    wait_until("the engine is stopped", || {
        !lab.image.up.load(Ordering::SeqCst)
    })
    .await;

    // the game ends, the engine is slow again: A is the one that runs, B and D wait
    lab.game_end();
    wait_status(c, &a, "running").await;
    assert_eq!(c.job(&b).await["status"], json!("queued"));
    assert_eq!(c.job(&d).await["status"], json!("queued"));
    lab.image.slow.store(false, Ordering::SeqCst);
    for id in [&a, &b, &d] {
        wait_status(c, id, "done").await;
    }
    assert_eq!(lab.image.runs(), 4, "A twice, then B and D: nothing lost");
}
