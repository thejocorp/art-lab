//! Adapter traits. Engines are things that hold the card: the chat model
//! (Heretic, llama.cpp), the image engine (ComfyUI) and the voice engine
//! (Voice Lab). The lifecycle of both
//! goes through one root helper (`EngineControl`) with a fixed set of verbs.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The verbs of the root helper `artlab-engine`. Nothing else is passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EngineVerb {
    HereticStatus,
    HereticStop,
    HereticStart,
    ComfyStatus,
    ComfyStart,
    ComfyStop,
    ComfyAddr,
    VoicelabStatus,
    VoicelabStart,
    VoicelabStop,
    /// Reads a PNG on stdin, writes the cut-out PNG on stdout (rembg).
    Rembg,
}

impl EngineVerb {
    pub fn as_str(self) -> &'static str {
        match self {
            EngineVerb::HereticStatus => "heretic-status",
            EngineVerb::HereticStop => "heretic-stop",
            EngineVerb::HereticStart => "heretic-start",
            EngineVerb::ComfyStatus => "comfy-status",
            EngineVerb::ComfyStart => "comfy-start",
            EngineVerb::ComfyStop => "comfy-stop",
            EngineVerb::ComfyAddr => "comfy-addr",
            EngineVerb::VoicelabStatus => "voicelab-status",
            EngineVerb::VoicelabStart => "voicelab-start",
            EngineVerb::VoicelabStop => "voicelab-stop",
            EngineVerb::Rembg => "rembg",
        }
    }
}

/// The engines a job that needs the card can run on. Only one of them holds
/// the card at a time (ComfyUI about 14 GB, Voice Lab about 8 GB).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CardEngine {
    /// ComfyUI, the image engine.
    #[default]
    Comfyui,
    /// Voice Lab, the voice engine.
    Voicelab,
}

impl CardEngine {
    pub fn as_str(self) -> &'static str {
        match self {
            CardEngine::Comfyui => "comfyui",
            CardEngine::Voicelab => "voicelab",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "comfyui" => Some(CardEngine::Comfyui),
            "voicelab" => Some(CardEngine::Voicelab),
            _ => None,
        }
    }

    /// The name used in the lines the page shows.
    pub fn plain_name(self) -> &'static str {
        match self {
            CardEngine::Comfyui => "image engine",
            CardEngine::Voicelab => "voice engine",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("engine is not reachable: {0}")]
    Unreachable(String),
    #[error("engine answered with an error: {0}")]
    Failed(String),
    #[error("engine did not become ready in time")]
    Timeout,
    #[error("{0}")]
    Other(String),
}

pub type EngineResult<T> = Result<T, EngineError>;

/// Runs one helper verb and returns its stdout (trimmed).
#[async_trait]
pub trait EngineControl: Send + Sync {
    async fn run(&self, verb: EngineVerb) -> EngineResult<String>;
    /// Runs a verb with bytes on stdin and returns its stdout bytes.
    async fn run_pipe(&self, verb: EngineVerb, stdin: Vec<u8>) -> EngineResult<Vec<u8>> {
        let _ = stdin;
        Err(EngineError::Other(format!(
            "{} is not available on this server",
            verb.as_str()
        )))
    }
}

/// What the Heretic gate (127.0.0.1:8080) says about the chat model.
/// The gate stays up while the model sleeps; only a loaded or loading model
/// holds card memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatState {
    /// Nothing answers on the gate port.
    Down,
    /// Gate up, no model loaded. A chat request wakes it (about 10 s).
    /// `held` is true while the card is lent out (`stop-ai`): requests are refused.
    Asleep { held: bool },
    /// Gate up, a model is being loaded onto the card.
    Loading,
    /// Gate up, model loaded and answering. `model` is the id when the gate says it.
    Loaded { model: Option<String> },
}

impl ChatState {
    /// True when the model uses card memory (loading counts).
    pub fn holds_card(&self) -> bool {
        matches!(self, ChatState::Loading | ChatState::Loaded { .. })
    }

    /// True when the gate answers and does not refuse requests.
    pub fn is_available(&self) -> bool {
        !matches!(self, ChatState::Down | ChatState::Asleep { held: true })
    }

    /// Short machine word for the status API.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChatState::Down => "down",
            ChatState::Asleep { .. } => "asleep",
            ChatState::Loading => "loading",
            ChatState::Loaded { .. } => "loaded",
        }
    }

    /// The sentence shown to the user.
    pub fn label(&self) -> &'static str {
        match self {
            ChatState::Down => "gate down",
            ChatState::Asleep { held: false } => {
                "gate up, model asleep (loads on first request, ~10 s)"
            }
            ChatState::Asleep { held: true } => {
                "gate up, model asleep and held (card is lent, requests are refused)"
            }
            ChatState::Loading => "gate up, model loading",
            ChatState::Loaded { .. } => "gate up, model loaded",
        }
    }
}

/// The chat model (Heretic). `stop`/`start` go through the helper.
#[async_trait]
pub trait ChatEngine: Send + Sync {
    /// True when the model holds the card (loaded or loading). A gate that
    /// is up with a sleeping model is NOT up in this sense: it holds no memory.
    async fn is_up(&self) -> bool;
    /// The full picture (gate down / asleep / loading / loaded). Engines
    /// without a gate get the default: up means loaded, down means down.
    async fn state(&self) -> ChatState {
        if self.is_up().await {
            ChatState::Loaded { model: None }
        } else {
            ChatState::Down
        }
    }
    async fn stop(&self) -> EngineResult<()>;
    /// Starts the model and waits until it answers.
    async fn start(&self) -> EngineResult<()>;
    /// What the server calls model `id`: its description, else the id. None when nothing answers.
    async fn describe(&self, id: &str) -> Option<String> {
        let _ = id;
        None
    }
}

/// A progress tick from the image engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Progress {
    /// Sampling step `step` of `total`.
    Step { step: u32, total: u32 },
    /// A node started running (e.g. loading the model).
    Node(String),
}

/// One finished picture from the image engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputImage {
    pub filename: String,
    pub bytes: Vec<u8>,
}

/// The image engine (ComfyUI).
#[async_trait]
pub trait ImageEngine: Send + Sync {
    /// True when `/system_stats` answers.
    async fn is_up(&self) -> bool;
    /// Starts the engine (through the helper) and waits until it is ready.
    async fn start(&self) -> EngineResult<()>;
    async fn stop(&self) -> EngineResult<()>;
    /// Uploads a reference picture; returns the name the engine knows it by.
    async fn upload_image(&self, name: &str, bytes: Vec<u8>) -> EngineResult<String>;
    /// Queues a filled API-format graph, follows it to the end and fetches the outputs.
    async fn run(
        &self,
        graph: Value,
        progress: &(dyn Fn(Progress) + Send + Sync),
    ) -> EngineResult<Vec<OutputImage>>;
    /// Asks the engine to drop its models from VRAM.
    async fn unload(&self) -> EngineResult<()>;
    /// Asks the engine to stop the job it is running now.
    async fn interrupt(&self) -> EngineResult<()>;
}

/// The voice engine (Voice Lab). It has no unload route: stopping it means
/// stopping its unit (`voicelab-stop`).
#[async_trait]
pub trait VoiceEngine: Send + Sync {
    /// True when `/health` answers 200.
    async fn is_up(&self) -> bool;
    /// Starts the engine (through the helper) and waits until `/health` answers.
    async fn start(&self) -> EngineResult<()>;
    /// Stops the engine (through the helper) and waits until it no longer answers.
    async fn stop(&self) -> EngineResult<()>;
}
