//! Keys the user pastes on a Social card or in Images, Search. Each
//! platform keeps its keys in its own 0600 file in the Live state dir; the page only learns which are saved,
//! never the values. Posting with them comes in the platform's own step.

use super::LiveState;
use crate::api::ApiError;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// (platform, fields). A field is (name, secret): a secret is never sent back; the others are shown.
const PLATFORMS: &[(&str, &[(&str, bool)])] = &[
    (
        "x",
        &[
            ("api_key", true),
            ("api_secret", true),
            ("access_token", true),
            ("access_secret", true),
        ],
    ),
    (
        "meta",
        &[
            ("app_id", false),
            ("app_secret", true),
            ("user_token", true),
        ],
    ),
    (
        "matrix",
        &[("homeserver", false), ("room", false), ("token", true)],
    ),
    ("tiktok", &[("client_key", false), ("client_secret", true)]),
    // the picture sites of the stock search (stock.rs): one free key each
    ("unsplash", &[("access_key", true)]),
    ("pexels", &[("api_key", true)]),
    ("pixabay", &[("api_key", true)]),
];

fn fields(platform: &str) -> Option<&'static [(&'static str, bool)]> {
    PLATFORMS
        .iter()
        .find(|(p, _)| *p == platform)
        .map(|(_, f)| *f)
}

fn file(live: &LiveState, platform: &str) -> std::path::PathBuf {
    live.state_dir.join(format!("keys-{platform}.json"))
}

pub(crate) fn load(live: &LiveState, platform: &str) -> BTreeMap<String, String> {
    std::fs::read_to_string(file(live, platform))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Every platform: saved secrets as true, plain fields with their value, missing ones as false.
pub fn view(live: &LiveState) -> Value {
    let mut all = Map::new();
    for (p, fs) in PLATFORMS {
        let saved = load(live, p);
        let mut one = Map::new();
        for (f, secret) in *fs {
            one.insert(
                (*f).into(),
                match saved.get(*f) {
                    Some(v) if !secret => json!(v),
                    Some(_) => json!(true),
                    None => json!(false),
                },
            );
        }
        all.insert((*p).into(), Value::Object(one));
    }
    Value::Object(all)
}

fn check(field: &str, v: &str) -> Result<(), ApiError> {
    if v.len() > 600 || v.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ApiError::bad(
            "A key has no spaces and is not that long. Copy it again.",
        ));
    }
    match field {
        "homeserver" if !v.starts_with("https://") => Err(ApiError::bad(
            "The homeserver starts with https:// (for example https://matrix-client.matrix.org).",
        )),
        "room" if !(v.starts_with('!') && v.contains(':')) => Err(ApiError::bad(
            "The room ID starts with ! and has a : in it (Room settings, Advanced).",
        )),
        _ => Ok(()),
    }
}

/// Saves the non-empty fields the user typed; `{"remove": true}` forgets the platform's keys.
pub fn set(live: &LiveState, platform: &str, body: Map<String, Value>) -> Result<Value, ApiError> {
    let fs = fields(platform).ok_or_else(|| ApiError::bad("Unknown platform."))?;
    if body.get("remove") == Some(&json!(true)) {
        let _ = std::fs::remove_file(file(live, platform));
        return Ok(view(live));
    }
    let mut saved = load(live, platform);
    for (k, v) in body {
        if !fs.iter().any(|(f, _)| *f == k) {
            return Err(ApiError::bad(format!("Unknown field {k}.")));
        }
        let v = v.as_str().unwrap_or_default().trim();
        if v.is_empty() {
            continue; // an empty box keeps what was saved
        }
        check(&k, v)?;
        saved.insert(k, v.to_string());
    }
    super::twitch::write_private(
        &file(live, platform),
        &serde_json::to_vec(&saved).unwrap_or_default(),
    )
    .map_err(|e| ApiError::bad(format!("Cannot keep the keys: {e}")))?;
    Ok(view(live))
}
