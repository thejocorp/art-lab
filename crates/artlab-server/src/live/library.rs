//! The Live library: a folder you fill by hand (a song dragged into Music, a sound into
//! SFX) and the Live room fills with the lines it makes, one Voice folder per stream setup. A new file shows on
//! the page at its next look (every few seconds), so nothing has to be imported.

use super::LiveState;
use crate::api::ApiError;
use axum::http::StatusCode;
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

pub const KINDS: [&str; 3] = ["Voice", "Music", "SFX"];
pub const GENERAL: &str = "General";
/// "a new area called random for this to be sorted": lines wait here until the user gives them an area.
pub const RANDOM: &str = "Random";
const AUDIO: [&str; 8] = ["mp3", "wav", "ogg", "opus", "m4a", "flac", "webm", "aac"];
/// A folder's picture on its tile: cover.jpg (or .jpeg, .png, .webp) that the user can swap.
const COVERS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

/// A setup's name as a folder name, the emoji and signs gone ("🏛️ City Builder 2" -> "City Builder 2").
pub fn folder_name(setup: &str) -> String {
    let kept: String = setup
        .chars()
        .filter(|c| c.is_alphanumeric() || " -'&".contains(*c))
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A path the page sent, inside the library: plain names only, under Voice, Music or SFX. Links the user put in the folder
/// are followed on purpose (a song folder can live elsewhere).
pub fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = Path::new(rel);
    let plain = rel.components().all(|c| matches!(c, Component::Normal(_)));
    let kind = rel.components().next()?.as_os_str().to_str()?;
    (plain && KINDS.contains(&kind) && rel.components().count() >= 2).then(|| root.join(rel))
}

fn is_audio(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_lowercase().as_str()))
}

fn is_cover(p: &Path) -> bool {
    p.file_stem().is_some_and(|s| s == "cover")
        && p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| COVERS.contains(&e.to_lowercase().as_str()))
}

fn cover(root: &Path, area: &str) -> Option<String> {
    COVERS
        .iter()
        .map(|e| format!("{area}/cover.{e}"))
        .find(|r| root.join(r).is_file())
}

/// Audio files under `dir`, found through subfolders and links (3 deep, so a link loop ends).
fn walk(dir: &Path, rel: &str, depth: u8, out: &mut Vec<(i64, Value)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let (path, rel) = (e.path(), format!("{rel}/{name}"));
        if path.is_dir() {
            if depth < 3 {
                walk(&path, &rel, depth + 1, out);
            }
        } else if is_audio(&path) {
            let time = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let group = rel
                .split('/')
                .nth(1)
                .filter(|_| rel.split('/').count() > 2)
                .unwrap_or("");
            let title = Path::new(&name)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned());
            let words = std::fs::read_to_string(path.with_extension("txt")).ok();
            out.push((
                time,
                json!({"path": rel, "name": title, "group": group, "text": words}),
            ));
        }
    }
}

/// Voice/General, Voice/Random, Music, SFX and a Voice folder for each setup folder name, made when missing.
fn ensure(root: &Path, setups: &[String]) {
    let voice = root.join("Voice");
    let folders = KINDS.iter().map(|k| root.join(k)).chain(
        [GENERAL.to_string(), RANDOM.to_string()]
            .into_iter()
            .chain(setups.iter().cloned())
            .filter(|f| !f.is_empty())
            .map(|f| voice.join(f)),
    );
    for f in folders {
        if let Err(e) = std::fs::create_dir_all(&f) {
            tracing::warn!("live: library folder {}: {e}", f.display());
        }
    }
}

/// Everything in the library (music newest first, so a new song is on top; voice and sounds by name), and the Voice folders a new line can go to.
pub fn list(live: &LiveState) -> Value {
    let root = &live.library_dir;
    let drafts = live.twitch.drafts();
    let setups: Vec<(&String, String)> = drafts
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, d)| d["name"].as_str().map(|n| (key, folder_name(n))))
        .collect();
    ensure(
        root,
        &setups.iter().map(|(_, f)| f.clone()).collect::<Vec<_>>(),
    );
    let mut folders: Vec<String> = std::fs::read_dir(root.join("Voice"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && n != GENERAL && n != RANDOM)
        .collect();
    folders.sort();
    folders.splice(0..0, [GENERAL.to_string(), RANDOM.to_string()]);
    // the page picks the Voice folder of the chosen setup with this, so the folder naming lives here only
    let by_setup: serde_json::Map<String, Value> = setups
        .into_iter()
        .map(|(k, f)| (k.clone(), json!(f)))
        .collect();
    let covers: serde_json::Map<String, Value> = ["Music".to_string(), "SFX".to_string()]
        .into_iter()
        .chain(folders.iter().map(|f| format!("Voice/{f}")))
        .filter_map(|area| Some((area.clone(), json!(cover(root, &area)?))))
        .collect();
    let mut out = json!({"dir": root.display().to_string(), "folders": folders, "setups": by_setup, "covers": covers});
    for kind in KINDS {
        let mut found = Vec::new();
        walk(&root.join(kind), kind, 0, &mut found);
        if kind == "Music" {
            found.sort_by_key(|f| std::cmp::Reverse(f.0));
        } else {
            found.sort_by(|a, b| a.1["path"].as_str().cmp(&b.1["path"].as_str()));
        }
        out[kind.to_lowercase()] = found.into_iter().map(|f| f.1).collect();
    }
    out
}

/// Where a new line goes: Voice/<folder>/<its first words> (<voice>).<ext>, never over another file.
pub fn new_line(
    root: &Path,
    folder: &str,
    text: &str,
    voice: &str,
    ext: &str,
) -> Result<PathBuf, ApiError> {
    let folder = Some(folder_name(folder))
        .filter(|f| !f.is_empty())
        .unwrap_or(GENERAL.into());
    let dir = root.join("Voice").join(folder);
    std::fs::create_dir_all(&dir)
        .map_err(|e| ApiError::bad(format!("Cannot keep the line: {e}")))?;
    let words: String = text
        .split_whitespace()
        .take(8)
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|c| c.is_alphanumeric() || " -',".contains(*c))
        .take(60)
        .collect();
    let words = Some(words.trim())
        .filter(|w| !w.is_empty())
        .unwrap_or("Line");
    free_name(&dir, &format!("{words} ({voice})"), ext)
        .ok_or_else(|| ApiError::bad("Too many lines with these words."))
}

/// The first "<stem>.<ext>", "<stem> 2.<ext>" and so on in dir where neither the sound nor its words are yet.
fn free_name(dir: &Path, stem: &str, ext: &str) -> Option<PathBuf> {
    (1..1000)
        .map(|n| match n {
            1 => dir.join(format!("{stem}.{ext}")),
            n => dir.join(format!("{stem} {n}.{ext}")),
        })
        .find(|p| !p.exists() && !p.with_extension("txt").exists())
}

/// A voice line moved into another Voice area (made when new), its words beside it; never over another file.
pub fn move_line(root: &Path, rel_path: &str, folder: &str) -> Result<String, ApiError> {
    let source = voice_line(root, rel_path)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "No such line in the library."))?;
    let folder = folder_name(folder);
    if folder.is_empty() {
        return Err(ApiError::bad("Give the area a name."));
    }
    let dir = root.join("Voice").join(&folder);
    if source.parent() == Some(dir.as_path()) {
        return Ok(rel(root, &source));
    }
    std::fs::create_dir_all(&dir)
        .map_err(|e| ApiError::bad(format!("Cannot make the area: {e}")))?;
    let stem = source.file_stem().unwrap_or_default().to_string_lossy();
    let ext = source.extension().unwrap_or_default().to_string_lossy();
    let dest = free_name(&dir, &stem, &ext)
        .ok_or_else(|| ApiError::bad("Too many lines with this name in that area."))?;
    std::fs::rename(&source, &dest)
        .map_err(|e| ApiError::bad(format!("Cannot move the line: {e}")))?;
    move_words(&source, &dest);
    Ok(rel(root, &dest))
}

/// A sound file under Voice that is there.
fn voice_line(root: &Path, rel_path: &str) -> Option<PathBuf> {
    inside(root, rel_path).filter(|p| rel_path.starts_with("Voice/") && is_audio(p) && p.is_file())
}

/// The words follow their line; when that fails the line is still moved, so only a warning.
fn move_words(source: &Path, dest: &Path) {
    let words = source.with_extension("txt");
    if !words.is_file() {
        return;
    }
    if let Err(e) = std::fs::rename(&words, dest.with_extension("txt")) {
        tracing::warn!(
            "live: the words of {} stay in the old area: {e}",
            dest.display()
        );
    }
}

/// The page's path for a library file.
pub fn rel(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .to_string_lossy()
        .into_owned()
}

/// A library file for the page's player, or a folder's cover.
pub fn file(live: &LiveState, rel: &str) -> Result<(String, Vec<u8>), ApiError> {
    let missing = || ApiError::new(StatusCode::NOT_FOUND, "No such file in the library.");
    let path = inside(&live.library_dir, rel)
        .filter(|p| is_audio(p) || is_cover(p))
        .ok_or_else(missing)?;
    let data = std::fs::read(&path).map_err(|_| missing())?;
    Ok((
        mime_guess::from_path(&path)
            .first_or_octet_stream()
            .to_string(),
        data,
    ))
}

/// A song of the library's Music, checked, for the stream music.
pub fn song(live: &LiveState, rel: &str) -> Result<PathBuf, ApiError> {
    inside(&live.library_dir, rel)
        .filter(|p| rel.starts_with("Music/") && is_audio(p) && p.is_file())
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "No such song in the library."))
}

/// A line made with the user's local voice (a speech job's sound) copied into the library.
pub async fn keep(
    live: &LiveState,
    asset: &str,
    folder: &str,
    text: &str,
) -> Result<Value, ApiError> {
    let db = live
        .db
        .as_ref()
        .ok_or_else(|| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "No database."))?;
    let a = db
        .asset(asset)
        .await?
        .filter(|a| a.mime.starts_with("audio/"))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "No such line."))?;
    let source = live.data_dir.join(&a.path);
    let ext = source.extension().and_then(|e| e.to_str()).unwrap_or("wav");
    let dest = new_line(&live.library_dir, folder, text, "my voice", ext)?;
    tokio::fs::copy(&source, &dest)
        .await
        .map_err(|e| ApiError::bad(format!("Cannot keep the line: {e}")))?;
    Ok(json!({"path": rel(&live.library_dir, &dest)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_under_the_three_kinds() {
        let root = Path::new("/lib");
        assert_eq!(
            inside(root, "Music/Songs/a.mp3"),
            Some(PathBuf::from("/lib/Music/Songs/a.mp3"))
        );
        for bad in [
            "../x.mp3",
            "Music/../../etc/passwd",
            "/etc/passwd",
            "Other/a.mp3",
            "Music",
            "./Music/a.mp3",
            "",
        ] {
            assert_eq!(inside(root, bad), None, "{bad}");
        }
    }

    #[test]
    fn setups_become_folders_and_lines_never_overwrite() {
        assert_eq!(folder_name("🏛️ City Builder 2"), "City Builder 2");
        assert_eq!(folder_name("👁️ Philosophy"), "Philosophy");
        assert_eq!(folder_name("../../x"), "x");
        let dir = tempfile::tempdir().unwrap();
        let first = new_line(
            dir.path(),
            "🐉 Space Game",
            "  Hello chat, welcome aboard! ",
            "ElevenLabs",
            "mp3",
        )
        .ok()
        .unwrap();
        assert_eq!(
            rel(dir.path(), &first),
            "Voice/Space Game/Hello chat, welcome aboard (ElevenLabs).mp3"
        );
        std::fs::write(&first, b"x").unwrap();
        let second = new_line(
            dir.path(),
            "",
            "Hello chat, welcome aboard!",
            "ElevenLabs",
            "mp3",
        )
        .ok()
        .unwrap();
        assert_eq!(
            rel(dir.path(), &second),
            "Voice/General/Hello chat, welcome aboard (ElevenLabs).mp3"
        );
        let again = new_line(
            dir.path(),
            "Space Game",
            "Hello chat, welcome aboard",
            "ElevenLabs",
            "mp3",
        )
        .ok()
        .unwrap();
        assert!(rel(dir.path(), &again).ends_with("(ElevenLabs) 2.mp3"));
    }

    #[test]
    fn a_moved_line_takes_its_words_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        ensure(root, &[]);
        assert!(root.join("Voice/Random").is_dir());
        for f in [
            "Voice/Random/Hi (my voice).wav",
            "Voice/Random/Hi (my voice).txt",
            "Voice/Retro/Hi (my voice).wav",
        ] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), f).unwrap();
        }
        let moved = move_line(root, "Voice/Random/Hi (my voice).wav", "🕹️ Retro")
            .ok()
            .unwrap();
        assert_eq!(moved, "Voice/Retro/Hi (my voice) 2.wav");
        assert_eq!(
            std::fs::read_to_string(root.join("Voice/Retro/Hi (my voice).wav")).unwrap(),
            "Voice/Retro/Hi (my voice).wav"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("Voice/Retro/Hi (my voice) 2.txt")).unwrap(),
            "Voice/Random/Hi (my voice).txt"
        );
        assert!(
            !root.join("Voice/Random/Hi (my voice).wav").exists()
                && !root.join("Voice/Random/Hi (my voice).txt").exists()
        );
        // a new area is made on the way; the same area is no move
        assert_eq!(
            move_line(root, &moved, "Night talk").ok().unwrap(),
            "Voice/Night talk/Hi (my voice) 2.wav"
        );
        assert_eq!(
            move_line(root, "Voice/Night talk/Hi (my voice) 2.wav", "Night talk")
                .ok()
                .unwrap(),
            "Voice/Night talk/Hi (my voice) 2.wav"
        );
        for (path, folder) in [
            ("Voice/Night talk/Hi (my voice) 2.wav", "🎉"),
            ("Music/a.mp3", "Retro"),
            ("Voice/../x.wav", "Retro"),
            ("Voice/Retro/none.wav", "General"),
        ] {
            assert!(move_line(root, path, folder).is_err(), "{path} -> {folder}");
        }
    }

    #[test]
    fn walk_finds_audio_in_folders_and_names_the_group() {
        let dir = tempfile::tempdir().unwrap();
        let music = dir.path().join("Music");
        std::fs::create_dir_all(music.join("Songs")).unwrap();
        for f in ["Songs/Gold.mp3", "Top.wav", "cover.jpg", ".hidden.mp3"] {
            std::fs::write(music.join(f), b"x").unwrap();
        }
        let mut out = Vec::new();
        walk(&music, "Music", 0, &mut out);
        let mut got: Vec<(String, String)> = out
            .iter()
            .map(|f| {
                (
                    f.1["path"].as_str().unwrap().into(),
                    f.1["group"].as_str().unwrap().into(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                ("Music/Songs/Gold.mp3".into(), "Songs".into()),
                ("Music/Top.wav".into(), String::new())
            ]
        );
        assert_eq!(
            cover(dir.path(), "Music").as_deref(),
            Some("Music/cover.jpg")
        );
        assert_eq!(cover(dir.path(), "SFX"), None);
    }

    #[test]
    fn only_a_picture_named_cover_is_served_beside_the_sounds() {
        assert!(is_cover(Path::new("/lib/Voice/Retro/cover.PNG")));
        for bad in [
            "/lib/SFX/photo.jpg",
            "/lib/SFX/cover.svg",
            "/lib/SFX/cover.html",
            "/lib/SFX/cover",
        ] {
            assert!(!is_cover(Path::new(bad)), "{bad}");
        }
    }
}
