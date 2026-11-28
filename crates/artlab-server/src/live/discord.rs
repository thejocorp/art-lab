//! Discord "Live now" (the user's list: the Social tab; SOCIAL-HUB.md slice 4). The user pastes a channel webhook link once;
//! when a stream starts, Art Lab posts "Live now" with their Twitch link there, unless the user switched it off. The link
//! is a secret (anyone with it can post): it stays in a 0600 file and is never sent back to the page.

use super::LiveState;
use crate::api::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    webhook: String,
    on_live: bool,
    /// Start (unix s) of the stream last announced.
    noticed: u64,
}

#[derive(Debug, Default, Deserialize)]
pub struct Set {
    pub webhook: Option<String>,
    pub on_live: Option<bool>,
    pub remove: Option<bool>,
}

fn file(live: &LiveState) -> std::path::PathBuf {
    live.state_dir.join("discord.json")
}

fn load(live: &LiveState) -> Saved {
    std::fs::read_to_string(file(live))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(live: &LiveState, s: &Saved) -> Result<(), ApiError> {
    super::twitch::write_private(&file(live), &serde_json::to_vec(s).unwrap_or_default())
        .map_err(|e| ApiError::bad(format!("Cannot keep the Discord link: {e}")))
}

/// Only Discord's own webhook links (`<host>/api/webhooks/<id>/<token>`): Art Lab never posts anywhere else.
fn valid(live: &LiveState, url: &str) -> bool {
    live.discord_hosts.iter().any(|h| {
        url.strip_prefix(h.as_str())
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(id, token)| {
                !id.is_empty()
                    && id.bytes().all(|b| b.is_ascii_digit())
                    && !token.is_empty()
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            })
    })
}

pub fn view(live: &LiveState) -> Value {
    let s = load(live);
    json!({"connected": !s.webhook.is_empty(), "on_live": s.on_live})
}

pub fn set(live: &LiveState, req: Set) -> Result<Value, ApiError> {
    if req.remove == Some(true) {
        let _ = std::fs::remove_file(file(live));
        return Ok(view(live));
    }
    let mut s = load(live);
    if let Some(url) = req.webhook {
        let url = url.trim();
        if !valid(live, url) {
            return Err(ApiError::bad("That is not a Discord webhook link (Channel settings, Integrations, Webhooks, Copy URL)."));
        }
        s.webhook = url.to_string();
        s.on_live = true; // a webhook is pasted for this
    }
    if let Some(on) = req.on_live {
        s.on_live = on;
    }
    if s.webhook.is_empty() {
        return Err(ApiError::bad("Paste the webhook link first."));
    }
    save(live, &s)?;
    Ok(view(live))
}

async fn post(live: &LiveState, webhook: &str, text: &str) -> Result<(), ApiError> {
    // no @everyone or role pings, whatever the text says
    let body = json!({"content": text, "allowed_mentions": {"parse": []}});
    let r = live
        .http
        .post(webhook)
        .timeout(Duration::from_secs(10))
        .json(&body)
        .send()
        .await
        .map_err(|_| ApiError::bad("Discord did not answer."))?;
    match r.status().as_u16() {
        200..=299 => Ok(()),
        401 | 404 => Err(ApiError::bad(
            "Discord does not know this webhook any more. Paste a new link.",
        )),
        n => Err(ApiError::bad(format!("Discord said no ({n})."))),
    }
}

/// The user's "Send a test" click.
pub async fn test(live: &LiveState) -> Result<Value, ApiError> {
    let s = load(live);
    if s.webhook.is_empty() {
        return Err(ApiError::bad("Paste the webhook link first."));
    }
    post(
        live,
        &s.webhook,
        "Art Lab is connected: this channel gets a note when the stream starts.",
    )
    .await?;
    Ok(json!({"text": "Sent. Look in your Discord channel."}))
}

/// A notice for this stream is due: it began under 10 min ago and is not the one already announced. The start
/// time, not an off-to-on change, so an Art Lab restart in the middle of a stream does not post twice.
pub(super) fn due(noticed: u64, now: u64, live_ms: u64) -> Option<u64> {
    let start = now.saturating_sub(live_ms / 1000);
    (live_ms < 10 * 60 * 1000 && noticed.abs_diff(start) > 120).then_some(start)
}

/// Every background round while streaming, with OBS's stream time.
pub fn went_live(live: &std::sync::Arc<LiveState>, live_ms: u64) {
    let mut s = load(live);
    if s.webhook.is_empty() || !s.on_live {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Some(start) = due(s.noticed, now, live_ms) else {
        return;
    };
    let Some(login) = live.twitch.login() else {
        return;
    }; // not connected yet: the next round tries again
    s.noticed = start;
    if save(live, &s).is_err() {
        return; // without the mark every round would post
    }
    let me = live.clone();
    tokio::spawn(async move {
        if let Err(e) = post(
            &me,
            &s.webhook,
            &format!("Live now: https://www.twitch.tv/{login}"),
        )
        .await
        {
            tracing::warn!("live: discord notice: {}", e.message());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::due;

    #[test]
    fn one_notice_per_stream_and_none_for_an_old_one() {
        let now = 1_000_000;
        assert_eq!(due(0, now, 5_000), Some(now - 5)); // a fresh stream
        assert_eq!(due(now - 5, now + 300, 305_000), None); // Art Lab restarted 5 min in: same start
        assert_eq!(due(0, now, 11 * 60 * 1000), None); // connected mid-stream: no surprise post
        assert_eq!(due(now - 3600, now, 2_000), Some(now - 2)); // the next stream
    }
}
