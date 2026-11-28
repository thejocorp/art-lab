//! Your own ElevenLabs voice clone for Say it. The key stays
//! on this server (`eleven_key_file`, mode 600). Each line costs ElevenLabs
//! credits, so a line is made only when the user presses Say it with a Pro voice picked.

use super::{library, LiveState};
use crate::api::ApiError;
use axum::http::StatusCode;
use serde_json::{json, Value};

/// Their best model for content: audio tags like [excited] steer the delivery; a cloned voice is
/// trained for it.
const MODEL: &str = "eleven_v4";

fn key(live: &LiveState) -> Result<String, ApiError> {
    std::fs::read_to_string(&live.eleven_key_file)
        .ok()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty())
        .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "No ElevenLabs key found."))
}

fn eleven_err(e: impl std::fmt::Display) -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        format!("ElevenLabs did not answer: {e}"),
    )
}

/// The user's own clones (professional first), as {id, name}.
pub async fn voices(live: &LiveState) -> Result<Value, ApiError> {
    let r = live
        .http
        .get(format!("{}/voices", live.eleven_url))
        .header("xi-api-key", key(live)?)
        .send()
        .await
        .map_err(eleven_err)?;
    if !r.status().is_success() {
        return Err(eleven_err(r.status()));
    }
    let all: Value = r.json().await.map_err(eleven_err)?;
    let mut mine: Vec<(u8, Value)> = all["voices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| {
            // library voices the user added are "professional" too: only the ones the user owns
            if v["is_owner"] != true {
                return None;
            }
            let rank = match v["category"].as_str()? {
                "professional" => 0,
                "cloned" => 1,
                _ => return None,
            };
            Some((rank, json!({"id": v["voice_id"], "name": v["name"]})))
        })
        .collect();
    mine.sort_by_key(|m| m.0);
    Ok(json!(mine.into_iter().map(|m| m.1).collect::<Vec<_>>()))
}

/// The words a line says, its audio tags ("[excited]") left out.
fn spoken(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0u8;
    for c in text.chars() {
        match c {
            '[' => depth = depth.saturating_add(1),
            ']' => depth = depth.saturating_sub(1),
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One line in the voice `voice`, kept in the library's Voice folder `folder` under `name` (its first words when
/// empty), its words in a .txt beside it; answered with its library path.
pub async fn say(
    live: &LiveState,
    text: &str,
    voice: &str,
    folder: &str,
    name: &str,
) -> Result<Value, ApiError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > 2500 {
        return Err(ApiError::bad("Write 1 to 2500 letters."));
    }
    if voice.is_empty() || voice.len() > 40 || !voice.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(ApiError::bad("Pick a voice."));
    }
    let r = live
        .http
        .post(format!(
            "{}/text-to-speech/{voice}?output_format=mp3_44100_192",
            live.eleven_url
        ))
        .header("xi-api-key", key(live)?)
        // no voice_settings: the voice's own, as the user tunes them on ElevenLabs (v4 reads stability and similarity only)
        .json(&json!({"text": text, "model_id": MODEL}))
        .send()
        .await
        .map_err(eleven_err)?;
    if !r.status().is_success() {
        let code = r.status();
        let why = r.text().await.unwrap_or_default();
        return Err(eleven_err(format!(
            "{code} {}",
            why.chars().take(200).collect::<String>()
        )));
    }
    let mp3 = r.bytes().await.map_err(eleven_err)?;
    // the line is paid for: kept before anything else can fail
    let title = Some(name.trim()).filter(|n| !n.is_empty()).unwrap_or(text);
    let path = library::new_line(&live.library_dir, folder, title, "ElevenLabs", "mp3")?;
    std::fs::write(&path, &mp3).map_err(|e| ApiError::bad(format!("Cannot keep the line: {e}")))?;
    let _ = std::fs::write(path.with_extension("txt"), spoken(text));
    let rel = library::rel(&live.library_dir, &path);
    Ok(json!({ "path": rel }))
}
