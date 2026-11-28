//! X. Posts with the four keys the user saved on the X card (keys.rs,
//! OAuth 1.0a user context). X bills every call from credits the user buys (about $0.015 a post, $0.20 with a link), so
//! nothing posts by itself unless the user switched "Live now" on; every other call is their click.

use super::LiveState;
use crate::api::ApiError;
use base64::Engine;
use hmac::{Hmac, Mac};
use rand::distr::Alphanumeric;
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::Sha1;
use std::time::Duration;

const API: &str = "https://api.x.com/2";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    on_live: bool,
    /// Start (unix s) of the stream last announced.
    noticed: u64,
    /// The user's X name from the last key check.
    user: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Set {
    pub on_live: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct Post {
    pub text: String,
}

fn file(live: &LiveState) -> std::path::PathBuf {
    live.state_dir.join("x.json")
}

fn load(live: &LiveState) -> Saved {
    std::fs::read_to_string(file(live))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(live: &LiveState, s: &Saved) -> Result<(), ApiError> {
    super::twitch::write_private(&file(live), &serde_json::to_vec(s).unwrap_or_default())
        .map_err(|e| ApiError::bad(format!("Cannot keep the X settings: {e}")))
}

struct Keys {
    api_key: String,
    api_secret: String,
    access_token: String,
    access_secret: String,
}

fn keys(live: &LiveState) -> Option<Keys> {
    let k = super::keys::load(live, "x");
    let g = |n: &str| k.get(n).filter(|v| !v.is_empty()).cloned();
    Some(Keys {
        api_key: g("api_key")?,
        api_secret: g("api_secret")?,
        access_token: g("access_token")?,
        access_secret: g("access_secret")?,
    })
}

/// RFC 3986 percent-encoding, as OAuth 1.0a wants it.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// HMAC-SHA1 over the signature base string. `params` holds the oauth_* pairs and any query pairs; a JSON body is not signed.
fn signature(
    consumer_secret: &str,
    token_secret: &str,
    method: &str,
    url: &str,
    params: &[(&str, &str)],
) -> String {
    let mut p: Vec<(String, String)> = params.iter().map(|(a, b)| (enc(a), enc(b))).collect();
    p.sort();
    let ps = p
        .iter()
        .map(|(a, b)| format!("{a}={b}"))
        .collect::<Vec<_>>()
        .join("&");
    let base = format!("{method}&{}&{}", enc(url), enc(&ps));
    let mut mac = Hmac::<Sha1>::new_from_slice(
        format!("{}&{}", enc(consumer_secret), enc(token_secret)).as_bytes(),
    )
    .expect("HMAC takes any key length");
    mac.update(base.as_bytes());
    base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes())
}

fn authorization(k: &Keys, method: &str, url: &str) -> String {
    let nonce: String = rand::rng()
        .sample_iter(Alphanumeric)
        .take(32)
        .map(char::from)
        .collect();
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
        .to_string();
    let mut oauth = vec![
        ("oauth_consumer_key", k.api_key.as_str()),
        ("oauth_nonce", nonce.as_str()),
        ("oauth_signature_method", "HMAC-SHA1"),
        ("oauth_timestamp", ts.as_str()),
        ("oauth_token", k.access_token.as_str()),
        ("oauth_version", "1.0"),
    ];
    let sig = signature(&k.api_secret, &k.access_secret, method, url, &oauth);
    oauth.push(("oauth_signature", sig.as_str()));
    "OAuth ".to_string()
        + &oauth
            .iter()
            .map(|(a, b)| format!("{}=\"{}\"", enc(a), enc(b)))
            .collect::<Vec<_>>()
            .join(", ")
}

const NO_CREDITS: &str = "X has no credits for this app. X bills each call; buying credits is your choice (developer console, Billing).";

/// One call to X; its own words when it says no (they name the problem and hold no secret).
async fn call(
    live: &LiveState,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> Result<Value, ApiError> {
    let k = keys(live).ok_or_else(|| ApiError::bad("Save the four X keys first."))?;
    let url = format!("{API}{path}");
    let mut req = live
        .http
        .request(method.clone(), &url)
        .timeout(Duration::from_secs(15))
        .header("authorization", authorization(&k, method.as_str(), &url));
    if let Some(b) = body {
        req = req.json(&b);
    }
    let r = req
        .send()
        .await
        .map_err(|_| ApiError::bad("X did not answer."))?;
    let status = r.status().as_u16();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        return Ok(v);
    }
    let said: String = [&v["detail"], &v["title"], &v["errors"][0]["message"]]
        .iter()
        .find_map(|s| s.as_str())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect();
    let low = said.to_lowercase();
    Err(ApiError::bad(match status {
        401 => "X does not accept these keys. Paste them again on the X card, or run artlab-x-keys.".to_string(),
        402 => NO_CREDITS.to_string(),
        403 if low.contains("credit") => NO_CREDITS.to_string(),
        403 if low.contains("oauth1") || low.contains("permission") || low.contains("not permitted") => {
            "The access token can only read. In the X developer console set App permissions to Read and write, then regenerate the access token and save it again.".to_string()
        }
        429 => "X says too many requests. Try again in a few minutes.".to_string(),
        n if said.is_empty() => format!("X said no ({n})."),
        n => format!("X said no ({n}): {said}"),
    }))
}

pub fn view(live: &LiveState) -> Value {
    let s = load(live);
    json!({"keys": keys(live).is_some(), "on_live": s.on_live, "user": s.user})
}

pub fn set(live: &LiveState, req: Set) -> Result<Value, ApiError> {
    let mut s = load(live);
    if let Some(on) = req.on_live {
        s.on_live = on;
    }
    save(live, &s)?;
    Ok(view(live))
}

/// The user's "Check the keys" click: X says whose they are.
pub async fn check(live: &LiveState) -> Result<Value, ApiError> {
    let v = call(live, reqwest::Method::GET, "/users/me", None).await?;
    let user = v["data"]["username"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let mut s = load(live);
    s.user = user.clone();
    save(live, &s)?;
    Ok(json!({"user": user, "text": format!("The keys work: X knows you as @{user}.")}))
}

pub(super) fn checked(text: &str) -> Result<&str, ApiError> {
    let t = text.trim();
    if t.is_empty() {
        return Err(ApiError::bad("Write something first."));
    }
    if t.chars().count() > 280 {
        return Err(ApiError::bad("X takes up to 280 characters."));
    }
    Ok(t)
}

async fn tweet(live: &LiveState, text: &str) -> Result<String, ApiError> {
    let v = call(
        live,
        reqwest::Method::POST,
        "/tweets",
        Some(json!({"text": text})),
    )
    .await?;
    Ok(v["data"]["id"].as_str().unwrap_or_default().to_string())
}

/// The user's Post click.
pub async fn post(live: &LiveState, req: Post) -> Result<Value, ApiError> {
    let id = tweet(live, checked(&req.text)?).await?;
    Ok(json!({"text": "Posted on X.", "url": format!("https://x.com/i/status/{id}")}))
}

/// Every background round while streaming, with OBS's stream time; the same once-per-stream rule as Discord.
pub fn went_live(live: &std::sync::Arc<LiveState>, live_ms: u64) {
    let mut s = load(live);
    if !s.on_live || keys(live).is_none() {
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let Some(start) = super::discord::due(s.noticed, now, live_ms) else {
        return;
    };
    let Some(login) = live.twitch.login() else {
        return;
    };
    s.noticed = start;
    if save(live, &s).is_err() {
        return; // without the mark every round would post (and X bills each one)
    }
    let me = live.clone();
    tokio::spawn(async move {
        if let Err(e) = tweet(&me, &format!("Live now: https://www.twitch.tv/{login}")).await {
            tracing::warn!("live: x notice: {}", e.message());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{checked, enc, signature};

    #[test]
    fn signs_like_the_x_docs_example() {
        // developer.x.com "Creating a signature": the same inputs give the same signature
        let p = [
            ("include_entities", "true"),
            ("oauth_consumer_key", "xvz1evFS4wEEPTGEFPHBog"),
            ("oauth_nonce", "kYjzVBB8Y0ZFabxSWbWovY3uYSQ2pTgmZeNu2VS4cg"),
            ("oauth_signature_method", "HMAC-SHA1"),
            ("oauth_timestamp", "1318622958"),
            (
                "oauth_token",
                "370773112-GmHxMAgYyLbNEtIKZeRNFsMKPR9EyMZeS9weJAEb",
            ),
            ("oauth_version", "1.0"),
            (
                "status",
                "Hello Ladies + Gentlemen, a signed OAuth request!",
            ),
        ];
        let s = signature(
            "kAcSOqF21Fu85e7zjz7ZN2U4ZRhfV3WpwPAoE3Z7kBw",
            "LswwdoUaIvS8ltyTt5jkRh4J50vUPVVHtR2YPi5kE",
            "POST",
            "https://api.twitter.com/1.1/statuses/update.json",
            &p,
        );
        assert_eq!(s, "hCtSmYh+iHYCEqBWrE7C7hYmtUk=");
        assert_eq!(enc("a b+c/~"), "a%20b%2Bc%2F~");
    }

    #[test]
    fn text_is_trimmed_and_capped() {
        assert!(checked("   ").is_err());
        assert_eq!(checked(" hi ").ok(), Some("hi"));
        assert!(checked(&"é".repeat(280)).is_ok());
        assert!(checked(&"é".repeat(281)).is_err());
    }
}
