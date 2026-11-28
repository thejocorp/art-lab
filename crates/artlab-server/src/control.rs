//! The engine helper: `sudo -n /usr/local/sbin/artlab-engine <verb>`.
//! Only the fixed verbs of `EngineVerb` are ever passed.

use artlab_core::{EngineControl, EngineError, EngineResult, EngineVerb, VoiceEngine};
use async_trait::async_trait;
use std::time::Duration;

pub struct HelperControl {
    program: String,
    args: Vec<String>,
}

impl HelperControl {
    /// `command` is e.g. "sudo -n /usr/local/sbin/artlab-engine".
    pub fn new(command: &str) -> Option<Self> {
        let mut parts = command.split_whitespace().map(str::to_string);
        let program = parts.next()?;
        if program == "none" {
            return None;
        }
        Some(Self {
            program,
            args: parts.collect(),
        })
    }
}

impl HelperControl {
    async fn run_verb(&self, verb: EngineVerb) -> EngineResult<String> {
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.args).arg(verb.as_str());
        cmd.kill_on_drop(true);
        tracing::info!("engine helper: {}", verb.as_str());
        let out = tokio::time::timeout(Duration::from_secs(300), cmd.output())
            .await
            .map_err(|_| EngineError::Timeout)?
            .map_err(|e| EngineError::Other(format!("cannot run the engine helper: {e}")))?;
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() {
            Ok(stdout)
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(EngineError::Failed(format!(
                "helper {} failed (exit {}): {}",
                verb.as_str(),
                out.status.code().unwrap_or(-1),
                if stderr.is_empty() { stdout } else { stderr }
            )))
        }
    }
}

#[async_trait]
impl EngineControl for HelperControl {
    async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
        self.run_verb(verb).await
    }

    async fn run_pipe(&self, verb: EngineVerb, stdin: Vec<u8>) -> EngineResult<Vec<u8>> {
        use tokio::io::AsyncWriteExt;
        let mut cmd = tokio::process::Command::new(&self.program);
        cmd.args(&self.args).arg(verb.as_str());
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        tracing::info!("engine helper (piped): {}", verb.as_str());
        let mut child = cmd
            .spawn()
            .map_err(|e| EngineError::Other(format!("cannot run the engine helper: {e}")))?;
        let mut input = child
            .stdin
            .take()
            .ok_or(EngineError::Other("no stdin".into()))?;
        let writer = tokio::spawn(async move {
            let r = input.write_all(&stdin).await;
            drop(input);
            r
        });
        let out = tokio::time::timeout(Duration::from_secs(600), child.wait_with_output())
            .await
            .map_err(|_| EngineError::Timeout)?
            .map_err(|e| EngineError::Other(format!("engine helper: {e}")))?;
        let _ = writer.await;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            Err(EngineError::Failed(format!(
                "helper {} failed (exit {}): {}",
                verb.as_str(),
                out.status.code().unwrap_or(-1),
                artlab_core::ellipsize(&stderr, 300)
            )))
        }
    }
}

/// No engines at all (tests, or a machine without the helper).
pub struct NoControl;

#[async_trait]
impl EngineControl for NoControl {
    async fn run(&self, verb: EngineVerb) -> EngineResult<String> {
        Err(EngineError::Other(format!(
            "no engine helper is configured (wanted {})",
            verb.as_str()
        )))
    }
}

/// No voice engine (tests that do not care about voice jobs): never up, cannot start.
pub struct NoVoice;

#[async_trait]
impl VoiceEngine for NoVoice {
    async fn is_up(&self) -> bool {
        false
    }
    async fn start(&self) -> EngineResult<()> {
        Err(EngineError::Other(
            "no voice engine is configured on this server".into(),
        ))
    }
    async fn stop(&self) -> EngineResult<()> {
        Ok(())
    }
}
