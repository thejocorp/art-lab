//! One end-to-end run through the HTTP API with fake engines:
//! login, import a character, make a face job that needs the Heretic OK,
//! watch the events, mark the canon face, make an SDXL job.

use artlab_core::{ChatEngine, EngineResult, ImageEngine, OutputImage, Progress};
use artlab_server::config::Config;
use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x08\0\0\0\x08\x08\x06\0\0\0";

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
    up: AtomicBool,
    uploads: Mutex<Vec<String>>,
    graphs: Mutex<Vec<Value>>,
    counter: AtomicUsize,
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
        self.uploads.lock().unwrap().push(name.to_string());
        Ok(name.to_string())
    }
    async fn run(
        &self,
        graph: Value,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>> {
        self.graphs.lock().unwrap().push(graph);
        progress(Progress::Step { step: 1, total: 2 });
        progress(Progress::Step { step: 2, total: 2 });
        let n = self.counter.fetch_add(1, Ordering::SeqCst);
        // a distinct picture each time (different bytes -> different hash)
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
        Ok(())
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
        let s = r.status().as_u16();
        (s, r.json().await.unwrap_or(Value::Null))
    }
    async fn send(&self, method: reqwest::Method, path: &str, body: Value) -> (u16, Value) {
        let r = self.req(method, path).json(&body).send().await.unwrap();
        let s = r.status().as_u16();
        if let Some(c) = r.headers().get("set-cookie") {
            let c = c.to_str().unwrap().split(';').next().unwrap().to_string();
            *self.cookie.lock().unwrap() = Some(c);
        }
        (s, r.json().await.unwrap_or(Value::Null))
    }
    async fn post(&self, path: &str, body: Value) -> (u16, Value) {
        self.send(reqwest::Method::POST, path, body).await
    }
}

/// Server warnings (failed API calls log "api: ...") show up in a failing test's output.
fn init_logs() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "warn".into()),
        )
        .with_test_writer()
        .try_init();
}

async fn wait_for_status(c: &Client, id: &str, want: &str) -> Value {
    for _ in 0..200 {
        let (_, j) = c.get(&format!("/api/jobs/{id}")).await;
        if j["status"] == want {
            return j;
        }
        if j["status"] == "failed" && want != "failed" {
            panic!("job failed: {}", j["status_line"]);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job {id} never reached {want}");
}

#[tokio::test]
async fn login_import_job_events() {
    init_logs();
    let dir = tempfile::tempdir().unwrap();
    let chars = dir.path().join("chars");
    let g0 = chars.join("g0ter");
    std::fs::create_dir_all(&g0).unwrap();
    std::fs::write(g0.join("01-face.png"), PNG).unwrap();
    let mut other = PNG.to_vec();
    other.push(7);
    std::fs::write(g0.join("02-side.png"), other).unwrap();
    std::fs::write(g0.join("README.md"), "notes").unwrap();

    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        data_dir: dir.path().join("data"),
        password_hash: artlab_server::auth::hash_password("secret-for-test").unwrap(),
        engine_helper: "none".into(),
        idle_secs: 1,
        lease_ttl_secs: 60,
        import_roots: vec![chars.clone()],
        // the card keeper on, with its files in this test's folder (tests/card.rs has the game cases)
        card_dir: Some(dir.path().join("card")),
        ..Config::default()
    };
    let chat = Arc::new(FakeChat {
        up: AtomicBool::new(true),
        stops: AtomicUsize::new(0),
        starts: AtomicUsize::new(0),
    });
    let image = Arc::new(FakeImage {
        up: AtomicBool::new(false),
        uploads: Mutex::new(vec![]),
        graphs: Mutex::new(vec![]),
        counter: AtomicUsize::new(0),
    });
    let state = artlab_server::build_state(cfg, chat.clone(), image.clone())
        .await
        .unwrap();
    let _worker = artlab_server::spawn_worker(state.clone());
    let app = artlab_server::app(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let c = Client {
        http: reqwest::Client::new(),
        base: format!("http://{addr}"),
        cookie: Mutex::new(None),
    };

    // page + login
    let html = reqwest::get(format!("http://{addr}/")).await.unwrap();
    assert_eq!(html.status(), 200);
    assert_eq!(c.get("/api/characters").await.0, 401);
    assert_eq!(
        c.post("/api/login", json!({"password": "nope"})).await.0,
        401
    );
    assert!(c.cookie.lock().unwrap().is_none());
    let (s, _) = c
        .post("/api/login", json!({"password": "secret-for-test"}))
        .await;
    assert_eq!(s, 200);
    let cookie = c.cookie.lock().unwrap().clone().unwrap();
    assert!(cookie.starts_with("artlab_session="));
    assert_eq!(c.get("/api/me").await.1["logged_in"], json!(true));

    // events stream (open before the job so nothing is missed)
    let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(vec![]));
    let ev2 = events.clone();
    let resp = c
        .req(reqwest::Method::GET, "/api/events")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert!(resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with("text/event-stream"));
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
                if !name.is_empty() {
                    let v: Value = serde_json::from_str(&data).unwrap_or(Value::Null);
                    ev2.lock().unwrap().push((name, v));
                }
            }
        }
    });

    // import
    let (s, v) = c
        .post(
            "/api/characters/import",
            json!({"path": g0.to_str().unwrap()}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["added"], json!(2));
    assert_eq!(v["skipped_files"], json!(["README.md"]));
    assert_eq!(v["character"]["name"], json!("G0ter"));
    assert_eq!(v["character"]["slug"], json!("g0ter"));
    // again: nothing new
    let (_, v) = c
        .post(
            "/api/characters/import",
            json!({"path": g0.to_str().unwrap()}),
        )
        .await;
    assert_eq!(v["added"], json!(0));
    assert_eq!(v["already_there"], json!(2));
    // outside the allowed roots
    let (s, _) = c
        .post("/api/characters/import", json!({"path": "/etc"}))
        .await;
    assert_eq!(s, 400);

    let (_, ch) = c.get("/api/characters/g0ter").await;
    let refs: Vec<String> = ch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(refs.len(), 2);
    assert!(ch["face_prompt"].as_str().unwrap().contains("G0ter"));

    // face job: Heretic is up, so it must wait for the OK
    let (s, job) = c
        .post(
            "/api/characters/g0ter/face",
            json!({"refs": refs, "seed": 42}),
        )
        .await;
    assert_eq!(s, 200, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let j = wait_for_status(&c, &id, "waiting_ok").await;
    assert_eq!(
        j["status_line"],
        json!("Waiting for your OK to pause the local model")
    );
    assert_eq!(chat.stops.load(Ordering::SeqCst), 0);
    // a second job queued meanwhile waits too; once the card is ours it runs without its own OK
    let (_, job_b) = c
        .post("/api/jobs", json!({"prompt": "a second one", "seed": 8}))
        .await;
    let id_b = job_b["id"].as_str().unwrap().to_string();
    wait_for_status(&c, &id_b, "waiting_ok").await;

    let (s, _) = c.post(&format!("/api/jobs/{id}/ok"), json!({})).await;
    assert_eq!(s, 200);
    let j = wait_for_status(&c, &id, "done").await;
    assert!(j["status_line"].as_str().unwrap().starts_with("Done in"));
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
    wait_for_status(&c, &id_b, "done").await;
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
    assert!(image.is_up().await);
    assert_eq!(image.uploads.lock().unwrap().len(), 2);
    let graph = image.graphs.lock().unwrap()[0].clone();
    assert_eq!(graph["noise"]["inputs"]["noise_seed"], json!(42));
    assert!(graph.get("ref3_load").is_none());
    assert_eq!(
        graph["guider"]["inputs"]["positive"],
        json!(["ref2_pos", 0])
    );

    // the result: an asset with provenance, linked to the character
    let result_id = j["result_asset_ids"][0].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{result_id}")).await;
    assert_eq!(a["provenance"]["source_kind"], json!("generated"));
    assert_eq!(a["provenance"]["engine"], json!("comfyui"));
    assert_eq!(
        a["provenance"]["model"],
        json!("flux-2-klein-4b-fp8.safetensors")
    );
    assert_eq!(a["provenance"]["seed"], json!(42));
    assert_eq!(
        a["provenance"]["parent_asset_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(a["licence"]["commercial_ok"], json!(false));
    assert_eq!(a["characters"][0]["role"], json!("generated"));
    let file = c
        .req(reqwest::Method::GET, &format!("/files/{result_id}"))
        .send()
        .await
        .unwrap();
    assert_eq!(file.headers().get("content-type").unwrap(), "image/png");

    // canon face
    let (s, _) = c
        .post("/api/characters/g0ter/canon", json!({"asset_id": refs[0]}))
        .await;
    assert_eq!(s, 400, "a reference cannot be the canon face");
    let (s, v) = c
        .post(
            "/api/characters/g0ter/canon",
            json!({"asset_id": result_id}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["canon_face"], json!(result_id));

    // second job while the lease is held: no OK needed
    let (s, job2) = c
        .post(
            "/api/jobs",
            json!({"prompt": "a stone corridor", "seed": 7}),
        )
        .await;
    assert_eq!(s, 200, "{job2}");
    let id2 = job2["id"].as_str().unwrap().to_string();
    wait_for_status(&c, &id2, "done").await;
    assert_eq!(chat.stops.load(Ordering::SeqCst), 1);
    let graph = image.graphs.lock().unwrap()[2].clone();
    assert_eq!(graph["sampler"]["inputs"]["seed"], json!(7));
    assert_eq!(graph["sampler"]["inputs"]["steps"], json!(25));

    // idle: the card goes back and Heretic comes back
    for _ in 0..100 {
        if chat.is_up().await && !image.is_up().await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        chat.is_up().await,
        "Heretic should be back after the idle time"
    );
    assert!(!image.is_up().await);
    assert_eq!(chat.starts.load(Ordering::SeqCst), 1);
    let (_, st) = c.get("/api/status").await;
    assert!(st["lease"].is_null());
    assert_eq!(st["heretic_up"], json!(true));
    // the page says "the local model", never the model's own name
    assert_eq!(
        st["sentence"],
        json!("The local model has the card. A picture job will ask to pause it.")
    );

    // cancel a queued job: make Heretic "up" so the next job waits, then cancel it
    let (_, job3) = c.post("/api/jobs", json!({"prompt": "x"})).await;
    let id3 = job3["id"].as_str().unwrap().to_string();
    wait_for_status(&c, &id3, "waiting_ok").await;
    let (s, v) = c.post(&format!("/api/jobs/{id3}/cancel"), json!({})).await;
    assert_eq!(s, 200);
    assert_eq!(v["status"], json!("cancelled"));

    // events seen
    tokio::time::sleep(Duration::from_millis(200)).await;
    let ev = events.lock().unwrap().clone();
    let statuses: Vec<String> = ev
        .iter()
        .filter(|(n, _)| n == "job")
        .filter(|(_, v)| v["id"] == json!(id))
        .map(|(_, v)| v["status"].as_str().unwrap().to_string())
        .collect();
    assert!(statuses.contains(&"waiting_ok".to_string()), "{statuses:?}");
    assert!(statuses.contains(&"running".to_string()), "{statuses:?}");
    assert!(statuses.contains(&"done".to_string()), "{statuses:?}");
    let lines: Vec<String> = ev
        .iter()
        .filter(|(_, v)| v["id"] == json!(id))
        .map(|(_, v)| v["status_line"].as_str().unwrap().to_string())
        .collect();
    assert!(
        lines.iter().any(|l| l == "Pausing the local model"),
        "{lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("Starting the image engine")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l == "Making the picture: step 2 of 2"),
        "{lines:?}"
    );
    assert!(ev.iter().any(|(n, _)| n == "engines"));

    // logout ends the session
    c.post("/api/logout", json!({})).await;
    assert_eq!(c.get("/api/characters").await.0, 401);
}

/// A tools helper that "cuts out" a picture by handing back a different PNG.
struct FakeTools {
    calls: AtomicUsize,
}
#[async_trait]
impl artlab_core::EngineControl for FakeTools {
    async fn run(&self, verb: artlab_core::EngineVerb) -> EngineResult<String> {
        Err(artlab_core::EngineError::Other(format!(
            "no {}",
            verb.as_str()
        )))
    }
    async fn run_pipe(
        &self,
        verb: artlab_core::EngineVerb,
        stdin: Vec<u8>,
    ) -> EngineResult<Vec<u8>> {
        assert_eq!(verb, artlab_core::EngineVerb::Rembg);
        assert!(stdin.starts_with(b"\x89PNG"));
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut out = PNG.to_vec();
        out.extend_from_slice(b"cut-out-with-alpha-padding-so-it-is-long-enough-to-count-as-a-picture-0123456789-0123456789-0123456789");
        Ok(out)
    }
}

/// Milestone 2 flow: look notes drive the prompts, the builder steps (body sheet,
/// choices, poses), the Make page, the edit tools, uploads and the archive.
#[tokio::test]
async fn m2_steps_make_tools_upload_archive() {
    init_logs();
    let dir = tempfile::tempdir().unwrap();
    let chars = dir.path().join("chars");
    let g0 = chars.join("g0ter");
    std::fs::create_dir_all(g0.join("3d")).unwrap();
    for (i, name) in ["01-full-side.png", "03-full-front.png", "09-head-3q.png"]
        .iter()
        .enumerate()
    {
        let mut b = PNG.to_vec();
        b.push(100 + i as u8);
        std::fs::write(g0.join(name), b).unwrap();
    }
    std::fs::write(
        g0.join("3d/g0ter-light.glb"),
        b"glTF\x02\0\0\0fake-binary-gltf",
    )
    .unwrap();
    std::fs::write(g0.join("3d/g0ter-preview.png"), PNG).unwrap();

    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        data_dir: dir.path().join("data"),
        password_hash: artlab_server::auth::hash_password("pw").unwrap(),
        engine_helper: "none".into(),
        idle_secs: 600,
        lease_ttl_secs: 600,
        import_roots: vec![chars.clone()],
        // the card keeper off: the GPU lease alone, as before M3
        card_keeper: false,
        ..Config::default()
    };
    let chat = Arc::new(FakeChat {
        up: AtomicBool::new(false),
        stops: AtomicUsize::new(0),
        starts: AtomicUsize::new(0),
    });
    let image = Arc::new(FakeImage {
        up: AtomicBool::new(false),
        uploads: Mutex::new(vec![]),
        graphs: Mutex::new(vec![]),
        counter: AtomicUsize::new(10),
    });
    let tools = Arc::new(FakeTools {
        calls: AtomicUsize::new(0),
    });
    let state =
        artlab_server::build_state_with_tools(cfg, chat.clone(), image.clone(), tools.clone())
            .await
            .unwrap();
    let _worker = artlab_server::spawn_worker(state.clone());
    let app = artlab_server::app(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = Client {
        http: reqwest::Client::new(),
        base: format!("http://{addr}"),
        cookie: Mutex::new(None),
    };
    c.post("/api/login", json!({"password": "pw"})).await;
    let (s, v) = c
        .post(
            "/api/characters/import",
            json!({"path": g0.to_str().unwrap()}),
        )
        .await;
    assert_eq!(s, 200, "{v}");

    // the default look notes are there and the face prompt is built from them
    let (_, ch) = c.get("/api/characters/g0ter").await;
    assert!(ch["look"].as_str().unwrap().contains("masked"));
    let face = ch["prompts"]["face"].as_str().unwrap();
    assert!(face.contains("fully masked"), "{face}");
    assert!(!face.contains("hair"));
    // thumbnails exist for the references
    let ref_ids: Vec<String> = ch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap().to_string())
        .collect();
    let t = c
        .req(reqwest::Method::GET, &format!("/thumbs/{}", ref_ids[0]))
        .send()
        .await
        .unwrap();
    assert_eq!(t.status(), 200);
    // the test PNG is a bare header the thumbnailer cannot decode: the full file comes back
    assert_eq!(t.headers().get("content-type").unwrap(), "image/png");

    // edit the look: prompts change
    let (s, v) = c
        .send(
            reqwest::Method::PUT,
            "/api/characters/g0ter/look",
            json!({"look": "a tall knight in red"}),
        )
        .await;
    assert_eq!(s, 200);
    assert!(v["prompts"]["face"]
        .as_str()
        .unwrap()
        .contains("G0ter is a tall knight in red"));
    assert!(v["prompts"]["body"]["side"]
        .as_str()
        .unwrap()
        .contains("in profile"));

    // body sheet needs a main face first
    let (s, v) = c.post("/api/characters/g0ter/body", json!({})).await;
    assert_eq!(s, 400);
    assert!(v["error"].as_str().unwrap().contains("main face"));

    // step 1 + 2: a face, then make it the main face
    let (_, job) = c
        .post(
            "/api/characters/g0ter/face",
            json!({"refs": [ref_ids[2]], "seed": 1}),
        )
        .await;
    let j = wait_for_status(&c, job["id"].as_str().unwrap(), "done").await;
    let face_id = j["result_asset_ids"][0].as_str().unwrap().to_string();
    let (s, v) = c
        .post("/api/characters/g0ter/choose", json!({"asset_id": face_id}))
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["steps"]["face"], json!(face_id));
    assert_eq!(v["canon_face"], json!(face_id));

    // step 3: three jobs, main face first, then the "full" references by name
    let (s, jobs) = c.post("/api/characters/g0ter/body", json!({})).await;
    assert_eq!(s, 200, "{jobs}");
    assert_eq!(jobs.as_array().unwrap().len(), 3);
    let p: Value = serde_json::from_str(jobs[0]["params_json"].as_str().unwrap()).unwrap();
    assert_eq!(p["label"], json!("front"));
    assert_eq!(p["step"], json!("body"));
    assert_eq!(p["refs"][0], json!(face_id));
    assert_eq!(p["refs"].as_array().unwrap().len(), 3);
    assert!(p["prompt"].as_str().unwrap().contains("from the front"));
    let mut body_ids = Vec::new();
    for j in jobs.as_array().unwrap() {
        let d = wait_for_status(&c, j["id"].as_str().unwrap(), "done").await;
        body_ids.push(d["result_asset_ids"][0].as_str().unwrap().to_string());
    }
    // the results carry step and label; poses need a chosen view first
    let (_, ch) = c.get("/api/characters/g0ter").await;
    let front = ch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["label"] == "front")
        .unwrap();
    assert_eq!(front["step"], json!("body"));
    assert_eq!(front["chosen"], json!(false));
    let (s, v) = c.post("/api/characters/g0ter/poses", json!({})).await;
    assert_eq!(s, 400);
    assert!(v["error"].as_str().unwrap().contains("front view"));
    let (s, v) = c
        .post(
            "/api/characters/g0ter/choose",
            json!({"asset_id": body_ids[0]}),
        )
        .await;
    assert_eq!(s, 200);
    assert_eq!(v["steps"]["body"]["front"], json!(body_ids[0]));
    assert!(v["steps"]["body"]["side"].is_null());

    // step 4: four pose jobs from the main face + the chosen front view
    let (s, jobs) = c
        .post(
            "/api/characters/g0ter/poses",
            json!({"poses": ["standing", "sitting"]}),
        )
        .await;
    assert_eq!(s, 200, "{jobs}");
    assert_eq!(jobs.as_array().unwrap().len(), 2);
    let p: Value = serde_json::from_str(jobs[1]["params_json"].as_str().unwrap()).unwrap();
    assert_eq!(p["refs"], json!([face_id, body_ids[0]]));
    assert_eq!(p["label"], json!("sitting"));
    let d = wait_for_status(&c, jobs[1]["id"].as_str().unwrap(), "done").await;
    let sit = d["result_asset_ids"][0].as_str().unwrap().to_string();
    let (s, v) = c
        .post("/api/characters/g0ter/choose", json!({"asset_id": sit}))
        .await;
    assert_eq!(s, 200, "{v}");
    let (_, ch) = c.get("/api/characters/g0ter").await;
    assert_eq!(ch["steps"]["pose"]["sitting"], json!(sit));

    // the 3D model and its preview
    let (s, v) = c
        .post(
            "/api/characters/g0ter/model",
            json!({"path": g0.join("3d/g0ter-light.glb").to_str().unwrap()}),
        )
        .await;
    assert_eq!(s, 200, "{v}");
    let model = v["model3d"].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{model}")).await;
    assert_eq!(a["asset"]["mime"], json!("model/gltf-binary"));
    assert_eq!(a["asset"]["kind"], json!("model3d"));
    assert_eq!(
        a["licence"]["text"],
        json!("Meshy output from the owner's account")
    );
    assert_eq!(a["provenance"]["source_kind"], json!("derived"));
    let previews = v["assets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["role"] == "model3d" && a["mime"] == "image/png")
        .count();
    assert_eq!(previews, 1);
    let f = c
        .req(reqwest::Method::GET, &format!("/files/{model}"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        f.headers().get("content-type").unwrap(),
        "model/gltf-binary"
    );

    // Make: a 3D-print object with a side view = two jobs, same seed, preset text added
    let (_, info) = c.get("/api/make").await;
    assert!(info["models"].as_array().unwrap().len() >= 2);
    // the System drawer lists the Make bigger models too
    assert_eq!(
        info["upscale_models"],
        json!(["4x-UltraSharp.safetensors", "RealESRGAN_x4plus.safetensors"])
    );
    let (s, jobs) = c
        .post(
            "/api/make",
            json!({"words": "a small vase", "preset": "print3d", "model": "klein-text2img", "size": "portrait", "side_view": true}),
        )
        .await;
    assert_eq!(s, 200, "{jobs}");
    assert_eq!(jobs.as_array().unwrap().len(), 2);
    let p0: Value = serde_json::from_str(jobs[0]["params_json"].as_str().unwrap()).unwrap();
    let p1: Value = serde_json::from_str(jobs[1]["params_json"].as_str().unwrap()).unwrap();
    assert_eq!(p0["seed"], p1["seed"]);
    assert_eq!(p0["template"], json!("klein-text2img"));
    assert_eq!(p0["height"], json!(1216));
    assert!(p0["prompt"].as_str().unwrap().contains("3D printing"));
    assert!(p1["prompt"]
        .as_str()
        .unwrap()
        .contains("from the left side"));
    assert_eq!(p1["label"], json!("print3d-side"));
    let d = wait_for_status(&c, jobs[0]["id"].as_str().unwrap(), "done").await;
    let made = d["result_asset_ids"][0].as_str().unwrap().to_string();
    let (s, v) = c
        .post("/api/make", json!({"words": "", "preset": ""}))
        .await;
    assert_eq!(s, 400, "{v}");
    let graph = image.graphs.lock().unwrap().last().unwrap().clone();
    assert!(graph.get("ref1_load").is_none());
    assert_eq!(graph["latent"]["inputs"]["width"], json!(832));

    // Make bigger: a derived picture with the parent recorded
    let (s, job) = c
        .post(
            &format!("/api/assets/{made}/bigger"),
            json!({"model": "RealESRGAN_x4plus.safetensors"}),
        )
        .await;
    assert_eq!(s, 200, "{job}");
    let d = wait_for_status(&c, job["id"].as_str().unwrap(), "done").await;
    let big = d["result_asset_ids"][0].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{big}")).await;
    assert_eq!(a["provenance"]["source_kind"], json!("derived"));
    assert_eq!(a["provenance"]["parent_asset_ids"], json!([made]));
    assert_eq!(
        a["provenance"]["model"],
        json!("RealESRGAN_x4plus.safetensors")
    );
    assert!(a["licence"]["text"].as_str().unwrap().contains("upscale"));
    let graph = image.graphs.lock().unwrap().last().unwrap().clone();
    assert_eq!(graph["model"]["class_type"], json!("UpscaleModelLoader"));
    assert_eq!(
        graph["model"]["inputs"]["model_name"],
        json!("RealESRGAN_x4plus.safetensors")
    );
    let (s, _) = c
        .post(
            &format!("/api/assets/{made}/bigger"),
            json!({"model": "nope"}),
        )
        .await;
    assert_eq!(s, 400);

    // Remove background: no card needed, result linked like its parent (a body view)
    let (s, job) = c
        .post(&format!("/api/assets/{}/remove-bg", body_ids[1]), json!({}))
        .await;
    assert_eq!(s, 200, "{job}");
    let d = wait_for_status(&c, job["id"].as_str().unwrap(), "done").await;
    assert_eq!(tools.calls.load(Ordering::SeqCst), 1);
    let cut = d["result_asset_ids"][0].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{cut}")).await;
    assert_eq!(a["provenance"]["engine"], json!("rembg"));
    assert_eq!(a["provenance"]["parent_asset_ids"], json!([body_ids[1]]));
    assert!(a["licence"]["text"].as_str().unwrap().contains("rembg"));
    assert_eq!(a["characters"][0]["label"], json!("side"));
    assert_eq!(a["characters"][0]["step"], json!("body"));
    let (s, _) = c
        .post(&format!("/api/assets/{model}/remove-bg"), json!({}))
        .await;
    assert_eq!(s, 400, "a model is not a picture");

    // upload from the phone: two pictures, one as a reference of G0ter
    let mut fresh = PNG.to_vec();
    fresh.push(200);
    let form = reqwest::multipart::Form::new()
        .text("character", "g0ter")
        .part(
            "file",
            reqwest::multipart::Part::bytes(fresh.clone())
                .file_name("phone.png")
                .mime_str("image/png")
                .unwrap(),
        )
        .part(
            "file",
            reqwest::multipart::Part::bytes(b"not a picture".to_vec())
                .file_name("note.txt")
                .mime_str("text/plain")
                .unwrap(),
        );
    let r = c
        .req(reqwest::Method::POST, "/api/upload")
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 400, "a text file is refused");
    let form = reqwest::multipart::Form::new()
        .text("character", "g0ter")
        .part(
            "file",
            reqwest::multipart::Part::bytes(fresh)
                .file_name("phone.png")
                .mime_str("image/png")
                .unwrap(),
        );
    let r = c
        .req(reqwest::Method::POST, "/api/upload")
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let v: Value = r.json().await.unwrap();
    let up = v["added"][0]["id"].as_str().unwrap().to_string();
    let (_, a) = c.get(&format!("/api/assets/{up}")).await;
    assert_eq!(a["characters"][0]["role"], json!("reference"));
    assert_eq!(a["provenance"]["source_kind"], json!("uploaded"));

    // archive: hidden from lists, still a file, restorable
    let (s, _) = c
        .post(&format!("/api/assets/{up}/archive"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (_, list) = c.get("/api/assets?limit=100").await;
    assert!(!list.as_array().unwrap().iter().any(|a| a["id"] == up));
    let (_, list) = c.get("/api/assets?limit=100&archived=1").await;
    assert!(list.as_array().unwrap().iter().any(|a| a["id"] == up));
    let (_, ch) = c.get("/api/characters/g0ter").await;
    assert!(!ch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == up));
    let f = c
        .req(reqwest::Method::GET, &format!("/files/{up}"))
        .send()
        .await
        .unwrap();
    assert_eq!(f.status(), 200, "the file is still there");
    let (s, _) = c
        .post(&format!("/api/assets/{up}/restore"), json!({}))
        .await;
    assert_eq!(s, 200);
    let (_, ch) = c.get("/api/characters/g0ter").await;
    assert!(ch["assets"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == up));
    let (s, _) = c.post("/api/assets/nope/archive", json!({})).await;
    assert_eq!(s, 404);
}

#[tokio::test]
async fn no_password_means_open() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        data_dir: dir.path().join("data"),
        engine_helper: "none".into(),
        ..Config::default()
    };
    let chat = Arc::new(FakeChat {
        up: AtomicBool::new(false),
        stops: AtomicUsize::new(0),
        starts: AtomicUsize::new(0),
    });
    let image = Arc::new(FakeImage {
        up: AtomicBool::new(false),
        uploads: Mutex::new(vec![]),
        graphs: Mutex::new(vec![]),
        counter: AtomicUsize::new(0),
    });
    let state = artlab_server::build_state(cfg, chat, image).await.unwrap();
    let app = artlab_server::app(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = Client {
        http: reqwest::Client::new(),
        base: format!("http://{addr}"),
        cookie: Mutex::new(None),
    };
    let me = c.get("/api/me").await.1;
    assert_eq!(me["logged_in"], json!(true));
    assert_eq!(me["open"], json!(true));
    assert_eq!(c.get("/api/characters").await.0, 200);
}

#[tokio::test]
async fn reels_songs_and_the_image_editor_serve_only_their_own_files() {
    let dir = tempfile::tempdir().unwrap();
    let reels = dir.path().join("reels");
    std::fs::create_dir_all(reels.join("old")).unwrap();
    std::fs::write(reels.join("Reel_01_EN.mp4"), b"mp4").unwrap();
    std::fs::write(reels.join("old/Reel_00.mp4"), b"old").unwrap();
    std::fs::write(reels.join("notes.txt"), b"no").unwrap();
    let paint = dir.path().join("paint");
    std::fs::create_dir_all(paint.join("dist")).unwrap();
    std::fs::create_dir_all(paint.join("src")).unwrap();
    std::fs::write(paint.join("index.html"), b"<p>paint</p>").unwrap();
    std::fs::write(paint.join("dist/bundle.js"), b"1").unwrap();
    std::fs::write(paint.join("src/main.js"), b"2").unwrap();
    let mut cfg = Config {
        listen: "127.0.0.1:0".into(),
        data_dir: dir.path().join("data"),
        engine_helper: "none".into(),
        ..Config::default()
    };
    cfg.live.reels_dir = reels.to_string_lossy().into_owned();
    cfg.paint_dir = paint.to_string_lossy().into_owned();
    let music = dir.path().join("Music");
    for song in ["Break music/a.mp3", "Favorites/b.mp3", "Private/c.mp3"] {
        std::fs::create_dir_all(music.join(song).parent().unwrap()).unwrap();
        std::fs::write(music.join(song), b"mp3").unwrap();
    }
    cfg.live.music_dir = music.join("Break music").to_string_lossy().into_owned();
    cfg.live.song_dirs = vec!["Favorites".into()];
    let chat = Arc::new(FakeChat {
        up: AtomicBool::new(false),
        stops: AtomicUsize::new(0),
        starts: AtomicUsize::new(0),
    });
    let image = Arc::new(FakeImage {
        up: AtomicBool::new(false),
        uploads: Mutex::new(vec![]),
        graphs: Mutex::new(vec![]),
        counter: AtomicUsize::new(0),
    });
    let state = artlab_server::build_state(cfg, chat, image).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        axum::serve(listener, artlab_server::app(state))
            .await
            .unwrap()
    });
    let http = reqwest::Client::new();
    let list: Value = http
        .get(format!("{base}/api/shelf/reels"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let files = list["files"].as_array().unwrap();
    assert_eq!(files.len(), 1, "{list}");
    assert_eq!(files[0]["path"], "Reel_01_EN.mp4");
    assert!(files[0]["mtime"].as_u64().unwrap() > 0);
    let songs: Value = http
        .get(format!("{base}/api/shelf/music"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let mut paths: Vec<&str> = songs["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    paths.sort();
    assert_eq!(paths, ["Break music/a.mp3", "Favorites/b.mp3"], "{songs}");
    let r = http
        .get(format!("{base}/api/shelf/reels/file?path=Reel_01_EN.mp4"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(r.headers()["content-type"], "video/mp4");
    for bad in ["old/Reel_00.mp4", "notes.txt", "../reels/Reel_01_EN.mp4"] {
        let r = http
            .get(format!("{base}/api/shelf/reels/file?path={bad}"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 400, "{bad}");
    }
    for (path, code, mime) in [
        ("/paint/", 200, "text/html"),
        ("/paint/dist/bundle.js", 200, "text/javascript"),
        ("/paint/src/main.js", 400, ""),
        ("/paint/dist/../src/main.js", 400, ""),
    ] {
        let r = http.get(format!("{base}{path}")).send().await.unwrap();
        assert_eq!(r.status().as_u16(), code, "{path}");
        if code == 200 {
            assert!(
                r.headers()["content-type"]
                    .to_str()
                    .unwrap()
                    .starts_with(mime),
                "{path}"
            );
        }
    }
}

#[tokio::test]
async fn health_security_headers_csrf_guard_and_safe_asset_serving() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        listen: "127.0.0.1:0".into(),
        data_dir: dir.path().join("data"),
        engine_helper: "none".into(),
        ..Config::default()
    };
    let chat = Arc::new(FakeChat {
        up: AtomicBool::new(false),
        stops: AtomicUsize::new(0),
        starts: AtomicUsize::new(0),
    });
    let image = Arc::new(FakeImage {
        up: AtomicBool::new(false),
        uploads: Mutex::new(vec![]),
        graphs: Mutex::new(vec![]),
        counter: AtomicUsize::new(0),
    });
    let state = artlab_server::build_state(cfg, chat, image).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");
    tokio::spawn(async move {
        axum::serve(listener, artlab_server::app(state))
            .await
            .unwrap()
    });
    let http = reqwest::Client::new();

    // /api/health and security headers
    let h = http.get(format!("{base}/api/health")).send().await.unwrap();
    assert_eq!(h.status().as_u16(), 200);
    assert_eq!(h.headers()["x-content-type-options"], "nosniff");
    assert_eq!(h.headers()["x-frame-options"], "SAMEORIGIN");
    assert_eq!(h.headers()["referrer-policy"], "same-origin");
    let body: Value = h.json().await.unwrap();
    assert_eq!(body["ok"], json!(true));

    let root = http.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(root.status().as_u16(), 200);
    assert_eq!(root.headers()["x-content-type-options"], "nosniff");
    assert_eq!(root.headers()["x-frame-options"], "SAMEORIGIN");
    assert_eq!(root.headers()["referrer-policy"], "same-origin");

    // Cross-origin mutation guard
    let evil = http
        .post(format!("{base}/api/logout"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil.status().as_u16(), 403);

    let cross = http
        .post(format!("{base}/api/logout"))
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .unwrap();
    assert_eq!(cross.status().as_u16(), 403);

    let loopback_origin = http
        .post(format!("{base}/api/logout"))
        .header("Origin", format!("http://localhost:{}", addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(loopback_origin.status().as_u16(), 200);

    let no_origin = http
        .post(format!("{base}/api/logout"))
        .send()
        .await
        .unwrap();
    assert_eq!(no_origin.status().as_u16(), 200);

    // Safe uploaded file serving (SVG / HTML forced to attachment + sandbox CSP)
    let form = reqwest::multipart::Form::new().part(
        "file",
        reqwest::multipart::Part::bytes(
            b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>".to_vec(),
        )
        .file_name("evil.svg")
        .mime_str("image/svg+xml")
        .unwrap(),
    );
    let up = http
        .post(format!("{base}/api/upload"))
        .multipart(form)
        .send()
        .await
        .unwrap();
    assert_eq!(up.status().as_u16(), 200);
    let up_json: Value = up.json().await.unwrap();
    let id = up_json["added"][0]["id"].as_str().unwrap().to_string();

    let served = http.get(format!("{base}/files/{id}")).send().await.unwrap();
    assert_eq!(served.status().as_u16(), 200);
    assert_eq!(served.headers()["content-type"], "application/octet-stream");
    assert_eq!(served.headers()["content-disposition"], "attachment");
    assert!(served.headers()["content-security-policy"]
        .to_str()
        .unwrap()
        .contains("sandbox"));
}
