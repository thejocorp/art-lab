//! Read-only shelves for the studios that have no store of their own yet ("get going with the other to
//! dos to have all the areas working and the base there of them"). Music lists and plays the songs folder; 3D
//! lists and shows the parts under `cad_dir`; Reels lists and plays the finished reels in `live.reels_dir` (only that
//! folder itself, never below it); Recordings lists and plays the OBS and Twitch recordings for the Reel Builder.
//! Only files with the studio's own extensions, never outside its folder.
//! Music reads only the song folders: ~/Music may also hold voice recordings, which never leave the PC.

use crate::api::ApiError;
use crate::state::Shared;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::SeekFrom;
use std::path::{Component, PathBuf};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

const MUSIC: &[&str] = &["mp3", "ogg", "opus", "wav", "flac", "m4a", "webm"];
const PART: u64 = 4 << 20; // one answer to a Range ask; the player asks for the next part itself
const CAD: &[&str] = &["stl", "glb", "step", "stp", "3mf"];
const REELS: &[&str] = &["mp4"];
const VIDEO: &[&str] = &["mp4", "mkv", "mov"];
const WEB: &[&str] = &[
    "html", "js", "css", "png", "jpg", "gif", "svg", "json", "ico", "webp", "woff", "woff2",
];
const SKIP: &[&str] = &["venv", "node_modules", "__pycache__", "target"];

struct Shelf {
    root: PathBuf,
    exts: &'static [&'static str],
    /// Only these first folders under the root (None: all of it).
    tops: Option<Vec<String>>,
    /// Only the files right in the root: a plain file name, no folders.
    flat: bool,
}

fn recordings(root: PathBuf) -> Shelf {
    Shelf {
        root,
        exts: VIDEO,
        tops: None,
        flat: false,
    }
}

fn shelf(state: &Shared, studio: &str) -> Result<Shelf, ApiError> {
    match studio {
        "music" => {
            let stream = crate::config::expand_home(&state.cfg.live.music_dir);
            // Only the named folders, so a music_dir right under home does not list the whole home folder.
            let mut tops = state.cfg.live.song_dirs.clone();
            tops.extend(stream.file_name().map(|n| n.to_string_lossy().to_string()));
            Ok(Shelf {
                root: stream.parent().map(|p| p.to_path_buf()).unwrap_or(stream),
                exts: MUSIC,
                tops: Some(tops),
                flat: false,
            })
        }
        "cad" => Ok(Shelf {
            root: crate::config::expand_home(&state.cfg.cad_dir),
            exts: CAD,
            tops: None,
            flat: false,
        }),
        "recordings" => Ok(recordings(crate::config::expand_home(
            &state.cfg.live.recordings_dir,
        ))),
        "reels" => Ok(Shelf {
            root: crate::config::expand_home(&state.cfg.live.reels_dir),
            exts: REELS,
            tops: None,
            flat: true,
        }),
        _ => Err(ApiError::bad("No such shelf.")),
    }
}

/// `Range: bytes=a-` or `bytes=a-b`, inside the file.
fn range(h: &HeaderMap, len: u64) -> Option<(u64, u64)> {
    let v = h
        .get(header::RANGE)?
        .to_str()
        .ok()?
        .strip_prefix("bytes=")?;
    let (a, b) = v.split_once('-')?;
    let start: u64 = a.trim().parse().ok()?;
    if start >= len {
        return None;
    }
    let end = b.trim().parse::<u64>().unwrap_or(len - 1).min(len - 1);
    (end >= start).then_some((start, end))
}

fn ext_of(p: &std::path::Path) -> String {
    p.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// A relative path made only of plain names: no root, no `..`, nothing empty.
fn safe_rel(p: &str) -> Option<PathBuf> {
    let rel = PathBuf::from(p);
    let plain = !p.is_empty() && rel.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then_some(rel)
}

/// A download still in progress (yt-dlp writes `name.temp.mp4` and `name.mp4.part`): not a recording yet.
fn unfinished(p: &std::path::Path) -> bool {
    let n = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    n.contains(".temp.") || n.contains(".part")
}

fn walk(
    dir: &std::path::Path,
    root: &std::path::Path,
    exts: &[&str],
    depth: u8,
    out: &mut Vec<Value>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        if out.len() >= 500 {
            return;
        }
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || SKIP.contains(&name.as_str()) {
            continue;
        }
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && depth < 4 {
            walk(&p, root, exts, depth + 1, out);
        } else if ft.is_file() && exts.contains(&ext_of(&p).as_str()) && !unfinished(&p) {
            let rel = p
                .strip_prefix(root)
                .unwrap_or(&p)
                .to_string_lossy()
                .to_string();
            let meta = e.metadata().ok();
            let size = meta.as_ref().map_or(0, |m| m.len());
            let mtime = meta
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());
            out.push(json!({"path": rel, "size": size, "ext": ext_of(&p), "mtime": mtime}));
        }
    }
}

/// GET /api/shelf/{studio}: the files, sorted by path (at most 500).
pub async fn list(
    State(state): State<Shared>,
    Path(studio): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let sh = shelf(&state, &studio)?;
    let mut out = Vec::new();
    match &sh.tops {
        Some(tops) => tops
            .iter()
            .for_each(|t| walk(&sh.root.join(t), &sh.root, sh.exts, 1, &mut out)),
        None => walk(
            &sh.root,
            &sh.root,
            sh.exts,
            if sh.flat { 4 } else { 0 },
            &mut out,
        ), // 4: walk goes no deeper
    }
    out.sort_by(|a, b| a["path"].as_str().cmp(&b["path"].as_str()));
    Ok(Json(
        json!({"folder": sh.root.to_string_lossy(), "files": out}),
    ))
}

#[derive(Deserialize)]
pub struct FileQuery {
    path: String,
}

/// A file of the shelf by its path under the root: plain names, the shelf's own extensions and folders, no link out.
fn resolve(sh: &Shelf, path: &str) -> Result<PathBuf, ApiError> {
    let rel = safe_rel(path).ok_or_else(|| ApiError::bad("Not a file of this shelf."))?;
    let top = rel
        .components()
        .next()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .unwrap_or_default();
    if !sh.exts.contains(&ext_of(&rel).as_str())
        || sh.tops.as_ref().is_some_and(|t| !t.contains(&top))
        || (sh.flat && rel.components().count() != 1)
    {
        return Err(ApiError::bad("Not a file of this shelf."));
    }
    let (Ok(base), Ok(full)) = (sh.root.canonicalize(), sh.root.join(&rel).canonicalize()) else {
        return Err(ApiError::bad("That file is gone."));
    };
    if !full.starts_with(&base) {
        return Err(ApiError::bad("Not a file of this shelf.")); // a link pointing out of the folder
    }
    Ok(full)
}

/// A recording for the Reel Builder by its path under `root`, for example "OBS/2026-11-08 17-33-37.mkv".
pub fn recording(root: PathBuf, path: &str) -> Result<PathBuf, ApiError> {
    resolve(&recordings(root), path)
}

/// GET /paint/{*path}: the Image Editor (miniPaint), its files as they are; only its page, bundle and pictures.
pub async fn paint(
    State(state): State<Shared>,
    Path(path): Path<String>,
) -> Result<Response, ApiError> {
    let tops = ["index.html", "dist", "images"].map(String::from).to_vec();
    let sh = Shelf {
        root: crate::config::expand_home(&state.cfg.paint_dir),
        exts: WEB,
        tops: Some(tops),
        flat: false,
    };
    let full = resolve(&sh, &path)?;
    let bytes = tokio::fs::read(&full)
        .await
        .map_err(|_| ApiError::bad("That file is gone."))?;
    let mime = mime_guess::from_path(&path).first_or_octet_stream();
    let mime = HeaderValue::from_str(mime.as_ref())
        .unwrap_or(HeaderValue::from_static("application/octet-stream"));
    Ok((
        [
            (header::CONTENT_TYPE, mime),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        bytes,
    )
        .into_response())
}

/// GET /paint/: the editor's page.
pub async fn paint_page(state: State<Shared>) -> Result<Response, ApiError> {
    paint(state, Path("index.html".into())).await
}

/// GET /api/shelf/{studio}/file?path=…: one file of that shelf.
/// A song plays in parts (Range, 4 MB at most per answer); a file without a Range ask comes whole up to 64 MB.
pub async fn file(
    State(state): State<Shared>,
    Path(studio): Path<String>,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let sh = shelf(&state, &studio)?;
    let full = resolve(&sh, &q.path)?;
    let ext = ext_of(std::path::Path::new(&q.path));
    let gone = |_| ApiError::bad("That file is gone.");
    let mut f = tokio::fs::File::open(&full).await.map_err(gone)?;
    let len = f.metadata().await.map_err(gone)?.len();
    let (status, start, end) = match range(&headers, len) {
        Some((a, b)) => (StatusCode::PARTIAL_CONTENT, a, b.min(a + PART - 1)),
        None if len <= 64 << 20 => (StatusCode::OK, 0, len.saturating_sub(1)),
        None => return Err(ApiError::bad("Too big to send in one go.")),
    };
    let mut bytes = vec![
        0u8;
        if len == 0 {
            0
        } else {
            (end - start + 1) as usize
        }
    ];
    f.seek(SeekFrom::Start(start)).await.map_err(gone)?;
    f.read_exact(&mut bytes).await.map_err(gone)?;
    let mime = match ext.as_str() {
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "webm" => "audio/webm",
        "stl" => "model/stl",
        "glb" => "model/gltf-binary",
        "3mf" => "model/3mf",
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "mov" => "video/quicktime",
        _ => "application/step",
    };
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if status == StatusCode::PARTIAL_CONTENT {
        h.insert(
            header::CONTENT_RANGE,
            HeaderValue::from_str(&format!("bytes {start}-{end}/{len}")).expect("ascii"),
        );
    }
    Ok((status, h, bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::{range, safe_rel};
    use axum::http::{header, HeaderMap, HeaderValue};

    #[test]
    fn ranges_stay_inside_the_file() {
        let h = |v: &'static str| {
            let mut m = HeaderMap::new();
            m.insert(header::RANGE, HeaderValue::from_static(v));
            m
        };
        assert_eq!(range(&h("bytes=0-"), 100), Some((0, 99)));
        assert_eq!(range(&h("bytes=10-19"), 100), Some((10, 19)));
        assert_eq!(range(&h("bytes=90-500"), 100), Some((90, 99)));
        assert_eq!(range(&h("bytes=100-"), 100), None);
        assert_eq!(range(&h("bytes=-5"), 100), None);
        assert_eq!(range(&HeaderMap::new(), 100), None);
    }

    #[test]
    fn only_plain_relative_paths() {
        assert!(safe_rel("bakeoff/a/part_cup.stl").is_some());
        assert!(safe_rel("song.mp3").is_some());
        assert!(safe_rel("").is_none());
        assert!(safe_rel("../secret.stl").is_none());
        assert!(safe_rel("a/../../b.stl").is_none());
        assert!(safe_rel("/etc/passwd").is_none());
        assert!(safe_rel("./a.stl").is_none());
    }
}
