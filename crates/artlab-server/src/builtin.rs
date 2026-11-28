//! The built-in worker: ComfyUI through the adapter and rembg through the
//! helper, inside the server. It takes jobs through the same claim, progress,
//! finish and fail functions the HTTP workers use (`jobs.rs`), without HTTP.

use crate::jobs::{self, JobError, JobParams, ResultFile, ResultMeta, BUILTIN_WORKER};
use crate::state::Shared;
use anyhow::{anyhow, Result};
use artlab_core::kinds::{CLASS_COMFYUI, CLASS_TOOLS, REMOVE_BG, UPSCALE};
use artlab_core::{workflow, Job, Progress};
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The worker classes the server serves itself.
pub const CLASSES: [&str; 2] = [CLASS_COMFYUI, CLASS_TOOLS];

/// Runs forever: claim, run, report.
pub async fn run(state: Shared) {
    let classes: Vec<String> = CLASSES.iter().map(|c| c.to_string()).collect();
    loop {
        let notified = state.claim_wake.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        match jobs::claim(&state, BUILTIN_WORKER, &classes, 1, "Starting").await {
            Ok(Some(job)) => run_one(&state, job).await,
            Ok(None) => {
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
            Err(e) => {
                tracing::error!("built-in worker: {e}");
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        }
    }
}

async fn run_one(state: &Shared, job: Job) {
    let outcome = if job.kind == REMOVE_BG {
        run_rembg(state, &job).await
    } else if state
        .kinds
        .get(job.kind.as_str())
        .is_some_and(|d| d.worker_class == CLASS_COMFYUI)
    {
        run_comfy(state, &job).await
    } else {
        Err(anyhow!("the built-in worker cannot do {} jobs", job.kind))
    };
    let report = match outcome {
        Ok((files, meta)) => jobs::finish(state, BUILTIN_WORKER, &job.id, files, meta)
            .await
            .map(|_| ()),
        Err(e) => {
            // A card job whose engine went away under it (a game took the card,
            // ComfyUI died) did nothing wrong: back in line, up to
            // worker_max_attempts; the scheduler sorts out the card.
            let needs_card = state
                .kinds
                .get(job.kind.as_str())
                .is_some_and(|d| d.needs_card);
            let lost_engine = needs_card && !state.image.is_up().await;
            jobs::fail(state, BUILTIN_WORKER, &job.id, &e.to_string(), lost_engine)
                .await
                .map(|_| ())
        }
    };
    match report {
        Ok(()) | Err(JobError::NotHeld(_)) => {} // not held: cancelled meanwhile
        Err(e) => tracing::error!("built-in worker, job {}: {e}", job.id),
    }
}

/// A status line (and percent) for the page.
async fn say(state: &Shared, job_id: &str, percent: Option<i64>, line: &str) {
    if let Err(e) = jobs::progress(state, BUILTIN_WORKER, job_id, percent, Some(line)).await {
        tracing::debug!("progress of {job_id} not saved: {e}");
    }
}

/// Fill the template, run it in ComfyUI, hand the pictures back.
async fn run_comfy(state: &Shared, job: &Job) -> Result<(Vec<ResultFile>, ResultMeta)> {
    let p: JobParams = serde_json::from_str(&job.params_json)?;
    let first_line = if job.kind == UPSCALE {
        "Getting the picture ready"
    } else {
        "Getting the pictures ready"
    };
    say(state, &job.id, None, first_line).await;
    let template = state
        .templates
        .get(&p.template)
        .ok_or_else(|| anyhow!("unknown template {}", p.template))?;
    let info = workflow::info(template)?;

    let mut params = Map::new();
    params.insert("prompt".into(), Value::String(p.prompt.clone()));
    if let Some(n) = &p.negative {
        params.insert("negative".into(), Value::String(n.clone()));
    }
    params.insert("seed".into(), json!(p.seed.unwrap_or(0)));
    if let Some(v) = p.steps {
        params.insert("steps".into(), json!(v));
    }
    if let Some(v) = p.cfg {
        params.insert("cfg".into(), json!(v));
    }
    if let Some(v) = p.width {
        params.insert("width".into(), json!(v));
    }
    if let Some(v) = p.height {
        params.insert("height".into(), json!(v));
    }
    for (k, v) in &p.extra {
        params.insert(k.clone(), v.clone());
    }
    let short_id: String = job.id.chars().take(8).collect();
    params.insert(
        "filename_prefix".into(),
        Value::String(format!("artlab-{short_id}")),
    );

    // reference pictures
    if info.max_refs > 0 {
        if p.refs.is_empty() || p.refs.len() > info.max_refs {
            return Err(anyhow!(
                "pick 1 to {} reference pictures (got {})",
                info.max_refs,
                p.refs.len()
            ));
        }
        let mut names = Vec::new();
        for (i, id) in p.refs.iter().enumerate() {
            let asset = state
                .db
                .asset(id)
                .await?
                .ok_or_else(|| anyhow!("reference picture {id} is gone"))?;
            say(
                state,
                &job.id,
                None,
                &format!(
                    "Sending reference {} of {} to the engine",
                    i + 1,
                    p.refs.len()
                ),
            )
            .await;
            let bytes = tokio::fs::read(state.store.full_path(&asset)).await?;
            let ext = asset.path.rsplit('.').next().unwrap_or("png");
            let name = format!("artlab-{}.{ext}", &asset.blake3[..16]);
            let stored = state.image.upload_image(&name, bytes).await?;
            names.push(Value::String(stored));
        }
        params.insert("refs".into(), Value::Array(names));
    }

    let graph = workflow::fill(template, &params)?;
    say(
        state,
        &job.id,
        None,
        "Loading the model and making the picture",
    )
    .await;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Progress>();
    let st = state.clone();
    let id = job.id.clone();
    let pump = tokio::spawn(async move {
        let mut last = String::new();
        while let Some(pr) = rx.recv().await {
            let (percent, line) = match pr {
                Progress::Step { step, total } => (
                    (total > 0).then(|| (step as i64 * 100 / total as i64).min(99)),
                    format!("Making the picture: step {step} of {total}"),
                ),
                Progress::Node(n) => (None, node_line(&n)),
            };
            if line != last {
                last = line.clone();
                say(&st, &id, percent, &line).await;
            }
        }
    });
    let outputs = state
        .image
        .run(graph, &move |p| {
            let _ = tx.send(p);
        })
        .await;
    pump.await.ok();
    let outputs = outputs?;
    if outputs.is_empty() {
        return Err(anyhow!("the engine finished but gave no picture"));
    }
    say(state, &job.id, None, "Saving the result").await;

    let model = p
        .extra
        .get("upscale_model")
        .and_then(Value::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| info.model.clone());
    let files = outputs
        .into_iter()
        .map(|o| ResultFile {
            name: o.filename,
            bytes: o.bytes,
        })
        .collect();
    Ok((
        files,
        ResultMeta {
            engine: Some("comfyui".into()),
            model: Some(model),
            note: Some(format!("template {}", p.template)),
        },
    ))
}

/// Remove the background on the CPU (rembg, through the helper).
async fn run_rembg(state: &Shared, job: &Job) -> Result<(Vec<ResultFile>, ResultMeta)> {
    let p: JobParams = serde_json::from_str(&job.params_json)?;
    say(state, &job.id, None, "Cutting out the subject").await;
    let id = p
        .refs
        .first()
        .ok_or_else(|| anyhow!("no picture to cut out"))?;
    let parent = state
        .db
        .asset(id)
        .await?
        .ok_or_else(|| anyhow!("the picture is gone"))?;
    let bytes = tokio::fs::read(state.store.full_path(&parent)).await?;
    say(
        state,
        &job.id,
        None,
        "Cutting out the subject (CPU, about a minute)",
    )
    .await;
    let out = state
        .tools
        .run_pipe(artlab_core::EngineVerb::Rembg, bytes)
        .await
        .map_err(|e| anyhow!("remove background: {e}"))?;
    if out.len() < 100 {
        return Err(anyhow!("the tool gave no picture back"));
    }
    say(state, &job.id, None, "Saving the result").await;
    Ok((
        vec![ResultFile {
            name: format!("artlab-rembg-{}.png", &parent.blake3[..12]),
            bytes: out,
        }],
        ResultMeta {
            engine: Some("rembg".into()),
            model: Some("isnet-general-use".into()),
            note: Some("rembg isnet-general-use".into()),
        },
    ))
}

fn node_line(node: &str) -> String {
    let n = node.to_ascii_lowercase();
    if n.contains("load") || n == "unet" || n == "clip" || n == "vae" || n == "ckpt" {
        "Loading the model".into()
    } else if n.contains("encode") || n == "text" || n == "zero" {
        "Reading the prompt and the references".into()
    } else if n.contains("decode") {
        "Turning the result into a picture".into()
    } else if n.contains("save") {
        "Saving the picture".into()
    } else {
        "Making the picture".into()
    }
}
