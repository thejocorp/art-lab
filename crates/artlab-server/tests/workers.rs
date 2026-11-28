//! The HTTP worker contract end to end: a worker token, register, claim,
//! progress, result (upload and path), fail with retries, the lease running
//! out, the time limit, cancel, revoke, and card jobs waiting for the gate.
//! The built-in worker is off; the fake image engine starts slowly so the
//! card gate can be watched.

use artlab_core::{ChatEngine, EngineResult, ImageEngine, OutputImage, Progress};
use artlab_server::config::Config;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The smallest valid wav (44 byte header, 4 silent samples) and an mp3 with an ID3 tag.
const WAV: &[u8] = b"RIFF\x2c\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x08\0\0\0\0\0\0\0\0\0\0\0";
const MP3: &[u8] = b"ID3\x03\0\0\0\0\0\0\xff\xfb\x90\x00\0\0\0\0";

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x08\0\0\0\x08\x08\x06\0\0\0";

struct DownChat;
#[async_trait]
impl ChatEngine for DownChat {
    async fn is_up(&self) -> bool {
        false
    }
    async fn stop(&self) -> EngineResult<()> {
        Ok(())
    }
    async fn start(&self) -> EngineResult<()> {
        Ok(())
    }
}

/// An image engine that takes a while to start, so the card is closed meanwhile.
struct SlowImage {
    up: AtomicBool,
}
#[async_trait]
impl ImageEngine for SlowImage {
    async fn is_up(&self) -> bool {
        self.up.load(Ordering::SeqCst)
    }
    async fn start(&self) -> EngineResult<()> {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        self.up.store(true, Ordering::SeqCst);
        Ok(())
    }
    async fn stop(&self) -> EngineResult<()> {
        self.up.store(false, Ordering::SeqCst);
        Ok(())
    }
    async fn upload_image(&self, name: &str, _b: Vec<u8>) -> EngineResult<String> {
        Ok(name.to_string())
    }
    async fn run(
        &self,
        _g: Value,
        _p: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>> {
        panic!("the built-in worker is off in this test")
    }
    async fn unload(&self) -> EngineResult<()> {
        Ok(())
    }
    async fn interrupt(&self) -> EngineResult<()> {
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
    fn new(base: String) -> Self {
        Self {
            http: reqwest::Client::new(),
            base,
            cookie: Mutex::new(None),
            token: Mutex::new(None),
        }
    }
    /// Page calls: with the session cookie.
    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{}", self.base, path));
        if let Some(c) = self.cookie.lock().unwrap().as_ref() {
            r = r.header("cookie", c);
        }
        r
    }
    /// Worker calls: with the bearer token.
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
    async fn wget(&self, path: &str) -> (u16, Value) {
        let r = self.wreq(reqwest::Method::GET, path).send().await.unwrap();
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
    async fn claim(&self, wait_secs: u64) -> (u16, Value) {
        self.wpost("/api/v1/workers/claim", json!({"wait_secs": wait_secs}))
            .await
    }
    async fn job(&self, id: &str) -> Value {
        self.get(&format!("/api/jobs/{id}")).await.1
    }
    /// A result upload with one PNG (distinct bytes per call) and the given meta.
    async fn send_result(&self, id: &str, tag: u8, meta: Value) -> (u16, Value) {
        let mut bytes = PNG.to_vec();
        bytes.push(tag);
        let form = reqwest::multipart::Form::new()
            .text("meta", meta.to_string())
            .part(
                "file",
                reqwest::multipart::Part::bytes(bytes)
                    .file_name(format!("out-{tag}.png"))
                    .mime_str("image/png")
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
        (r.status().as_u16(), r.json().await.unwrap_or(Value::Null))
    }
}

async fn wait_until(c: &Client, id: &str, want: &str) -> Value {
    for _ in 0..200 {
        let j = c.job(id).await;
        if j["status"] == want {
            return j;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {id} never reached {want}: {}", c.job(id).await);
}

fn kinds_file() -> String {
    let mut t = artlab_core::JobKinds::builtin().to_toml();
    t.push_str(
        r#"
[[kind]]
id = "echo"
label = "Echo (test)"
worker_class = "test"
outputs = ["image/*"]
max_runtime_secs = 600
licence = "Echoed in a test"
params.text = { type = "string", required = true }
params.picture = { type = "asset", required = true }
params.seed = { type = "int" }

[[kind]]
id = "tone"
label = "Tone (test)"
worker_class = "audio-test"
outputs = ["audio/*"]
max_runtime_secs = 600
licence = "A test tone, private use"
params.text = { type = "string" }

[[kind]]
id = "slow"
label = "Slow (test)"
worker_class = "test"
max_runtime_secs = 1
params.text = { type = "string" }
"#,
    );
    t
}

/// A test server with the test kinds file, no built-in worker, a logged-in client.
struct Lab {
    c: Client,
    addr: std::net::SocketAddr,
    image: Arc<SlowImage>,
    dir: tempfile::TempDir,
    _workers: artlab_server::Workers,
}

impl Lab {
    async fn start(worker_lease_secs: i64, worker_max_attempts: i64) -> Lab {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "warn".into()),
            )
            .with_test_writer()
            .try_init();
        let dir = tempfile::tempdir().unwrap();
        let kinds_path = dir.path().join("jobkinds.toml");
        std::fs::write(&kinds_path, kinds_file()).unwrap();
        let cfg = Config {
            listen: "127.0.0.1:0".into(),
            data_dir: dir.path().join("data"),
            password_hash: artlab_server::auth::hash_password("pw").unwrap(),
            engine_helper: "none".into(),
            idle_secs: 600,
            lease_ttl_secs: 600,
            jobkinds_file: Some(kinds_path),
            worker_lease_secs,
            worker_max_attempts,
            builtin_worker: false,
            card_dir: Some(dir.path().join("card")),
            ..Config::default()
        };
        let image = Arc::new(SlowImage {
            up: AtomicBool::new(false),
        });
        let state = artlab_server::build_state(cfg, Arc::new(DownChat), image.clone())
            .await
            .unwrap();
        let workers = artlab_server::spawn_worker(state.clone());
        let app = artlab_server::app(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let c = Client::new(format!("http://{addr}"));
        c.post("/api/login", json!({"password": "pw"})).await;
        Lab {
            c,
            addr,
            image,
            dir,
            _workers: workers,
        }
    }

    /// Uploads one PNG (distinct bytes per tag) and returns its asset id.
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
            .c
            .req(reqwest::Method::POST, "/api/upload")
            .multipart(form)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let up: Value = r.json().await.unwrap();
        up["added"][0]["id"].as_str().unwrap().to_string()
    }
}

/// The example worker in examples/python-worker does one job against the server.
#[tokio::test]
async fn python_example_worker_does_a_job() {
    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("python3 not found; the example worker is not run here");
        return;
    }
    let lab = Lab::start(90, 3).await;
    let c = &lab.c;
    let (s, w) = c
        .post(
            "/api/workers",
            json!({"id": "py-echo", "name": "Python example"}),
        )
        .await;
    assert_eq!(s, 200, "{w}");
    let picture = lab.upload_png(42).await;
    let (s, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "from python", "picture": picture}}),
        )
        .await;
    assert_eq!(s, 200, "{job}");
    let id = job["id"].as_str().unwrap().to_string();

    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/python-worker/worker.py"
    );
    let child = tokio::process::Command::new("python3")
        .args(["-I", script, "--classes", "test", "--once"])
        .env("ARTLAB_URL", format!("http://{}", lab.addr))
        .env("ARTLAB_TOKEN", w["token"].as_str().unwrap())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let out = tokio::time::timeout(Duration::from_secs(60), child.wait_with_output())
        .await
        .expect("the example worker finishes one job in time")
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("registered as py-echo; kinds: echo, slow"),
        "{text}"
    );
    assert!(text.contains("done: Done in"), "{text}");
    let j = wait_until(c, &id, "done").await;
    assert_eq!(j["worker_id"], json!("py-echo"));
    assert_eq!(j["percent"], json!(100));
    // the example copies its input, and the library knows the same bytes: one asset
    assert_eq!(j["result_asset_ids"], json!([picture]));
    let (_, list) = c.get("/api/workers").await;
    let me = list
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "py-echo")
        .unwrap();
    assert_eq!(me["classes"], json!(["test"]));
    assert!(me["last_seen"].is_i64());
}

#[tokio::test]
async fn http_worker_contract() {
    let lab = Lab::start(1, 2).await;
    let c = &lab.c;
    let addr = lab.addr;
    let image = lab.image.clone();
    let dir = &lab.dir;

    // the kinds file is in use: the six old kinds plus the two test kinds
    let (_, kinds) = c.get("/api/kinds").await;
    let ids: Vec<&str> = kinds
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![
            "face_closeup",
            "text2img",
            "body_view",
            "pose",
            "upscale",
            "remove_bg",
            "echo",
            "tone",
            "slow"
        ]
    );

    // --- a worker and its token (page side) ---
    let (s, v) = c.post("/api/workers", json!({"id": "Bad Id"})).await;
    assert_eq!(s, 400, "{v}");
    let (s, v) = c
        .post("/api/workers", json!({"id": "py-1", "name": "Test worker"}))
        .await;
    assert_eq!(s, 200, "{v}");
    let token = v["token"].as_str().unwrap().to_string();
    assert!(token.starts_with("alw_"));
    let (s, _) = c.post("/api/workers", json!({"id": "py-1"})).await;
    assert_eq!(s, 409, "the id is taken");
    let (_, list) = c.get("/api/workers").await;
    assert_eq!(list.as_array().unwrap().len(), 1, "no built-in worker here");
    assert_eq!(list[0]["id"], json!("py-1"));
    assert!(list[0].get("token_hash").is_none());

    // --- worker auth ---
    assert_eq!(c.claim(0).await.0, 401, "no token");
    *c.token.lock().unwrap() = Some("alw_wrong".into());
    let (s, v) = c.claim(0).await;
    assert_eq!(s, 401, "wrong token");
    assert!(v["error"].as_str().unwrap().contains("token"));
    *c.token.lock().unwrap() = Some(token.clone());
    let (s, v) = c.claim(0).await;
    assert_eq!(s, 400, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Register first"));

    // --- register ---
    let (s, v) = c
        .wpost("/api/v1/workers/register", json!({"classes": []}))
        .await;
    assert_eq!(s, 400, "{v}");
    let (s, reg) = c
        .wpost(
            "/api/v1/workers/register",
            json!({"classes": ["test"], "capacity": 1}),
        )
        .await;
    assert_eq!(s, 200, "{reg}");
    assert_eq!(reg["contract"], json!(1));
    assert_eq!(reg["worker_id"], json!("py-1"));
    assert_eq!(reg["lease_secs"], json!(1));
    let reg_kinds: Vec<&str> = reg["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["id"].as_str().unwrap())
        .collect();
    assert_eq!(reg_kinds, vec!["echo", "slow"]);
    let (s, v) = c.claim(0).await;
    assert_eq!(s, 204, "nothing queued: {v}");

    // --- submit: unknown kinds and bad parameters are refused ---
    let (s, v) = c
        .post("/api/jobs", json!({"kind": "song", "params": {}}))
        .await;
    assert_eq!(s, 400);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .starts_with("Unknown job kind 'song'. Known kinds: face_closeup, text2img"),
        "{v}"
    );
    let (s, v) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "hi"}}),
        )
        .await;
    assert_eq!(s, 400);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("'picture' is required"),
        "{v}"
    );
    let (s, v) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": 5, "picture": "x"}}),
        )
        .await;
    assert_eq!(s, 400);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("'text' must be a string"),
        "{v}"
    );
    let (s, v) = c.post("/api/jobs", json!({"kind": "echo"})).await;
    assert_eq!(s, 400);
    assert!(v["error"].as_str().unwrap().contains("params"), "{v}");

    // a picture to work on
    let picture = lab.upload_png(0).await;
    let mut picture_bytes = PNG.to_vec();
    picture_bytes.push(0);

    // --- a job through the whole happy path ---
    // the claim waits (long poll) until the job is submitted
    let waiter = {
        let c2 = Client::new(format!("http://{addr}"));
        *c2.token.lock().unwrap() = Some(token.clone());
        tokio::spawn(async move { c2.claim(10).await })
    };
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "hello", "picture": picture}}),
        )
        .await;
    assert_eq!(s, 200, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["kind"], json!("echo"));
    assert_eq!(job["status"], json!("queued"));
    let p: Value = serde_json::from_str(job["params_json"].as_str().unwrap()).unwrap();
    assert!(p["seed"].is_u64(), "a seed is filled in: {p}");
    let (s, claimed) = tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("the long poll answers when the job comes")
        .unwrap();
    assert_eq!(s, 200, "{claimed}");
    assert_eq!(claimed["id"], json!(id));
    assert_eq!(claimed["kind"], json!("echo"));
    assert_eq!(claimed["attempt"], json!(1));
    assert_eq!(claimed["params"]["text"], json!("hello"));
    assert_eq!(claimed["inputs"][0]["param"], json!("picture"));
    assert_eq!(claimed["inputs"][0]["asset_id"], json!(picture));
    assert_eq!(claimed["inputs"][0]["mime"], json!("image/png"));
    assert_eq!(claimed["kind_def"]["label"], json!("Echo (test)"));
    let url = claimed["inputs"][0]["url"].as_str().unwrap().to_string();
    let f = c.wreq(reqwest::Method::GET, &url).send().await.unwrap();
    assert_eq!(f.status(), 200);
    assert_eq!(f.bytes().await.unwrap().as_ref(), &picture_bytes[..]);
    let f = c.req(reqwest::Method::GET, &url).send().await.unwrap();
    assert_eq!(f.status(), 401, "input files need the worker token");
    assert_eq!(c.claim(0).await.0, 204, "capacity 1: no second job");
    let j = c.job(&id).await;
    assert_eq!(j["status"], json!("running"));
    assert_eq!(j["worker_id"], json!("py-1"));
    assert_eq!(j["status_line"], json!("Running on py-1"));

    // progress as JSON, then as multipart with a preview
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id}/progress"),
            json!({"percent": 40, "stage": "Half way"}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["status"], json!("running"));
    assert_eq!(v["percent"], json!(40));
    let j = c.job(&id).await;
    assert_eq!(j["percent"], json!(40));
    assert_eq!(j["status_line"], json!("Half way"));
    assert_eq!(
        c.get(&format!("/api/jobs/{id}/preview")).await.0,
        404,
        "no preview yet"
    );
    let form = reqwest::multipart::Form::new()
        .text("percent", "60")
        .text("stage", "Preview ready")
        .part(
            "preview",
            reqwest::multipart::Part::bytes(PNG.to_vec())
                .file_name("p.png")
                .mime_str("image/png")
                .unwrap(),
        );
    let r = c
        .wreq(
            reqwest::Method::POST,
            &format!("/api/v1/workers/jobs/{id}/progress"),
        )
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let pv = c
        .req(reqwest::Method::GET, &format!("/api/jobs/{id}/preview"))
        .send()
        .await
        .unwrap();
    assert_eq!(pv.status(), 200);
    assert_eq!(pv.headers().get("content-type").unwrap(), "image/png");
    assert_eq!(c.job(&id).await["percent"], json!(60));

    // the result: one picture, meta from the worker
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id}/result"),
            json!({"files": [], "meta": {}}),
        )
        .await;
    assert_eq!(s, 400, "no file: {v}");
    let (s, done) = c
        .send_result(&id, 1, json!({"engine": "echo-worker", "model": "none-1"}))
        .await;
    assert_eq!(s, 200, "{done}");
    assert_eq!(done["status"], json!("done"));
    assert_eq!(done["percent"], json!(100));
    assert!(done["status_line"].as_str().unwrap().starts_with("Done in"));
    let out = done["result_asset_ids"][0].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{out}")).await;
    assert_eq!(a["provenance"]["engine"], json!("echo-worker"));
    assert_eq!(a["provenance"]["model"], json!("none-1"));
    assert_eq!(a["provenance"]["source_kind"], json!("generated"));
    assert_eq!(a["provenance"]["parent_asset_ids"], json!([picture]));
    assert_eq!(a["licence"]["text"], json!("Echoed in a test"));
    // the job is over for the worker
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id}/progress"),
            json!({"percent": 99}),
        )
        .await;
    assert_eq!(s, 409, "{v}");
    assert!(v["error"].as_str().unwrap().contains("done"), "{v}");
    let (s, _) = c
        .wpost("/api/v1/workers/jobs/nope/progress", json!({"percent": 1}))
        .await;
    assert_eq!(s, 404);

    // --- a result file dropped into data/incoming instead of uploaded ---
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "by path", "picture": picture}}),
        )
        .await;
    let id2 = job["id"].as_str().unwrap().to_string();
    let (s, _) = c.claim(0).await;
    assert_eq!(s, 200);
    let incoming = dir.path().join("data").join("incoming");
    let mut bytes = PNG.to_vec();
    bytes.push(77);
    std::fs::write(incoming.join("echo-out.png"), &bytes).unwrap();
    for bad in ["../artlab.db", "assets/x.png", "/etc/passwd", "incoming"] {
        let (s, v) = c
            .wpost(
                &format!("/api/v1/workers/jobs/{id2}/result"),
                json!({"files": [{"path": bad}]}),
            )
            .await;
        assert_eq!(s, 400, "{bad}: {v}");
    }
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id2}/result"),
            json!({"files": [{"path": "incoming/echo-out.png"}], "meta": {"engine": "echo-worker"}}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["status"], json!("done"));
    assert!(
        !incoming.join("echo-out.png").exists(),
        "the incoming file is moved into the library"
    );
    let out2 = v["result_asset_ids"][0].as_str().unwrap();
    let f = c
        .req(reqwest::Method::GET, &format!("/files/{out2}"))
        .send()
        .await
        .unwrap();
    assert_eq!(f.bytes().await.unwrap().as_ref(), &bytes[..]);

    // --- fail: retryable goes back in line, the last try fails for good ---
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "fails", "picture": picture}}),
        )
        .await;
    let id3 = job["id"].as_str().unwrap().to_string();
    let (s, claimed) = c.claim(0).await;
    assert_eq!(s, 200);
    assert_eq!(claimed["id"], json!(id3));
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id3}/fail"),
            json!({"error": "engine hiccup", "retryable": true}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["status"], json!("queued"));
    assert_eq!(v["attempts"], json!(1));
    assert_eq!(v["error"], json!("engine hiccup"));
    assert!(
        v["status_line"].as_str().unwrap().contains("Back in line"),
        "{v}"
    );
    let (s, claimed) = c.claim(0).await;
    assert_eq!(s, 200);
    assert_eq!(claimed["id"], json!(id3));
    assert_eq!(claimed["attempt"], json!(2));
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id3}/fail"),
            json!({"error": "engine hiccup again", "retryable": true}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        v["status"],
        json!("failed"),
        "two tries were the limit: {v}"
    );
    assert_eq!(v["error"], json!("engine hiccup again"));
    assert!(v["status_line"]
        .as_str()
        .unwrap()
        .starts_with("Failed: engine hiccup again"));

    // --- the lease: no heartbeat, the job goes back in line; progress keeps it ---
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "quiet worker", "picture": picture}}),
        )
        .await;
    let id4 = job["id"].as_str().unwrap().to_string();
    let (s, _) = c.claim(0).await;
    assert_eq!(s, 200);
    let back = wait_until(c, &id4, "queued").await;
    assert!(
        back["status_line"]
            .as_str()
            .unwrap()
            .contains("stopped answering"),
        "{back}"
    );
    assert_eq!(back["attempts"], json!(1));
    assert!(back["worker_id"].is_null());
    let (s, claimed) = c.claim(0).await;
    assert_eq!(s, 200);
    assert_eq!(claimed["id"], json!(id4));
    for i in 0..5 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let (s, v) = c
            .wpost(
                &format!("/api/v1/workers/jobs/{id4}/progress"),
                json!({"percent": i * 10}),
            )
            .await;
        assert_eq!(s, 200, "progress keeps the lease alive: {v}");
    }
    assert_eq!(c.job(&id4).await["status"], json!("running"));
    let (s, hb) = c
        .wpost(
            "/api/v1/workers/heartbeat",
            json!({"running": [id4, "ghost"]}),
        )
        .await;
    assert_eq!(s, 200, "{hb}");
    assert_eq!(hb["jobs"][0]["id"], json!(id4));
    assert_eq!(hb["stop"], json!(["ghost"]));
    // now silence: the second try is the last one, so the job fails
    let gone = wait_until(c, &id4, "failed").await;
    assert!(
        gone["error"]
            .as_str()
            .unwrap()
            .contains("stopped answering"),
        "{gone}"
    );
    assert_eq!(gone["attempts"], json!(2));

    // --- too long for its kind ---
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "slow", "params": {"text": "x"}}),
        )
        .await;
    let id5 = job["id"].as_str().unwrap().to_string();
    let (s, _) = c.claim(0).await;
    assert_eq!(s, 200);
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(400)).await;
        let _ = c
            .wpost(
                &format!("/api/v1/workers/jobs/{id5}/progress"),
                json!({"stage": "still going"}),
            )
            .await;
    }
    let late = wait_until(c, &id5, "failed").await;
    assert!(
        late["error"].as_str().unwrap().contains("longer than"),
        "{late}"
    );

    // --- cancel from the page: the worker hears it ---
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "cancel me", "picture": picture}}),
        )
        .await;
    let id6 = job["id"].as_str().unwrap().to_string();
    let (s, _) = c.claim(0).await;
    assert_eq!(s, 200);
    let (s, v) = c.post(&format!("/api/jobs/{id6}/cancel"), json!({})).await;
    assert_eq!(s, 200, "{v}");
    let (_, hb) = c
        .wpost("/api/v1/workers/heartbeat", json!({"running": [id6]}))
        .await;
    assert_eq!(hb["stop"], json!([id6]));
    let (s, v) = c
        .wpost(
            &format!("/api/v1/workers/jobs/{id6}/progress"),
            json!({"percent": 10}),
        )
        .await;
    assert_eq!(s, 409);
    assert!(v["error"].as_str().unwrap().contains("cancelled"), "{v}");
    let (s, _) = c.send_result(&id6, 6, json!({})).await;
    assert_eq!(s, 409, "a late result is refused");
    let (s, v) = c.wget(&format!("/api/v1/workers/jobs/{id6}")).await;
    assert_eq!(s, 200);
    assert_eq!(v["status"], json!("cancelled"));

    // --- a second worker cannot touch the first one's job; revoked tokens stop working ---
    let (_, w2) = c.post("/api/workers", json!({"id": "py-2"})).await;
    let c2 = Client::new(format!("http://{addr}"));
    *c2.token.lock().unwrap() = Some(w2["token"].as_str().unwrap().to_string());
    c2.wpost("/api/v1/workers/register", json!({"classes": ["test"]}))
        .await;
    let (_, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "mine", "picture": picture}}),
        )
        .await;
    let id7 = job["id"].as_str().unwrap().to_string();
    let (s, claimed) = c.claim(0).await;
    assert_eq!(s, 200);
    assert_eq!(claimed["id"], json!(id7));
    assert_eq!(c2.claim(0).await.0, 204, "already taken");
    let (s, _) = c2
        .wpost(
            &format!("/api/v1/workers/jobs/{id7}/progress"),
            json!({"percent": 1}),
        )
        .await;
    assert_eq!(s, 409);
    let (s, v) = c2.send_result(&id7, 7, json!({})).await;
    assert_eq!(s, 409, "{v}");
    let (s, _) = c.post("/api/workers/py-2/revoke", json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(c2.claim(0).await.0, 401, "revoked");
    assert_eq!(c.post("/api/workers/nope/revoke", json!({})).await.0, 404);
    let (s, _) = c.send_result(&id7, 8, json!({})).await;
    assert_eq!(s, 200);

    // --- card jobs: nobody serves them, then the gate opens before the claim ---
    let (_, job) = c.post("/api/jobs", json!({"prompt": "a lamp"})).await;
    let id8 = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["kind"], json!("text2img"));
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let j = c.job(&id8).await;
    assert_eq!(j["status"], json!("queued"));
    assert_eq!(
        j["status_line"],
        json!("Waiting for a worker that can do this")
    );
    assert!(!image.is_up().await, "no card for a job nobody can take");
    // the worker now serves comfyui too: the scheduler starts the (slow) engine
    let (s, _) = c
        .wpost(
            "/api/v1/workers/register",
            json!({"classes": ["test", "comfyui"]}),
        )
        .await;
    assert_eq!(s, 200);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (s, v) = c.claim(0).await;
    assert_eq!(s, 204, "the card is not ours yet: {v}");
    let (s, claimed) = c.claim(10).await;
    assert_eq!(s, 200, "{claimed}");
    assert_eq!(claimed["id"], json!(id8));
    assert!(image.is_up().await);
    let (_, st) = c.get("/api/status").await;
    assert!(!st["lease"].is_null(), "{st}");
    assert_eq!(st["comfy_up"], json!(true));
    let lines = c.job(&id8).await;
    assert_eq!(lines["status"], json!("running"));
    let (s, done) = c
        .send_result(
            &id8,
            9,
            json!({"engine": "comfyui", "model": "sdxl.safetensors"}),
        )
        .await;
    assert_eq!(s, 200, "{done}");
    let out8 = done["result_asset_ids"][0].as_str().unwrap();
    let (_, a) = c.get(&format!("/api/assets/{out8}")).await;
    assert_eq!(a["provenance"]["prompt"], json!("a lamp"));
    assert_eq!(a["provenance"]["model"], json!("sdxl.safetensors"));
    assert_eq!(
        a["licence"]["text"],
        json!("Made at home with a local model, private use")
    );
    let (_, list) = c.get("/api/workers").await;
    let py1 = list
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["id"] == "py-1")
        .unwrap();
    assert_eq!(py1["classes"], json!(["test", "comfyui"]));
    assert_eq!(py1["running"], json!(0));
}

/// A voice worker hands back wav and mp3: stored with the audio type, served with it,
/// listed in the library, no thumbnail and no failure; a picture kind still refuses audio.
#[tokio::test]
async fn audio_results_are_stored_and_served() {
    let lab = Lab::start(90, 3).await;
    let c = &lab.c;
    let (_, w) = c
        .post(
            "/api/workers",
            json!({"id": "audio-1", "name": "Audio test"}),
        )
        .await;
    *c.token.lock().unwrap() = Some(w["token"].as_str().unwrap().to_string());
    let (s, reg) = c
        .wpost(
            "/api/v1/workers/register",
            json!({"classes": ["audio-test", "test"], "capacity": 1}),
        )
        .await;
    assert_eq!(s, 200, "{reg}");

    let upload = |id: String, name: &'static str, bytes: Vec<u8>| async move {
        let form = reqwest::multipart::Form::new().part(
            "file",
            reqwest::multipart::Part::bytes(bytes)
                .file_name(name)
                .mime_str("application/octet-stream")
                .unwrap(),
        );
        let r = c
            .wreq(
                reqwest::Method::POST,
                &format!("/api/v1/workers/jobs/{id}/result"),
            )
            .multipart(form)
            .send()
            .await
            .unwrap();
        (
            r.status().as_u16(),
            r.json::<Value>().await.unwrap_or(Value::Null),
        )
    };

    // the picture kind refuses audio
    let picture = lab.upload_png(7).await;
    let (s, job) = c
        .post(
            "/api/jobs",
            json!({"kind": "echo", "params": {"text": "x", "picture": picture}}),
        )
        .await;
    assert_eq!(s, 200, "{job}");
    let (s, claimed) = c.claim(5).await;
    assert_eq!(s, 200, "{claimed}");
    let echo_id = claimed["id"].as_str().unwrap().to_string();
    let (s, v) = upload(echo_id.clone(), "x.wav", WAV.to_vec()).await;
    assert_eq!(s, 400, "{v}");
    assert!(v["error"].as_str().unwrap().contains("audio/wav"), "{v}");
    c.wpost(
        &format!("/api/v1/workers/jobs/{echo_id}/fail"),
        json!({"error": "test over", "retryable": false}),
    )
    .await;

    // wav (no extension in the name) and mp3 (a wrong name): both found by their bytes
    for (tag, name, bytes, mime, ext) in [
        ("wav", "speech", WAV.to_vec(), "audio/wav", "wav"),
        ("mp3", "sound.dat", MP3.to_vec(), "audio/mpeg", "mp3"),
    ] {
        let (s, job) = c
            .post(
                "/api/jobs",
                json!({"kind": "tone", "params": {"text": tag}}),
            )
            .await;
        assert_eq!(s, 200, "{job}");
        let (s, claimed) = c.claim(5).await;
        assert_eq!(s, 200, "{claimed}");
        assert_eq!(claimed["kind"], json!("tone"));
        let id = claimed["id"].as_str().unwrap().to_string();
        let (s, done) = upload(id, name, bytes.clone()).await;
        assert_eq!(s, 200, "{done}");
        assert_eq!(done["status"], json!("done"), "no thumbnail error here");
        let asset_id = done["result_asset_ids"][0].as_str().unwrap().to_string();

        let (_, a) = c.get(&format!("/api/assets/{asset_id}")).await;
        assert_eq!(a["asset"]["mime"], json!(mime));
        assert_eq!(a["asset"]["kind"], json!("audio"));
        let path = a["asset"]["path"].as_str().unwrap();
        assert!(path.ends_with(&format!(".{ext}")), "{a}");
        assert_eq!(a["licence"]["text"], json!("A test tone, private use"));
        assert_eq!(a["provenance"]["source_kind"], json!("generated"));

        // the file route: the bytes, with the audio type
        let r = c
            .req(reqwest::Method::GET, &format!("/files/{asset_id}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.headers()["content-type"], mime);
        assert_eq!(r.bytes().await.unwrap().as_ref(), bytes.as_slice());

        // the gallery lists it; no thumbnail was made; asking for one does not fail
        let (_, list) = c.get("/api/assets").await;
        let item = list
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["id"] == json!(asset_id))
            .expect("in the library list");
        assert_eq!(item["mime"], json!(mime));
        let hash = blake3::hash(&bytes).to_hex().to_string();
        let thumb = lab.dir.path().join("data/thumbs");
        assert!(!thumb.join(format!("{hash}.webp")).exists());
        let r = c
            .req(reqwest::Method::GET, &format!("/thumbs/{asset_id}"))
            .send()
            .await
            .unwrap();
        assert!(r.status().is_success(), "{}", r.status());
    }
}
