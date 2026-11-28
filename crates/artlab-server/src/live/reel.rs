//! The Reel Builder: one reel from a part of a recording (Geist captions on dark glass, the title on top), made by
//! `reel_quick.py` with the Python in `reel_python`. One build at a time (one fixed unit name), never while OBS streams or records (sized
//! for a 16 GB PC), 20 minutes and 4 GB at most.

use super::{status, LiveState};
use crate::api::ApiError;
use serde::Deserialize;
use serde_json::{json, Value};

const MAKER: &str = include_str!("reel_quick.py");
const UNIT: &str = "artlab-reel";

#[derive(Deserialize)]
pub struct Build {
    /// Under the recordings folder, for example "OBS/x.mp4".
    path: String,
    /// Seconds into the recording.
    start: f64,
    end: f64,
    title: String,
    /// Which part of the stream picture fills the reel (`PICTURES`); the whole picture when left out.
    #[serde(default)]
    picture: Option<String>,
}

const PICTURES: [&str; 4] = ["whole", "left", "right", "middle"];

fn progress(live: &LiveState) -> std::path::PathBuf {
    live.state_dir.join("reel.json")
}

async fn running(live: &LiveState) -> bool {
    live.runner
        .run(&["systemctl", "--user", "is-active", "--quiet", UNIT])
        .await
        .ok
}

/// GET /api/live/reel: whether a build runs, and the last build's steps (`reel_quick.py` writes them).
pub async fn view(live: &LiveState) -> Value {
    let build: Value = std::fs::read_to_string(progress(live))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(Value::Null);
    json!({"running": running(live).await, "build": build})
}

/// POST /api/live/reel: starts one build in the background.
pub async fn build(live: &LiveState, b: Build) -> Result<Value, ApiError> {
    let src = crate::shelf::recording(live.recordings_dir.clone(), &b.path)
        .map_err(|_| ApiError::bad("Pick one of your recordings."))?;
    let title = b.title.trim();
    if title.is_empty() || title.chars().count() > 80 {
        return Err(ApiError::bad(
            "Give the reel a title of up to 80 characters.",
        ));
    }
    if !(b.start >= 0.0 && (3.0..=180.0).contains(&(b.end - b.start))) {
        return Err(ApiError::bad(
            "A reel runs from 3 seconds to 3 minutes. Check the start and the end.",
        ));
    }
    let picture = b.picture.as_deref().unwrap_or("whole");
    if !PICTURES.contains(&picture) {
        return Err(ApiError::bad(
            "Pick the whole picture, the left half, the right half or the middle.",
        ));
    }
    if status::collect(live)
        .await
        .stream
        .is_some_and(|s| s.live || s.rec)
    {
        return Err(ApiError::bad(
            "OBS is streaming or recording. Build the reel after that.",
        ));
    }
    if running(live).await {
        return Err(ApiError::bad(
            "A reel is being built. Wait until it is done.",
        ));
    }
    let maker = live.state_dir.join("reel_quick.py");
    if std::fs::read_to_string(&maker).ok().as_deref() != Some(MAKER) {
        std::fs::write(&maker, MAKER)
            .map_err(|e| ApiError::bad(format!("Cannot keep the reel maker: {e}")))?;
    }
    let prog = progress(live);
    let started = json!({"step": "Starting", "title": title, "done": false});
    std::fs::write(&prog, started.to_string())
        .map_err(|e| ApiError::bad(format!("Cannot write the progress: {e}")))?;
    let (python, start, end) = (
        &live.reel_python,
        format!("{:.2}", b.start),
        format!("{:.2}", b.end),
    );
    let out = live
        .runner
        .run(&[
            "systemd-run",
            "--user",
            "--unit",
            UNIT,
            "--collect",
            "--quiet",
            "-p",
            "MemoryMax=4G",
            "-p",
            "MemorySwapMax=0",
            "-p",
            "RuntimeMaxSec=1200",
            "-p",
            "Nice=10",
            "-p",
            "CPUWeight=20",
            "--",
            &python.to_string_lossy(),
            &maker.to_string_lossy(),
            &src.to_string_lossy(),
            &start,
            &end,
            title,
            &live.reels_dir.to_string_lossy(),
            &prog.to_string_lossy(),
            picture,
        ])
        .await;
    if !out.ok {
        let failed = json!({"step": "Failed", "title": title, "done": false, "error": "The build did not start."});
        let _ = std::fs::write(&prog, failed.to_string());
        return Err(ApiError::bad("The build did not start."));
    }
    Ok(json!({"started": true}))
}
