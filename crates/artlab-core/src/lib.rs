//! Art Lab core: domain types, adapter traits, the job state machine, the GPU
//! lease logic and the workflow template filler. No I/O lives here except
//! through the traits, so everything is testable with fakes.

pub mod engines;
pub mod gate;
pub mod job;
pub mod kinds;
pub mod lease;
pub mod prompts;
pub mod text;
pub mod types;
pub mod workflow;

pub use engines::{
    CardEngine, ChatEngine, ChatState, EngineControl, EngineError, EngineResult, EngineVerb,
    ImageEngine, OutputImage, Progress, VoiceEngine,
};
pub use gate::{CardGate, GateAnswer, GateTick};
pub use job::{Job, JobEvent, JobKind, JobStatus};
pub use kinds::{JobKindDef, JobKinds, KindsError, ParamDef, ParamType};
pub use lease::{LeaseDecision, LeaseState};
pub use text::ellipsize;
pub use types::*;

/// Unix time in seconds.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
