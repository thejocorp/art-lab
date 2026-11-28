//! Planned posts. A post waits in `schedule.json` until its time, then goes out through the same
//! code as the user's own click: X takes the text, YouTube takes a finished reel with the text as its title. A post is
//! marked "sending" in the file before it goes, so a restart never sends it twice. Times are unix seconds (UTC).

use super::{x, youtube, LiveState};
use crate::api::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A post later than this is not sent any more.
const LATE: u64 = 3600;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    X,
    Youtube,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Waiting,
    Sending,
    Posted,
    Failed,
    Missed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: u64,
    pub text: String,
    /// A reel in the finished reels folder, empty for none.
    #[serde(default)]
    pub file: String,
    pub at: u64,
    pub target: Target,
    pub state: State,
    /// The link once posted, or why it was not.
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Deserialize)]
pub struct Add {
    pub text: String,
    #[serde(default)]
    pub file: String,
    pub at: u64,
}

/// The page and the background task both change the file.
static LOCK: Mutex<()> = Mutex::new(());

fn file(live: &LiveState) -> PathBuf {
    live.state_dir.join("schedule.json")
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn load(path: &Path) -> Result<Vec<Item>, ApiError> {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(ApiError::bad(format!("Cannot read the schedule: {e}"))),
        // a damaged file is left alone: saving over it would lose every post in it
        Ok(t) => serde_json::from_str(&t).map_err(|_| {
            ApiError::bad("The schedule file is damaged, so Art Lab leaves it as it is.")
        }),
    }
}

/// Load, change and save under the lock; saves only when something changed.
fn change<T>(
    path: &Path,
    f: impl FnOnce(&mut Vec<Item>) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut posts = load(path)?;
    let before = posts.clone();
    let out = f(&mut posts)?;
    if posts != before {
        super::twitch::write_private(path, &serde_json::to_vec_pretty(&posts).unwrap_or_default())
            .map_err(|e| ApiError::bad(format!("Cannot save the schedule: {e}")))?;
    }
    Ok(out)
}

/// Marks what is due as sending and what is over an hour late as missed; returns the posts to send now.
fn take_due(posts: &mut [Item], now: u64) -> Vec<Item> {
    let mut out = vec![];
    for p in posts
        .iter_mut()
        .filter(|p| p.state == State::Waiting && p.at <= now)
    {
        if now - p.at > LATE {
            p.state = State::Missed;
            p.note = "Art Lab did not send this post because it was more than an hour late.".into();
        } else {
            p.state = State::Sending;
            out.push(p.clone());
        }
    }
    out
}

/// At start: a post still marked sending may have gone out before the stop, so it is never sent again.
fn recover(posts: &mut [Item]) {
    for p in posts.iter_mut().filter(|p| p.state == State::Sending) {
        p.state = State::Failed;
        p.note = "Art Lab stopped while it was sending this post, so it will not send it again. Check the platform to see whether the post arrived.".into();
    }
}

/// One round: send what is due, one post after the other, and keep each result. `send` is the seam the tests fill.
async fn round_with<F, Fut>(path: &Path, now: u64, send: F)
where
    F: Fn(Item) -> Fut,
    Fut: Future<Output = Result<String, ApiError>>,
{
    let due = match change(path, |posts| Ok(take_due(posts, now))) {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("schedule: {}", e.message());
            return;
        }
    };
    for p in due {
        let id = p.id;
        let result = send(p).await;
        let kept = change(path, |posts| {
            if let Some(p) = posts.iter_mut().find(|p| p.id == id) {
                (p.state, p.note) = match result {
                    Ok(link) => (State::Posted, link),
                    Err(e) => (
                        State::Failed,
                        format!("Art Lab could not post this. {}", e.message()),
                    ),
                };
            }
            Ok(())
        });
        if let Err(e) = kept {
            tracing::warn!("schedule: {}", e.message()); // the post stays "sending", so the next start marks it failed
        }
    }
}

/// The same calls as the user's Post on X and Upload as private Short.
async fn send(live: &LiveState, p: Item) -> Result<String, ApiError> {
    let v = match p.target {
        Target::X => x::post(live, x::Post { text: p.text }).await?["url"].clone(),
        Target::Youtube => youtube::upload(
            live,
            youtube::Upload {
                file: p.file,
                title: p.text,
                description: None,
            },
        )
        .await?["studio"]
            .clone(),
    };
    Ok(v.as_str().unwrap_or_default().to_string())
}

/// The background task: about once a minute.
pub async fn run(live: std::sync::Arc<LiveState>) {
    if let Err(e) = change(&file(&live), |posts| {
        recover(posts);
        Ok(())
    }) {
        tracing::warn!("schedule: {}", e.message());
    }
    loop {
        round_with(&file(&live), now(), |p| send(&live, p)).await;
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

pub fn view(live: &LiveState) -> Result<Value, ApiError> {
    Ok(
        json!({"posts": load(&file(live))?, "x": x::view(live)["keys"], "youtube": youtube::view(live)["connected"]}),
    )
}

/// Without a reel the text goes to X; with one, the reel goes to YouTube with the text as its title.
pub fn add(live: &LiveState, req: Add) -> Result<Value, ApiError> {
    if req.at.saturating_add(60) < now() {
        return Err(ApiError::bad("Pick a time that is still to come."));
    }
    let reel = req.file.trim().to_string();
    let (target, text) = if reel.is_empty() {
        (Target::X, x::checked(&req.text)?)
    } else {
        let reels = youtube::reels(live);
        let Some(r) = reels["reels"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["file"] == reel.as_str())
        else {
            return Err(ApiError::bad("That reel is not among the finished reels."));
        };
        if !r["uploaded"].is_null() {
            return Err(ApiError::bad("This reel is on YouTube already."));
        }
        (Target::Youtube, youtube::title(&req.text)?)
    };
    let text = text.to_string();
    change(&file(live), |posts| {
        let id = posts.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        posts.push(Item {
            id,
            text,
            file: reel,
            at: req.at,
            target,
            state: State::Waiting,
            note: String::new(),
        });
        Ok(())
    })?;
    view(live)
}

pub fn remove(live: &LiveState, id: u64) -> Result<Value, ApiError> {
    change(&file(live), |posts| {
        let Some(i) = posts.iter().position(|p| p.id == id) else {
            return Err(ApiError::bad("That post is not in the schedule."));
        };
        if posts[i].state != State::Waiting {
            return Err(ApiError::bad(
                "Only a post that still waits can be removed.",
            ));
        }
        posts.remove(i);
        Ok(())
    })?;
    view(live)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn must<T>(r: Result<T, ApiError>) -> T {
        r.unwrap_or_else(|e| panic!("{}", e.message()))
    }

    fn item(id: u64, at: u64) -> Item {
        Item {
            id,
            text: format!("post {id}"),
            file: String::new(),
            at,
            target: Target::X,
            state: State::Waiting,
            note: String::new(),
        }
    }

    #[test]
    fn only_what_is_due_goes_out() {
        let mut posts = vec![item(1, 1000), item(2, 1060), item(3, 2000)];
        let due = take_due(&mut posts, 1060);
        assert_eq!(due.iter().map(|p| p.id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(
            [posts[0].state, posts[1].state, posts[2].state],
            [State::Sending, State::Sending, State::Waiting]
        );
    }

    #[test]
    fn missed_after_one_hour() {
        let mut posts = vec![item(1, 1000), item(2, 1000)];
        posts[1].at = 1001;
        let due = take_due(&mut posts, 1000 + LATE + 1);
        assert_eq!(posts[0].state, State::Missed); // an hour and a second late
        assert_eq!(posts[1].state, State::Sending); // exactly an hour late still goes
        assert_eq!(due.len(), 1);
    }

    #[test]
    fn the_file_comes_back_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedule.json");
        assert_eq!(must(load(&path)), vec![]);
        let mut a = item(1, 5);
        a.file = "Reel_01_EN.mp4".into();
        a.target = Target::Youtube;
        a.state = State::Failed;
        a.note = "X said no (403).".into();
        let posts = vec![a, item(2, 9)];
        must(change(&path, |p| {
            *p = posts.clone();
            Ok(())
        }));
        assert_eq!(must(load(&path)), posts);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("\"state\": \"failed\""));
        // a damaged file is refused, not saved over
        std::fs::write(&path, "{oops").unwrap();
        assert!(change(&path, |p| {
            p.clear();
            Ok(())
        })
        .is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{oops");
    }

    #[tokio::test]
    async fn never_sent_twice() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("schedule.json");
        must(change(&path, |p| {
            *p = vec![item(1, 100), item(2, 100)];
            Ok(())
        }));
        let sent = AtomicUsize::new(0);
        let ok = |p: Item| {
            sent.fetch_add(1, SeqCst);
            async move {
                if p.id == 1 {
                    Ok("https://x.com/i/status/7".to_string())
                } else {
                    Err(ApiError::bad("X did not answer."))
                }
            }
        };
        round_with(&path, 130, ok).await;
        round_with(&path, 190, ok).await;
        assert_eq!(sent.load(SeqCst), 2);
        let posts = must(load(&path));
        assert_eq!(
            (posts[0].state, posts[0].note.as_str()),
            (State::Posted, "https://x.com/i/status/7")
        );
        assert_eq!(
            (posts[1].state, posts[1].note.as_str()),
            (
                State::Failed,
                "Art Lab could not post this. X did not answer."
            )
        );

        // a stop in the middle of sending: the post stays marked, the next start fails it and sends nothing
        must(change(&path, |p| {
            p.push(item(3, 200));
            Ok(())
        }));
        must(change(&path, |p| Ok(take_due(p, 200))));
        must(change(&path, |p| {
            recover(p);
            Ok(())
        }));
        round_with(&path, 260, ok).await;
        assert_eq!(sent.load(SeqCst), 2);
        assert_eq!(must(load(&path))[2].state, State::Failed);
    }
}
