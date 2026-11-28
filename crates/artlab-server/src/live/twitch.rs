//! Twitch: game, title and tags per game, one Sync button, viewers. Helix only (no GQL). The token lives in a
//! file with mode 600 and never appears in a response or a log line.

use super::LiveState;
use crate::api::ApiError;
use crate::config::StreamSetup;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Twitch answers 429 when the channel changes too fast: 10 s between changes, 60 s after a 429.
const MIN_GAP: Duration = Duration::from_secs(10);
const BACK_OFF: Duration = Duration::from_secs(60);
/// The channel and stream are read again after this long.
const STALE: Duration = Duration::from_secs(30);
/// twitchtokengenerator.com keeps the app secret, so its tokens are renewed through its own API.
const TTG_CLIENT: &str = "gp762nuuoqcoxypju8c569th9wz7q5";

/// What Twitch holds, as last read or written.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Channel {
    pub title: String,
    pub game_id: String,
    pub game_name: String,
    pub live: bool,
    pub viewers: u64,
    pub followers: u64,
}

/// The token file. No Debug: the token must not get into a log by accident.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Auth {
    token: String,
    refresh_token: String,
    client_id: String,
    user_id: String,
    login: String,
    /// Kept so another program sharing this file still finds its scopes after Art Lab saves a renewed token.
    scopes: Vec<String>,
}

#[derive(Default)]
struct Inner {
    connected: bool,
    login: String,
    channel: Channel,
    read_at: Option<Instant>,
    last_update: Option<Instant>,
    blocked_until: Option<Instant>,
}

pub struct Twitch {
    /// The setups from `[live.setups]`.
    setups: BTreeMap<String, StreamSetup>,
    token_file: PathBuf,
    drafts_file: PathBuf,
    api: String,
    id: String,
    ttg: String,
    irc_ws: String,
    http: reqwest::Client,
    inner: Mutex<Inner>,
    /// One Helix write or token change at a time.
    op: tokio::sync::Mutex<()>,
}

/// What the top bar needs.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TwitchView {
    pub connected: bool,
    pub live: bool,
    pub viewers: u64,
    pub followers: u64,
}

/// Percent-encoding for a form value or a path part.
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Writes a file readable by the user only, atomically.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(bytes)?;
    std::fs::rename(&tmp, path)
}

enum Said {
    Login,
    Refused(String),
    Down,
}

/// Joins the channel as the user, sends the line once Twitch confirms the join (USERSTATE), and waits for the confirmation
/// of the line (USERSTATE again) or a NOTICE saying why not. 8 s at most.
async fn irc_say(url: &str, auth: &Auth, text: &str) -> Result<(), Said> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let chan = auth.login.to_lowercase();
    let talk = async {
        let (mut ws, _) = tokio_tungstenite::connect_async(url)
            .await
            .map_err(|_| Said::Down)?;
        let hello = [
            "CAP REQ :twitch.tv/tags twitch.tv/commands".to_string(),
            format!("PASS oauth:{}", auth.token),
            format!("NICK {chan}"),
            format!("JOIN #{chan}"),
        ];
        for l in hello {
            ws.send(Message::text(l)).await.map_err(|_| Said::Down)?;
        }
        let mut sent = false;
        while let Some(m) = ws.next().await {
            let m = m.map_err(|_| Said::Down)?;
            let Ok(t) = m.to_text() else { continue };
            for line in t.lines() {
                if let Some(rest) = line.strip_prefix("PING") {
                    ws.send(Message::text(format!("PONG{rest}")))
                        .await
                        .map_err(|_| Said::Down)?;
                } else if line.contains(" NOTICE ") {
                    let why = line.rsplit_once(" :").map_or("", |x| x.1).to_string();
                    return Err(
                        if why.contains("authentication failed") || why.contains("auth") {
                            Said::Login
                        } else {
                            Said::Refused(why)
                        },
                    );
                } else if line.contains(&format!(" USERSTATE #{chan}")) {
                    if sent {
                        let _ = ws.close(None).await;
                        return Ok(());
                    }
                    ws.send(Message::text(format!("PRIVMSG #{chan} :{text}")))
                        .await
                        .map_err(|_| Said::Down)?;
                    sent = true;
                }
            }
        }
        Err(Said::Down)
    };
    tokio::time::timeout(Duration::from_secs(8), talk)
        .await
        .unwrap_or(Err(Said::Down))
}

fn read_auth(path: &Path) -> Option<Auth> {
    let a: Auth = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    (!a.token.is_empty()).then_some(a)
}

impl Twitch {
    pub fn new(cfg: &crate::config::LiveConfig) -> Self {
        let state = crate::config::expand_home(&cfg.state_dir);
        let token_file = crate::config::expand_home(&cfg.twitch_token_file);
        let auth = read_auth(&token_file);
        Self {
            setups: cfg.setups.clone(),
            drafts_file: state.join("twitch-drafts.json"),
            api: cfg.twitch_api.trim_end_matches('/').into(),
            id: cfg.twitch_id.trim_end_matches('/').into(),
            ttg: cfg.twitch_ttg.trim_end_matches('/').into(),
            irc_ws: cfg.twitch_irc_ws.clone(),
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()
                .expect("http client"),
            inner: Mutex::new(Inner {
                connected: auth.is_some(),
                login: auth.map(|a| a.login).unwrap_or_default(),
                ..Default::default()
            }),
            token_file,
            op: Default::default(),
        }
    }

    pub fn view(&self) -> TwitchView {
        let i = self.inner.lock().unwrap();
        TwitchView {
            connected: i.connected,
            live: i.channel.live,
            viewers: i.channel.viewers,
            followers: i.channel.followers,
        }
    }

    /// The channel's login while connected (the chat reader joins it).
    pub fn login(&self) -> Option<String> {
        let i = self.inner.lock().unwrap();
        (i.connected && !i.login.is_empty()).then(|| i.login.clone())
    }

    // ---- drafts --------------------------------------------------------------------------------

    fn saved_drafts(&self) -> BTreeMap<String, Draft> {
        std::fs::read_to_string(&self.drafts_file)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Every setup: the configured ones (the user's saved changes over them) and the ones the user added on the page.
    pub fn drafts(&self) -> Value {
        let saved = self.saved_drafts();
        let pick = |mine: Option<&String>, fallback: &str| {
            mine.filter(|s| !s.is_empty())
                .map(String::as_str)
                .unwrap_or(fallback)
                .to_string()
        };
        let mut out = serde_json::Map::new();
        for (key, p) in &self.setups {
            let d = saved.get(key);
            out.insert(
                key.clone(),
                json!({
                    "name": pick(d.map(|d| &d.name), &p.name),
                    "game_id": p.game_id, "game_name": p.game_name,
                    "title": pick(d.map(|d| &d.title), &p.title),
                    "tags": pick(d.map(|d| &d.tags), &p.tags),
                    "edited": d.is_some(), "added": false,
                }),
            );
        }
        for (k, d) in saved
            .iter()
            .filter(|(k, d)| !self.setups.contains_key(*k) && !d.game_id.is_empty())
        {
            out.insert(
                k.clone(),
                json!({"name": d.name, "game_id": d.game_id, "game_name": d.game_name,
                       "title": d.title, "tags": d.tags, "edited": true, "added": true}),
            );
        }
        out.into()
    }

    /// The Twitch category of a setup, configured or added.
    fn game_of(&self, key: &str) -> Option<(String, String)> {
        if let Some(p) = self.setups.get(key) {
            return Some((p.game_id.clone(), p.game_name.clone()));
        }
        self.saved_drafts()
            .remove(key)
            .filter(|d| !d.game_id.is_empty())
            .map(|d| (d.game_id, d.game_name))
    }

    pub fn save_draft(&self, game: &str, change: DraftChange) -> Result<Value, ApiError> {
        let mut saved = self.saved_drafts();
        let key = match change {
            DraftChange::Add { name, from } => {
                let (game_id, game_name) = self
                    .game_of(&from)
                    .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "Unknown game."))?;
                let name = clean_name(&name)?;
                let base = self.drafts()[from.as_str()].clone();
                let slug: String = name
                    .to_lowercase()
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                    .collect::<String>()
                    .split('_')
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join("_")
                    .chars()
                    .take(24)
                    .collect();
                let stem = format!("my_{}", if slug.is_empty() { "setup" } else { &slug });
                let key = (1..)
                    .map(|n| {
                        if n == 1 {
                            stem.clone()
                        } else {
                            format!("{stem}_{n}")
                        }
                    })
                    .find(|k| !saved.contains_key(k) && !self.setups.contains_key(k))
                    .unwrap_or(stem);
                let text = |k: &str| base[k].as_str().unwrap_or_default().to_string();
                saved.insert(
                    key.clone(),
                    Draft {
                        name,
                        title: text("title"),
                        tags: text("tags"),
                        game_id,
                        game_name,
                    },
                );
                key
            }
            _ if self.game_of(game).is_none() => {
                return Err(ApiError::new(StatusCode::NOT_FOUND, "Unknown game."));
            }
            // a configured setup goes back to its config; one the user added goes away
            DraftChange::Reset => {
                saved.remove(game);
                game.to_string()
            }
            DraftChange::Set { title, tags, name } => {
                let old = saved.remove(game).unwrap_or_default();
                let name = match name {
                    Some(n) => clean_name(&n)?,
                    None => old.name,
                };
                saved.insert(
                    game.to_string(),
                    Draft {
                        name,
                        title: clean_title(&title),
                        tags: tags_list(&tags).join(", "),
                        game_id: old.game_id,
                        game_name: old.game_name,
                    },
                );
                game.to_string()
            }
        };
        if let Some(d) = self.drafts_file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let tmp = self.drafts_file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&saved).unwrap_or_default())
            .and_then(|_| std::fs::rename(&tmp, &self.drafts_file))
            .map_err(|e| ApiError::bad(format!("Cannot save the setup: {e}")))?;
        let mut v = self.drafts()[key.as_str()].clone();
        if v.is_object() {
            v["key"] = json!(key);
        }
        Ok(v)
    }

    // ---- the user writes in their chat -----------------------------------------------------------------

    /// One line from the user into their own chat: a short IRC connection over TLS with
    /// their token (scope chat:edit). The anonymous reader then gets the line like everyone's, so the page shows it.
    pub async fn say(&self, text: &str) -> Result<(), ApiError> {
        // one line only: a CR or LF would start a new IRC command
        let text: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let text = text.trim();
        if text.is_empty() || text.chars().count() > 500 {
            return Err(ApiError::bad("A chat line is 1 to 500 characters."));
        }
        for attempt in 0..2 {
            let auth = self.auth()?;
            match irc_say(&self.irc_ws, &auth, text).await {
                Ok(()) => return Ok(()),
                Err(Said::Login) if attempt == 0 && self.renew(&auth).await => continue,
                Err(Said::Login) => break,
                Err(Said::Refused(why)) => {
                    return Err(ApiError::bad(format!("Twitch did not post it: {why}")))
                }
                Err(Said::Down) => return Err(ApiError::bad("Twitch chat did not answer.")),
            }
        }
        Err(ApiError::bad("Twitch refused the token. Paste a new one."))
    }

    // ---- Helix ---------------------------------------------------------------------------------

    fn auth(&self) -> Result<Auth, ApiError> {
        read_auth(&self.token_file).ok_or_else(|| {
            ApiError::new(
                StatusCode::CONFLICT,
                "Twitch is not connected. Paste a token in Setup.",
            )
        })
    }

    /// One Helix call with the saved token; a 401 renews the token once and tries again.
    async fn helix(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value), ApiError> {
        for attempt in 0..2 {
            let auth = self.auth()?;
            let mut req = self
                .http
                .request(method.clone(), format!("{}{path}", self.api))
                .header("Client-ID", &auth.client_id)
                .bearer_auth(&auth.token);
            if let Some(b) = body {
                req = req.json(b);
            }
            let res = req
                .send()
                .await
                .map_err(|_| ApiError::bad("Twitch did not answer."))?;
            let status = res.status();
            if status == StatusCode::UNAUTHORIZED && attempt == 0 && self.renew(&auth).await {
                continue;
            }
            let data = res.json::<Value>().await.unwrap_or(Value::Null);
            return Ok((status, data));
        }
        Err(ApiError::bad("Twitch refused the token. Paste a new one."))
    }

    /// New access token from the refresh token; the file is rewritten. False when it cannot be done.
    async fn renew(&self, auth: &Auth) -> bool {
        if auth.refresh_token.is_empty() || auth.client_id.is_empty() {
            return false;
        }
        let (v, token_key, refresh_key) = if auth.client_id == TTG_CLIENT {
            let url = format!("{}/{}", self.ttg, enc(&auth.refresh_token));
            let Ok(r) = self.http.get(url).send().await else {
                return false;
            };
            let v = r.json::<Value>().await.unwrap_or(Value::Null);
            if v["success"] != true {
                return false;
            }
            (v, "token", "refresh")
        } else {
            let form = format!(
                "grant_type=refresh_token&refresh_token={}&client_id={}",
                enc(&auth.refresh_token),
                enc(&auth.client_id)
            );
            let Ok(r) = self
                .http
                .post(format!("{}/token", self.id))
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(form)
                .send()
                .await
            else {
                return false;
            };
            let v = r.json::<Value>().await.unwrap_or(Value::Null);
            (v, "access_token", "refresh_token")
        };
        self.store_renewed(auth, v[token_key].as_str(), v[refresh_key].as_str())
    }

    fn store_renewed(&self, auth: &Auth, token: Option<&str>, refresh: Option<&str>) -> bool {
        let Some(token) = token.filter(|t| !t.is_empty()) else {
            return false;
        };
        let mut a = auth.clone();
        a.token = token.to_string();
        if let Some(r) = refresh.filter(|r| !r.is_empty()) {
            a.refresh_token = r.to_string();
        }
        self.write_auth(&a).is_ok()
    }

    fn write_auth(&self, a: &Auth) -> std::io::Result<()> {
        write_private(&self.token_file, &serde_json::to_vec_pretty(a)?)
    }

    /// Reads title, game, live and viewers from Helix (`channels` and `streams`).
    pub async fn refresh(&self) -> Result<Channel, ApiError> {
        let auth = self.auth()?;
        let id = enc(&auth.user_id);
        let (st, ch) = self
            .helix(
                reqwest::Method::GET,
                &format!("/channels?broadcaster_id={id}"),
                None,
            )
            .await?;
        if !st.is_success() {
            return Err(ApiError::bad(format!("Twitch said no ({}).", st.as_u16())));
        }
        let (_, stream) = self
            .helix(
                reqwest::Method::GET,
                &format!("/streams?user_id={id}"),
                None,
            )
            .await?;
        // the total comes with any token; a failed read shows 0
        let followers = self
            .helix(
                reqwest::Method::GET,
                &format!("/channels/followers?broadcaster_id={id}&first=1"),
                None,
            )
            .await
            .map(|(_, f)| f["total"].as_u64().unwrap_or(0))
            .unwrap_or(0);
        let c = &ch["data"][0];
        let s = &stream["data"][0];
        let channel = Channel {
            title: c["title"].as_str().unwrap_or_default().into(),
            game_id: c["game_id"].as_str().unwrap_or_default().into(),
            game_name: c["game_name"].as_str().unwrap_or_default().into(),
            live: s["type"] == "live",
            viewers: s["viewer_count"].as_u64().unwrap_or(0),
            followers,
        };
        let mut i = self.inner.lock().unwrap();
        i.channel = channel.clone();
        i.read_at = Some(Instant::now());
        Ok(channel)
    }

    fn fresh(&self) -> bool {
        self.inner
            .lock()
            .unwrap()
            .read_at
            .is_some_and(|t| t.elapsed() < STALE)
    }

    /// Seconds the user must wait before the next change (0 = go).
    fn wait_s(&self) -> u64 {
        Self::wait_in(&self.inner.lock().unwrap())
    }

    /// The page's card.
    pub async fn view_full(&self) -> Value {
        if self.view().connected && !self.fresh() {
            let _ = self.refresh().await;
        }
        let i = self.inner.lock().unwrap();
        let mut v = json!(i.channel);
        v["connected"] = json!(i.connected);
        v["login"] = json!(i.login);
        v["wait_s"] = json!(Self::wait_in(&i));
        drop(i);
        v["drafts"] = self.drafts();
        v
    }

    fn wait_in(i: &Inner) -> u64 {
        [i.blocked_until, i.last_update.map(|t| t + MIN_GAP)]
            .into_iter()
            .flatten()
            .max()
            .and_then(|t| t.checked_duration_since(Instant::now()))
            .map(|d| d.as_secs() + 1)
            .unwrap_or(0)
    }

    /// Sets category, title and tags. `auto` (the game detector) skips when Twitch already shows the game.
    pub async fn sync(
        &self,
        game: &str,
        title: &str,
        tags: &str,
        auto: bool,
    ) -> Result<Value, ApiError> {
        let (game_id, game_name) = self
            .game_of(game)
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "Unknown game."))?;
        let _one = self.op.lock().await;
        self.auth()?;
        let wait = self.wait_s();
        if wait > 0 {
            return Ok(rate_limited(wait));
        }
        if auto && !self.fresh() {
            self.refresh().await?;
        }
        if auto && self.inner.lock().unwrap().channel.game_id == game_id {
            return Ok(json!({"ok": true, "skipped": true}));
        }
        self.inner.lock().unwrap().last_update = Some(Instant::now());
        let mut body = json!({"game_id": game_id});
        let title = clean_title(title);
        if !title.is_empty() {
            body["title"] = json!(title);
        }
        let tags = tags_list(tags);
        if !tags.is_empty() {
            body["tags"] = json!(tags);
        }
        let id = enc(&self.auth()?.user_id);
        let (st, _) = self
            .helix(
                reqwest::Method::PATCH,
                &format!("/channels?broadcaster_id={id}"),
                Some(&body),
            )
            .await?;
        if st == StatusCode::TOO_MANY_REQUESTS {
            self.inner.lock().unwrap().blocked_until = Some(Instant::now() + BACK_OFF);
            return Ok(rate_limited(BACK_OFF.as_secs()));
        }
        if !st.is_success() {
            return Err(ApiError::bad(format!("Twitch said no ({}).", st.as_u16())));
        }
        let mut i = self.inner.lock().unwrap();
        i.channel.game_id = game_id;
        i.channel.game_name = game_name;
        if !title.is_empty() {
            i.channel.title = title;
        }
        Ok(json!({"ok": true}))
    }

    // ---- the token -----------------------------------------------------------------------------

    /// Checks a pasted token with Twitch and saves it; returns the login.
    pub async fn connect(&self, pasted: &str) -> Result<String, ApiError> {
        let token = pasted.trim().trim_start_matches("oauth:").trim();
        if token.is_empty() {
            return Err(ApiError::bad("Paste the Twitch token first."));
        }
        let _one = self.op.lock().await;
        let res = self
            .http
            .get(format!("{}/validate", self.id))
            .header("Authorization", format!("OAuth {token}"))
            .send()
            .await
            .map_err(|_| ApiError::bad("Twitch did not answer."))?;
        if !res.status().is_success() {
            return Err(ApiError::bad("Twitch did not accept that token."));
        }
        let v = res.json::<Value>().await.unwrap_or(Value::Null);
        let text = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let mut auth = Auth {
            token: token.to_string(),
            client_id: text("client_id"),
            user_id: text("user_id"),
            login: text("login"),
            ..Default::default()
        };
        if auth.client_id.is_empty() || auth.user_id.is_empty() {
            return Err(ApiError::bad("Twitch did not accept that token."));
        }
        // the refresh token of the same app stays valid
        if let Some(old) = read_auth(&self.token_file).filter(|o| o.client_id == auth.client_id) {
            auth.refresh_token = old.refresh_token;
        }
        self.write_auth(&auth)
            .map_err(|e| ApiError::bad(format!("Cannot save the token: {e}")))?;
        let mut i = self.inner.lock().unwrap();
        i.connected = true;
        i.login = auth.login.clone();
        i.read_at = None;
        Ok(auth.login)
    }

    pub fn disconnect(&self) {
        let _ = std::fs::remove_file(&self.token_file);
        let mut i = self.inner.lock().unwrap();
        *i = Inner::default();
    }
}

fn rate_limited(wait: u64) -> Value {
    json!({"rate_limited": true, "wait_s": wait})
}

/// What the user changed or added; empty fields fall back to the configured setup. `game_id` is set only on setups the user added.
#[derive(Debug, Serialize, Deserialize, Default)]
struct Draft {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    name: String,
    title: String,
    tags: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    game_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    game_name: String,
}

pub enum DraftChange {
    Reset,
    Set {
        title: String,
        tags: String,
        name: Option<String>,
    },
    /// A new setup named `name`, with the game, title and tags of setup `from`.
    Add {
        name: String,
        from: String,
    },
}

/// A setup's name: one line, 1 to 40 characters.
fn clean_name(n: &str) -> Result<String, ApiError> {
    let n = n.split_whitespace().collect::<Vec<_>>().join(" ");
    if n.is_empty() || n.chars().count() > 40 {
        return Err(ApiError::bad("Give the setup a name of up to 40 letters."));
    }
    Ok(n)
}

/// Twitch allows 140 characters.
fn clean_title(t: &str) -> String {
    t.trim().chars().take(140).collect()
}

/// Comma separated tags, at most 10 (Twitch's limit).
pub fn tags_list(tags: &str) -> Vec<String> {
    tags.split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .take(10)
        .map(str::to_string)
        .collect()
}

/// Every 5 s while Art Lab owns the loops: keeps viewers and the live flag fresh.
pub async fn round(live: &LiveState) {
    if live.twitch.view().connected && !live.twitch.fresh() {
        let _ = live.twitch.refresh().await;
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_default_setup_has_tags_twitch_accepts() {
        for (key, p) in &crate::config::LiveConfig::default().setups {
            let tags: Vec<&str> = p.tags.split(',').map(str::trim).collect();
            assert!(tags.len() <= 10, "{key}: more than 10 tags");
            for t in tags {
                assert!(
                    !t.is_empty()
                        && t.chars().count() <= 25
                        && t.chars().all(char::is_alphanumeric),
                    "{key}: bad tag {t:?}"
                );
            }
            assert!(
                !p.game_id.is_empty() && p.title.chars().count() <= 140,
                "{key}"
            );
        }
    }
}
