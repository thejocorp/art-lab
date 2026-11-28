//! Jobs and the job state machine.

use serde::{Deserialize, Serialize};
use std::fmt;

/// A job kind id such as `face_closeup`. What it means (card, worker class,
/// parameters) is in the kinds registry ([`crate::kinds::JobKinds`]); the id is
/// stored with the job as it is, so old rows keep their strings.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobKind(String);

impl JobKind {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for JobKind {
    fn from(s: &str) -> Self {
        Self(s.to_string())
    }
}

impl From<String> for JobKind {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl PartialEq<str> for JobKind {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for JobKind {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl fmt::Display for JobKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    WaitingOk,
    Running,
    Done,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            JobStatus::Queued => "queued",
            JobStatus::WaitingOk => "waiting_ok",
            JobStatus::Running => "running",
            JobStatus::Done => "done",
            JobStatus::Failed => "failed",
            JobStatus::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(Self::Queued),
            "waiting_ok" => Some(Self::WaitingOk),
            "running" => Some(Self::Running),
            "done" => Some(Self::Done),
            "failed" => Some(Self::Failed),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }

    pub fn is_final(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Cancelled)
    }

    /// The allowed moves. Anything else is a bug and is refused.
    pub fn can_move_to(self, next: JobStatus) -> bool {
        use JobStatus::*;
        matches!(
            (self, next),
            (Queued, WaitingOk)
                | (Queued, Running)
                | (Queued, Cancelled)
                | (Queued, Failed)
                | (WaitingOk, Queued)
                | (WaitingOk, Cancelled)
                | (Running, Done)
                | (Running, Failed)
                | (Running, Cancelled)
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub kind: JobKind,
    pub status: JobStatus,
    pub params_json: String,
    pub result_asset_ids: Vec<String>,
    pub error: Option<String>,
    pub status_line: String,
    /// The user said yes to pausing Heretic for this job.
    pub pause_ok: bool,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    /// The worker that holds the job (`builtin` for the server's own worker).
    #[serde(default)]
    pub worker_id: Option<String>,
    #[serde(default)]
    pub claimed_at: Option<i64>,
    /// A running job whose worker has not reported by this time goes back in line.
    #[serde(default)]
    pub lease_until: Option<i64>,
    /// How many times a worker took this job.
    #[serde(default)]
    pub attempts: i64,
    /// Progress 0-100 while running, when the worker reports it.
    #[serde(default)]
    pub percent: Option<i64>,
}

impl Job {
    /// A fresh queued job.
    pub fn new(id: String, kind: JobKind, params_json: String, now: i64) -> Self {
        Self {
            id,
            kind,
            status: JobStatus::Queued,
            params_json,
            result_asset_ids: vec![],
            error: None,
            status_line: "Waiting in line".into(),
            pause_ok: false,
            created_at: now,
            started_at: None,
            finished_at: None,
            worker_id: None,
            claimed_at: None,
            lease_until: None,
            attempts: 0,
            percent: None,
        }
    }
}

/// What the page hears over SSE.
// A job row is a few hundred bytes; the events channel copies it once per
// listener, which is fine, so no Box.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobEvent {
    Job(Job),
    Engines {
        heretic_up: bool,
        comfy_up: bool,
        lease_holder: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::JobStatus::*;

    #[test]
    fn allowed_moves() {
        assert!(Queued.can_move_to(WaitingOk));
        assert!(WaitingOk.can_move_to(Queued));
        assert!(Queued.can_move_to(Running));
        assert!(Running.can_move_to(Done));
        assert!(Running.can_move_to(Failed));
        assert!(WaitingOk.can_move_to(Cancelled));
    }

    #[test]
    fn refused_moves() {
        assert!(!Done.can_move_to(Running));
        assert!(!Failed.can_move_to(Queued));
        assert!(!Cancelled.can_move_to(Running));
        assert!(!WaitingOk.can_move_to(Running));
        assert!(!Running.can_move_to(Queued));
        assert!(!Queued.can_move_to(Done));
    }

    #[test]
    fn final_states() {
        assert!(Done.is_final() && Failed.is_final() && Cancelled.is_final());
        assert!(!Queued.is_final() && !WaitingOk.is_final() && !Running.is_final());
    }

    #[test]
    fn round_trip_strings() {
        for s in [Queued, WaitingOk, Running, Done, Failed, Cancelled] {
            assert_eq!(super::JobStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(super::JobStatus::parse("nope"), None);
    }

    #[test]
    fn kind_is_a_plain_string() {
        use super::{Job, JobKind};
        let k = JobKind::from("face_closeup");
        assert_eq!(k.as_str(), "face_closeup");
        assert!(k == "face_closeup");
        assert_eq!(k.to_string(), "face_closeup");
        // an old or unknown string survives a round trip through JSON untouched
        let old = JobKind::new("some_old_kind");
        let json = serde_json::to_string(&old).unwrap();
        assert_eq!(json, "\"some_old_kind\"");
        assert_eq!(serde_json::from_str::<JobKind>(&json).unwrap(), old);
        let job = Job::new("j".into(), k, "{}".into(), 5);
        let v = serde_json::to_value(&job).unwrap();
        assert_eq!(v["kind"], "face_closeup");
        assert_eq!(v["status"], "queued");
        assert_eq!(v["attempts"], 0);
        // job JSON from before M3 (no worker fields) still loads
        let mut old_json = v.clone();
        for f in [
            "worker_id",
            "claimed_at",
            "lease_until",
            "attempts",
            "percent",
        ] {
            old_json.as_object_mut().unwrap().remove(f);
        }
        assert_eq!(serde_json::from_value::<Job>(old_json).unwrap(), job);
    }
}
