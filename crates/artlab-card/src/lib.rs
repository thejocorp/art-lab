//! The card keeper: one owner for the graphics card that Art Lab, a live
//! app, the Heretic gate, agents and the games all share.
//!
//! * `model`: holders, classes, policy, the lease/queue state (its JSON is the
//!   file protocol, see docs/CARD-KEEPER.md)
//! * `decide`: the rules, pure functions
//! * `store`, `signal`: the I/O behind traits (flock'd state file, game markers)
//! * `keeper`: acquire / renew / release / status
//!
//! The keeper only decides and records. Starting and stopping engines stays
//! with the holders (`artlab_core::lease` for Art Lab).

pub mod decide;
pub mod keeper;
pub mod model;
pub mod signal;
pub mod store;

pub use decide::{Decision, RefuseReason, Signals, WaitReason};
pub use keeper::{Keeper, Outcome, ReleaseOutcome, RenewOutcome, Status};
pub use model::{
    Class, Config, Holder, JobSize, Lease, Loaded, Policy, Request, Spend, State, StopReason,
    Waiter,
};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("card file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("card state is not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("card.lock is busy (another process keeps it)")]
    LockTimeout,
    #[error("card.json has version {0}; this build understands 1")]
    UnsupportedVersion(u32),
}

pub type Result<T> = std::result::Result<T, Error>;
