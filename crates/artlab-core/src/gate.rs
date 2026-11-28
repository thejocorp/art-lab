//! The card gate: the one question the server asks before a job that needs the
//! graphics card may be taken by a worker.
//!
//! The answer comes from the GPU lease (`lease.rs`, the server's `LeaseGate`):
//! pause Heretic, start the image engine, hold the card until the queue has
//! been idle for a while. The card keeper (crates/artlab-card) sits in front of
//! it (the server's `KeeperGate`) and says when the card belongs to someone
//! else, a game first of all; the scheduler only sees this trait.

use crate::engines::CardEngine;
use crate::job::Job;
use async_trait::async_trait;

/// What the gate says when asked to open the card for a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateAnswer {
    /// The card is ours: the job may be claimed now.
    Open,
    /// Heretic is up and nobody said yes: the job waits for the OK button.
    NeedOk,
    /// Someone else has the card right now (a game, another program). The job
    /// stays queued and shows this text; the gate is asked again next round.
    /// Not an error, and no button to press.
    Wait(String),
    /// The card could not be taken; the job fails with this text.
    Failed(String),
}

/// What the gate found during its housekeeping round.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GateTick {
    /// Nothing to do.
    #[default]
    Fine,
    /// The card must be given back now (a game started, or the keeper took the
    /// card away). No card job is claimed from here on. The scheduler puts the
    /// running card job back in line with this text and calls `close`.
    GiveBack(String),
}

#[async_trait]
pub trait CardGate: Send + Sync {
    /// The engine the open card was opened for (ComfyUI or Voice Lab), or
    /// `None` when the card is not ours right now. Card jobs of this engine
    /// may be claimed; card jobs of the other engine wait.
    async fn open_engine(&self) -> Option<CardEngine>;

    /// True when the card is ours right now (for either engine).
    async fn is_open(&self) -> bool {
        self.open_engine().await.is_some()
    }

    /// Get the card for `job`, opened for the engine its kind needs. May take a
    /// while (pausing Heretic, starting the engine); `status` gets plain-words
    /// lines for the page meanwhile. When the card is open for the other
    /// engine already, the gate switches: it stops that engine and starts the
    /// job's (the scheduler asks only when no card job of the open engine runs).
    async fn open(&self, job: &Job, status: &(dyn for<'a> Fn(&'a str) + Send + Sync))
        -> GateAnswer;

    /// Give the card back: the queue has been idle long enough, the server
    /// starts and finds the card held from before, or `tick` said so.
    async fn close(&self);

    /// Housekeeping once per scheduler round. `running_card_job` is the id of a
    /// card job that runs right now, if any (the lease stays alive for it).
    async fn tick(&self, running_card_job: Option<&str>) -> GateTick;
}
