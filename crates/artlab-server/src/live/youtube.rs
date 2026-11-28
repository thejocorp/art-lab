//! YouTube connect. The user makes a
//! Google "Desktop app" login client once and pastes its id and secret on the Social page; Connect opens Google's
//! consent page in their browser (Google refuses sign-in inside embedded app windows), Google sends the browser back
//! to Art Lab's own address with a one-time code, and the page hands that code here. Google's rules for desktop
//! apps (developers.google.com/identity/protocols/oauth2/native-app): loopback redirect http://127.0.0.1:<port>,
//! PKCE with S256. Only the refresh token and the channel name are kept, in a 0600 file; nothing goes back to the
//! page but "connected" and the channel's name.

use super::LiveState;
use crate::api::ApiError;
use base64::Engine;
use rand::distr::{Alphanumeric, SampleString};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Digest;
use std::time::Duration;

/// Uploads (Shorts) and the live broadcast settings, the two things the YouTube card promises.
const SCOPES: &str =
    "https://www.googleapis.com/auth/youtube https://www.googleapis.com/auth/youtube.upload";

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    client_id: String,
    client_secret: String,
    refresh_token: String,
    channel: String,
    /// The sign-in in progress: Google must send this state back; the verifier proves the code is ours.
    state: String,
    verifier: String,
    /// Reel file -> YouTube video id, so a reel is not sent twice.
    uploads: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Set {
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
    pub remove: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Upload {
    pub file: String,
    pub title: String,
    pub description: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Back {
    pub code: Option<String>,
    pub state: Option<String>,
    pub error: Option<String>,
}

fn file(live: &LiveState) -> std::path::PathBuf {
    live.state_dir.join("youtube.json")
}

fn load(live: &LiveState) -> Saved {
    std::fs::read_to_string(file(live))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save(live: &LiveState, s: &Saved) -> Result<(), ApiError> {
    super::twitch::write_private(&file(live), &serde_json::to_vec(s).unwrap_or_default())
        .map_err(|e| ApiError::bad(format!("Cannot keep the YouTube login: {e}")))
}

/// Google sends the browser back here; the root page passes the code on (Desktop app clients take any port).
fn redirect(live: &LiveState) -> String {
    format!("http://127.0.0.1:{}/", live.port)
}

pub fn view(live: &LiveState) -> Value {
    let s = load(live);
    json!({"client": !s.client_id.is_empty(), "connected": !s.refresh_token.is_empty(), "channel": s.channel})
}

pub fn set(live: &LiveState, req: Set) -> Result<Value, ApiError> {
    if req.remove == Some(true) {
        let _ = std::fs::remove_file(file(live));
        return Ok(view(live));
    }
    let (Some(id), Some(secret)) = (req.client_id, req.client_secret) else {
        return Err(ApiError::bad("Paste the client ID and the client secret."));
    };
    let (id, secret) = (id.trim(), secret.trim());
    let plain = |t: &str| {
        !t.is_empty()
            && t.len() <= 200
            && t.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    if !id.ends_with(".apps.googleusercontent.com") || !plain(id) {
        return Err(ApiError::bad(
            "That is not a Google client ID (it ends in .apps.googleusercontent.com).",
        ));
    }
    if !plain(secret) {
        return Err(ApiError::bad(
            "That is not a client secret (Clients page, your Desktop client, Client secret).",
        ));
    }
    // a new client means a new login
    save(
        live,
        &Saved {
            client_id: id.into(),
            client_secret: secret.into(),
            ..Saved::default()
        },
    )?;
    Ok(view(live))
}

/// The Connect click: Google's consent address, with a fresh state and PKCE challenge.
pub fn connect(live: &LiveState) -> Result<Value, ApiError> {
    let mut s = load(live);
    if s.client_id.is_empty() {
        return Err(ApiError::bad("Paste the client ID and secret first."));
    }
    let mut rng = rand::rng();
    s.state = Alphanumeric.sample_string(&mut rng, 32);
    s.verifier = Alphanumeric.sample_string(&mut rng, 64); // 43 to 128 unreserved characters
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(s.verifier.as_bytes()));
    let url = reqwest::Url::parse_with_params(
        &live.youtube_auth,
        [
            ("client_id", s.client_id.as_str()),
            ("redirect_uri", &redirect(live)),
            ("response_type", "code"),
            ("scope", SCOPES),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
            ("state", &s.state),
            ("access_type", "offline"), // a refresh token, so the user signs in once
            ("prompt", "consent"),
        ],
    )
    .map_err(|_| ApiError::bad("The Google sign-in address in the config is wrong."))?;
    save(live, &s)?;
    Ok(json!({"url": url.as_str()}))
}

/// Google came back: the code is swapped for a refresh token, then the channel's name is read.
pub async fn callback(live: &LiveState, b: Back) -> Result<Value, ApiError> {
    let mut s = load(live);
    let (want, verifier) = (
        std::mem::take(&mut s.state),
        std::mem::take(&mut s.verifier),
    );
    if want.is_empty() || b.state.as_deref() != Some(want.as_str()) {
        return Err(ApiError::bad(
            "This sign-in is old or not from Art Lab. Click Connect again.",
        ));
    }
    save(live, &s)?; // a state works once
    if let Some(e) = b.error {
        return Err(ApiError::bad(if e == "access_denied" {
            "You did not allow it on Google's page.".into()
        } else {
            format!("Google said: {e}.")
        }));
    }
    let code = b.code.unwrap_or_default();
    let form = [
        ("code", code.as_str()),
        ("client_id", &s.client_id),
        ("client_secret", &s.client_secret),
        ("redirect_uri", &redirect(live)),
        ("grant_type", "authorization_code"),
        ("code_verifier", &verifier),
    ];
    let r = live
        .http
        .post(&live.youtube_token)
        .timeout(Duration::from_secs(15))
        .form(&form)
        .send()
        .await
        .map_err(|_| ApiError::bad("Google did not answer. Try Connect again."))?;
    let ok = r.status().is_success();
    let t: Value = r.json().await.unwrap_or(Value::Null);
    let refresh = t["refresh_token"].as_str().unwrap_or_default();
    if !ok || refresh.is_empty() {
        let why = t["error_description"]
            .as_str()
            .or(t["error"].as_str())
            .unwrap_or("no login came back");
        return Err(ApiError::bad(format!(
            "Google refused the sign-in ({why}). Check the client ID and secret."
        )));
    }
    s.refresh_token = refresh.into();
    if let Some(access) = t["access_token"].as_str() {
        s.channel = channel(live, access).await.unwrap_or_default();
    }
    save(live, &s)?;
    Ok(view(live))
}

/// The channel's title (1 quota unit); empty when the account has no channel yet.
async fn channel(live: &LiveState, access: &str) -> Option<String> {
    let r = live
        .http
        .get(format!(
            "{}/channels?part=snippet&mine=true",
            live.youtube_api
        ))
        .bearer_auth(access)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    let v: Value = r.json().await.ok()?;
    v["items"][0]["snippet"]["title"]
        .as_str()
        .map(str::to_string)
}

/// A fresh access token. A login Google ended (test mode: after 7 days) is dropped, so the card offers Connect again.
async fn access(live: &LiveState, s: &mut Saved) -> Result<String, ApiError> {
    if s.refresh_token.is_empty() {
        return Err(ApiError::bad("Connect YouTube first."));
    }
    let form = [
        ("client_id", s.client_id.as_str()),
        ("client_secret", &s.client_secret),
        ("refresh_token", &s.refresh_token),
        ("grant_type", "refresh_token"),
    ];
    let r = live
        .http
        .post(&live.youtube_token)
        .timeout(Duration::from_secs(15))
        .form(&form)
        .send()
        .await
        .map_err(|_| ApiError::bad("Google did not answer. Try again."))?;
    let ok = r.status().is_success();
    let t: Value = r.json().await.unwrap_or(Value::Null);
    match t["access_token"].as_str() {
        Some(a) if ok => Ok(a.to_string()),
        _ if t["error"] == "invalid_grant" => {
            s.refresh_token.clear();
            s.channel.clear();
            save(live, s)?;
            Err(ApiError::bad("Google ended the YouTube login (in test mode it lasts 7 days). Click Connect on the YouTube card."))
        }
        _ => Err(ApiError::bad(
            "Google refused the login. Click Connect on the YouTube card.",
        )),
    }
}

fn read_json(p: std::path::PathBuf) -> Value {
    std::fs::read_to_string(p)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

/// The finished reels, with the ones already on YouTube marked: first the Reel Builder's own, newest first
/// (live/reel.rs; reel_quick.py names them Reel_<yyyymmdd>_<title>.mp4 and keeps their titles in reels_built.json),
/// then the ones the user's reels tool listed in its manifest.
fn reel_list(live: &LiveState, s: &Saved) -> Vec<Value> {
    let built = read_json(live.state_dir.join("reels_built.json"));
    let mut mine: Vec<(std::time::SystemTime, String)> = std::fs::read_dir(&live.reels_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let rest = name.strip_prefix("Reel_")?.strip_suffix(".mp4")?.as_bytes();
            let dated =
                rest.len() > 9 && rest[..8].iter().all(u8::is_ascii_digit) && rest[8] == b'_';
            let md = e.metadata().ok().filter(|m| dated && m.is_file())?;
            Some((md.modified().ok()?, name))
        })
        .collect();
    mine.sort_by_key(|m| std::cmp::Reverse(m.0));
    let mut out: Vec<Value> = mine
        .into_iter()
        .map(|(_, file)| {
            let b = &built[file.as_str()];
            // a reel made before reels_built.json existed: its title from the name, "Reel_20261111_" and ".mp4" cut off
            let title = b["title"].as_str().map(str::to_string).unwrap_or_else(|| file[14..file.len() - 4].replace('_', " "));
            json!({"file": file, "reel": null, "lang": null, "title": title, "summary": null, "seconds": b["seconds"], "uploaded": s.uploads.get(&file)})
        })
        .collect();
    let m = read_json(live.reels_dir.join("reels_manifest.json"));
    for r in m["reels"].as_array().into_iter().flatten() {
        for (lang, f) in r["files"].as_object().into_iter().flatten() {
            let file = f["file"].as_str().unwrap_or_default();
            // a plain name in this folder only: the manifest never points elsewhere
            if file.is_empty() || file.contains('/') || !live.reels_dir.join(file).is_file() {
                continue;
            }
            let l = lang.to_lowercase();
            out.push(json!({"file": file, "reel": r["reel"], "lang": lang, "title": r[format!("title_{l}")],
                            "summary": r[format!("summary_{l}")], "seconds": f["duration"], "uploaded": s.uploads.get(file)}));
        }
    }
    out
}

pub fn reels(live: &LiveState) -> Value {
    json!({"reels": reel_list(live, &load(live))})
}

/// YouTube's own words for the common refusals, else its message.
async fn refused(r: reqwest::Response) -> ApiError {
    let code = r.status().as_u16();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    match v["error"]["errors"][0]["reason"]
        .as_str()
        .unwrap_or_default()
    {
        "quotaExceeded" => {
            ApiError::bad("YouTube's daily limit for this app is used up. Try again tomorrow.")
        }
        "uploadLimitExceeded" => {
            ApiError::bad("Your channel reached YouTube's upload limit for today.")
        }
        _ => ApiError::bad(format!(
            "YouTube said no ({code}): {}",
            v["error"]["message"].as_str().unwrap_or("no reason given")
        )),
    }
}

static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        BUSY.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// YouTube's limits: title 1 to 100 characters, description 5000, neither with < or >.
pub(super) fn title(t: &str) -> Result<&str, ApiError> {
    let t = t.trim();
    if t.is_empty() || t.chars().count() > 100 || t.contains(['<', '>']) {
        return Err(ApiError::bad("A title has 1 to 100 letters and no < or >."));
    }
    Ok(t)
}

/// The user's "Upload as private Short": one reel at a time, always private; the user makes it public in YouTube Studio.
pub async fn upload(live: &LiveState, req: Upload) -> Result<Value, ApiError> {
    if BUSY.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err(ApiError::bad(
            "An upload is running. Wait for it to finish.",
        ));
    }
    let _running = Running;
    let mut s = load(live);
    let list = reel_list(live, &s);
    let Some(reel) = list.iter().find(|r| r["file"] == req.file.as_str()) else {
        return Err(ApiError::bad("That reel is not among the finished reels."));
    };
    if let Some(id) = reel["uploaded"].as_str() {
        return Err(ApiError::bad(format!(
            "This reel is on YouTube already: https://studio.youtube.com/video/{id}/edit"
        )));
    }
    let title = title(&req.title)?;
    let mut desc = req.description.unwrap_or_default().trim().to_string();
    if desc.chars().count() > 4900 || desc.contains(['<', '>']) {
        return Err(ApiError::bad("The description is too long or has < or >."));
    }
    if !format!("{title} {desc}").to_lowercase().contains("#shorts") {
        desc = if desc.is_empty() {
            "#Shorts".into()
        } else {
            format!("{desc}\n\n#Shorts")
        };
    }
    let bytes = tokio::fs::read(live.reels_dir.join(&req.file))
        .await
        .map_err(|e| ApiError::bad(format!("Cannot read the reel: {e}")))?;
    let token = access(live, &mut s).await?;
    let lang = reel["lang"].as_str().unwrap_or_default().to_lowercase();
    let mut meta = json!({
        "snippet": {"title": title, "description": desc, "categoryId": "22"},
        "status": {"privacyStatus": "private", "selfDeclaredMadeForKids": false}
    });
    if !lang.is_empty() {
        // a Reel Builder reel has no language of its own: YouTube then finds it in the sound
        meta["snippet"]["defaultLanguage"] = json!(lang);
        meta["snippet"]["defaultAudioLanguage"] = json!(lang);
    }
    // resumable upload: the details first, then the file to the address YouTube gives
    let r = live
        .http
        .post(format!(
            "{}/videos?uploadType=resumable&part=snippet,status",
            live.youtube_upload
        ))
        .bearer_auth(&token)
        .header("X-Upload-Content-Type", "video/mp4")
        .header("X-Upload-Content-Length", bytes.len())
        .timeout(Duration::from_secs(30))
        .json(&meta)
        .send()
        .await
        .map_err(|_| ApiError::bad("YouTube did not answer. Try again."))?;
    if !r.status().is_success() {
        return Err(refused(r).await);
    }
    let Some(at) = r
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
    else {
        return Err(ApiError::bad("YouTube gave no upload address. Try again."));
    };
    let r = live
        .http
        .put(&at)
        .bearer_auth(&token)
        .header("content-type", "video/mp4")
        .timeout(Duration::from_secs(15 * 60))
        .body(bytes)
        .send()
        .await
        .map_err(|_| ApiError::bad("The upload broke off. Try again."))?;
    if !r.status().is_success() {
        return Err(refused(r).await);
    }
    let v: Value = r.json().await.unwrap_or(Value::Null);
    let Some(id) = v["id"].as_str() else {
        return Err(ApiError::bad(
            "YouTube took the file but gave no video id. Look in YouTube Studio.",
        ));
    };
    s.uploads.insert(req.file.clone(), id.to_string());
    save(live, &s)?;
    Ok(
        json!({"id": id, "studio": format!("https://studio.youtube.com/video/{id}/edit"), "watch": format!("https://youtube.com/shorts/{id}")}),
    )
}
