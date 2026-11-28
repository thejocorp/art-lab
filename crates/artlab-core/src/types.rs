//! Plain data types shared by every crate.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Asset {
    pub id: String,
    pub kind: String,
    pub path: String,
    pub blake3: String,
    pub mime: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub created_at: i64,
    /// Set when the picture was removed (archived); it can come back.
    #[serde(default)]
    pub archived_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Generated,
    Uploaded,
    Derived,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Generated => "generated",
            SourceKind::Uploaded => "uploaded",
            SourceKind::Derived => "derived",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Provenance {
    pub asset_id: String,
    pub source_kind: SourceKind,
    pub engine: Option<String>,
    pub model: Option<String>,
    pub prompt: Option<String>,
    pub seed: Option<i64>,
    pub params_json: Option<String>,
    pub parent_asset_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Licence {
    pub asset_id: String,
    pub text: String,
    pub commercial_ok: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Consent {
    pub asset_id: String,
    pub subject: String,
    pub kind: String,
    pub evidence: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Character {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub notes: Option<String>,
    /// What the character looks like, in plain words; prompts are built from it.
    #[serde(default)]
    pub look: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CharacterAssetRole {
    Reference,
    Generated,
    CanonFace,
    Model3d,
}

impl CharacterAssetRole {
    pub fn as_str(self) -> &'static str {
        match self {
            CharacterAssetRole::Reference => "reference",
            CharacterAssetRole::Generated => "generated",
            CharacterAssetRole::CanonFace => "canon_face",
            CharacterAssetRole::Model3d => "model3d",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "reference" => Some(Self::Reference),
            "generated" => Some(Self::Generated),
            "canon_face" => Some(Self::CanonFace),
            "model3d" => Some(Self::Model3d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CharacterAsset {
    pub character_id: String,
    pub asset_id: String,
    pub role: CharacterAssetRole,
    /// Builder step that made it: face | body | pose.
    #[serde(default)]
    pub step: Option<String>,
    /// front | side | back | standing | walking | action | sitting.
    #[serde(default)]
    pub label: Option<String>,
    /// The step's choice for this label.
    #[serde(default)]
    pub chosen: bool,
}

impl CharacterAsset {
    pub fn new(character_id: &str, asset_id: &str, role: CharacterAssetRole) -> Self {
        Self {
            character_id: character_id.into(),
            asset_id: asset_id.into(),
            role,
            step: None,
            label: None,
            chosen: false,
        }
    }
}

/// A worker that takes jobs over HTTP. The token is shown once at creation and
/// only its hash is kept.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Worker {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing, default)]
    pub token_hash: String,
    /// The worker classes it serves ("comfyui", "tools", "voice", ...).
    pub classes: Vec<String>,
    /// How many jobs it may run at once.
    pub capacity: i64,
    pub last_seen: Option<i64>,
    pub created_at: i64,
    pub disabled: bool,
}

/// One row: who holds the card right now.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GpuLease {
    pub holder: String,
    pub job_id: Option<String>,
    pub since: i64,
    pub expires_at: i64,
    pub heretic_was_running: bool,
    /// The engine the card was opened for; rows from before M3 mean ComfyUI.
    #[serde(default)]
    pub engine: crate::CardEngine,
}

/// Turn a free-text name into a slug: lowercase ascii letters, digits and dashes.
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for c in name.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slugify("G0ter"), "g0ter");
        assert_eq!(slugify("  Hello, World! "), "hello-world");
        assert_eq!(slugify("--a--b--"), "a-b");
    }
}
