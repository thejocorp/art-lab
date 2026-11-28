//! The job kinds registry: which kinds of job exist is data, not code.
//!
//! The server reads `jobkinds.toml` at start (see `jobkinds.builtin.toml` in this
//! crate for the format and the six kinds Art Lab started with). Every job
//! carries its kind as a plain string ([`crate::JobKind`]); the registry says
//! what that string means: who may take it, whether it needs the card, which
//! parameters it takes, what its results look like.

use crate::engines::CardEngine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// The six kinds that were a fixed Rust enum before M3; the DB has these strings.
pub const BUILTIN_TOML: &str = include_str!("../jobkinds.builtin.toml");

pub const FACE_CLOSEUP: &str = "face_closeup";
pub const TEXT2IMG: &str = "text2img";
pub const BODY_VIEW: &str = "body_view";
pub const POSE: &str = "pose";
pub const UPSCALE: &str = "upscale";
pub const REMOVE_BG: &str = "remove_bg";

/// Worker classes the server itself serves with its built-in worker.
pub const CLASS_COMFYUI: &str = "comfyui";
pub const CLASS_TOOLS: &str = "tools";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamType {
    String,
    Int,
    Float,
    Bool,
    List,
    Object,
    /// One asset id; the server hands the worker the file.
    Asset,
    /// A list of asset ids; the server hands the worker the files.
    Assets,
}

impl ParamType {
    fn accepts(self, v: &Value) -> bool {
        match self {
            ParamType::String => v.is_string(),
            ParamType::Int => v.is_i64() || v.is_u64(),
            ParamType::Float => v.is_number(),
            ParamType::Bool => v.is_boolean(),
            ParamType::List => v.is_array(),
            ParamType::Object => v.is_object(),
            ParamType::Asset => v.as_str().is_some_and(|s| !s.is_empty()),
            ParamType::Assets => v
                .as_array()
                .is_some_and(|a| a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty()))),
        }
    }

    fn name(self) -> &'static str {
        match self {
            ParamType::String => "a string",
            ParamType::Int => "a whole number",
            ParamType::Float => "a number",
            ParamType::Bool => "true or false",
            ParamType::List => "a list",
            ParamType::Object => "an object",
            ParamType::Asset => "an asset id",
            ParamType::Assets => "a list of asset ids",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParamDef {
    #[serde(rename = "type")]
    pub kind: ParamType,
    #[serde(default)]
    pub required: bool,
}

/// One job kind, as read from the TOML file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobKindDef {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub needs_card: bool,
    /// The engine that must hold the card for this kind: "comfyui" or
    /// "voicelab". Left out it is "comfyui" when `needs_card` is true (filled
    /// in when the file is read); refused when `needs_card` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<CardEngine>,
    pub worker_class: String,
    #[serde(default)]
    pub params: BTreeMap<String, ParamDef>,
    #[serde(default = "default_outputs")]
    pub outputs: Vec<String>,
    #[serde(default = "default_max_runtime")]
    pub max_runtime_secs: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_cap_mb: Option<i64>,
    /// Video memory in GB the job holds on the card; the card keeper's policy
    /// `small_only` compares it with its limit. Left out: the whole card
    /// ([`WHOLE_CARD_GB`]). Refused when `needs_card` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_gb: Option<f32>,
    #[serde(default)]
    pub derived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence: Option<String>,
}

/// The card size in GB; a kind without `vram_gb` is taken to need all of it.
pub const WHOLE_CARD_GB: f32 = 24.0;

fn default_outputs() -> Vec<String> {
    vec!["image/*".into()]
}

fn default_max_runtime() -> i64 {
    1800
}

impl JobKindDef {
    /// True when a result file of this media type is allowed ("image/*" matches "image/png").
    pub fn accepts_output(&self, mime: &str) -> bool {
        self.outputs.iter().any(|pat| {
            pat == "*/*"
                || pat == mime
                || pat
                    .strip_suffix("/*")
                    .is_some_and(|top| mime.split('/').next() == Some(top))
        })
    }

    /// The parameter names that hold asset ids (the worker gets those files).
    pub fn asset_params(&self) -> Vec<(&str, ParamType)> {
        self.params
            .iter()
            .filter(|(_, d)| matches!(d.kind, ParamType::Asset | ParamType::Assets))
            .map(|(n, d)| (n.as_str(), d.kind))
            .collect()
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum KindsError {
    #[error("the job kinds file is not valid TOML: {0}")]
    Parse(String),
    #[error("job kind {0}: {1}")]
    Invalid(String, String),
    #[error("Unknown job kind '{id}'. Known kinds: {known}.")]
    Unknown { id: String, known: String },
    #[error("job kind {kind}: parameter '{param}' {problem}")]
    Param {
        kind: String,
        param: String,
        problem: String,
    },
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct KindsFile {
    #[serde(default, rename = "kind")]
    kinds: Vec<JobKindDef>,
}

/// All known job kinds, in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct JobKinds {
    kinds: Vec<JobKindDef>,
}

impl Default for JobKinds {
    fn default() -> Self {
        Self::builtin()
    }
}

impl JobKinds {
    /// The six kinds Art Lab started with.
    pub fn builtin() -> Self {
        Self::from_toml(BUILTIN_TOML).expect("the built-in job kinds file is valid")
    }

    /// Parses and checks a kinds file.
    pub fn from_toml(text: &str) -> Result<Self, KindsError> {
        let mut file: KindsFile =
            toml::from_str(text).map_err(|e| KindsError::Parse(e.to_string()))?;
        if file.kinds.is_empty() {
            return Err(KindsError::Parse("the file lists no [[kind]]".into()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for k in &mut file.kinds {
            let bad = |why: &str| KindsError::Invalid(k.id.clone(), why.to_string());
            if k.id.is_empty()
                || !k
                    .id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
            {
                return Err(bad(
                    "the id must be lowercase letters, digits, _ or - (and not empty)",
                ));
            }
            if !seen.insert(k.id.clone()) {
                return Err(bad("this id is listed twice"));
            }
            if k.label.trim().is_empty() {
                return Err(bad("the label is empty"));
            }
            if k.worker_class.trim().is_empty() {
                return Err(bad("worker_class is empty"));
            }
            match (k.needs_card, k.engine) {
                (true, None) => k.engine = Some(CardEngine::Comfyui),
                (false, Some(_)) => {
                    return Err(bad(
                        "engine is set but needs_card is false; only a job that needs the card has an engine",
                    ))
                }
                _ => {}
            }
            match k.vram_gb {
                Some(_) if !k.needs_card => {
                    return Err(bad(
                        "vram_gb is set but needs_card is false; only a job that needs the card has a video memory size",
                    ))
                }
                Some(v) if !(v > 0.0 && v <= WHOLE_CARD_GB) => {
                    return Err(bad("vram_gb must be above 0 and at most 24 (the whole card)"))
                }
                _ => {}
            }
            if k.max_runtime_secs <= 0 {
                return Err(bad("max_runtime_secs must be above 0"));
            }
            if k.memory_cap_mb.is_some_and(|m| m <= 0) {
                return Err(bad("memory_cap_mb must be above 0"));
            }
            if k.outputs.is_empty() || k.outputs.iter().any(|o| !o.contains('/')) {
                return Err(bad(
                    "outputs must list media types such as \"image/*\" or \"audio/wav\"",
                ));
            }
        }
        Ok(Self { kinds: file.kinds })
    }

    /// The kinds as a TOML file (the format the server reads).
    pub fn to_toml(&self) -> String {
        let file = KindsFile {
            kinds: self.kinds.clone(),
        };
        toml::to_string_pretty(&file).unwrap_or_default()
    }

    pub fn all(&self) -> &[JobKindDef] {
        &self.kinds
    }

    pub fn get(&self, id: &str) -> Option<&JobKindDef> {
        self.kinds.iter().find(|k| k.id == id)
    }

    /// The kind, or a clear error naming the known kinds.
    pub fn require(&self, id: &str) -> Result<&JobKindDef, KindsError> {
        self.get(id).ok_or_else(|| KindsError::Unknown {
            id: id.to_string(),
            known: self
                .kinds
                .iter()
                .map(|k| k.id.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        })
    }

    /// The engine a job of this kind needs on the card; `None` for a kind that
    /// does not need the card (or an unknown kind).
    pub fn engine_of(&self, id: &str) -> Option<CardEngine> {
        self.get(id).filter(|k| k.needs_card).and_then(|k| k.engine)
    }

    /// Video memory a job of this kind holds on the card: its `vram_gb`, or the
    /// whole card when the kinds file does not say (or the kind is unknown).
    pub fn vram_gb_of(&self, id: &str) -> f32 {
        self.get(id)
            .and_then(|k| k.vram_gb)
            .unwrap_or(WHOLE_CARD_GB)
    }

    /// The kinds a worker with these classes may take.
    pub fn for_classes<'a>(&'a self, classes: &[String]) -> Vec<&'a JobKindDef> {
        self.kinds
            .iter()
            .filter(|k| classes.iter().any(|c| c == &k.worker_class))
            .collect()
    }

    /// Checks job parameters against the kind's schema. `null` counts as absent;
    /// parameters the schema does not name are allowed.
    pub fn check_params<'a>(
        &'a self,
        kind: &str,
        params: &Value,
    ) -> Result<&'a JobKindDef, KindsError> {
        let def = self.require(kind)?;
        let obj = params.as_object().ok_or_else(|| KindsError::Param {
            kind: kind.to_string(),
            param: "*".into(),
            problem: "the parameters must be a JSON object".into(),
        })?;
        for (name, p) in &def.params {
            let problem = |text: String| KindsError::Param {
                kind: kind.to_string(),
                param: name.clone(),
                problem: text,
            };
            match obj.get(name) {
                None | Some(Value::Null) => {
                    if p.required {
                        return Err(problem("is required".into()));
                    }
                }
                Some(v) => {
                    if !p.kind.accepts(v) {
                        return Err(problem(format!("must be {}", p.kind.name())));
                    }
                    if p.required
                        && p.kind == ParamType::Assets
                        && v.as_array().is_some_and(Vec::is_empty)
                    {
                        return Err(problem("needs at least one asset".into()));
                    }
                    if p.required
                        && p.kind == ParamType::String
                        && v.as_str().is_some_and(str::is_empty)
                    {
                        return Err(problem("is required".into()));
                    }
                }
            }
        }
        Ok(def)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builtin_is_todays_six_kinds() {
        let k = JobKinds::builtin();
        let ids: Vec<&str> = k.all().iter().map(|k| k.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![FACE_CLOSEUP, TEXT2IMG, BODY_VIEW, POSE, UPSCALE, REMOVE_BG]
        );
        for id in &ids {
            let d = k.get(id).unwrap();
            assert_eq!(d.needs_card, *id != REMOVE_BG, "{id}");
            assert_eq!(
                d.worker_class,
                if *id == REMOVE_BG {
                    CLASS_TOOLS
                } else {
                    CLASS_COMFYUI
                }
            );
            assert_eq!(d.derived, matches!(*id, UPSCALE | REMOVE_BG));
            assert!(d.accepts_output("image/png"));
            assert!(!d.accepts_output("audio/wav"));
            assert!(d
                .licence
                .as_deref()
                .is_some_and(|l| l.contains("private use")));
        }
        assert_eq!(k.get(FACE_CLOSEUP).unwrap().label, "Face close-up");
        assert_eq!(k.get(TEXT2IMG).unwrap().label, "Picture from words");
        assert_eq!(k.get(BODY_VIEW).unwrap().label, "Body sheet view");
        assert_eq!(k.get(POSE).unwrap().label, "Pose");
        assert_eq!(k.get(UPSCALE).unwrap().label, "Make bigger");
        assert_eq!(k.get(REMOVE_BG).unwrap().label, "Remove background");
        assert!(k
            .get(REMOVE_BG)
            .unwrap()
            .licence
            .as_deref()
            .unwrap()
            .contains("rembg"));
        assert!(k
            .get(UPSCALE)
            .unwrap()
            .licence
            .as_deref()
            .unwrap()
            .contains("upscale"));
        assert_eq!(JobKinds::default(), k);
    }

    #[test]
    fn toml_round_trip_and_lookups() {
        let k = JobKinds::builtin();
        let again = JobKinds::from_toml(&k.to_toml()).unwrap();
        assert_eq!(again, k);
        assert!(k.get("song").is_none());
        let e = k.require("song").unwrap_err();
        assert_eq!(
            e.to_string(),
            "Unknown job kind 'song'. Known kinds: face_closeup, text2img, body_view, pose, upscale, remove_bg."
        );
        let comfy = k.for_classes(&["comfyui".to_string()]);
        assert_eq!(comfy.len(), 5);
        assert_eq!(k.for_classes(&["tools".to_string()])[0].id, REMOVE_BG);
        assert!(k.for_classes(&["voice".to_string()]).is_empty());
        let refs: Vec<&str> = k
            .get(FACE_CLOSEUP)
            .unwrap()
            .asset_params()
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(refs, vec!["refs"]);
    }

    #[test]
    fn a_good_file_with_a_new_kind() {
        let text = r#"
[[kind]]
id = "song"
label = "Song"
worker_class = "music"
outputs = ["audio/*"]
max_runtime_secs = 600
memory_cap_mb = 4096
params.lyrics = { type = "string", required = true }
params.style = { type = "string" }
params.voice = { type = "asset" }
"#;
        let k = JobKinds::from_toml(text).unwrap();
        let d = k.get("song").unwrap();
        assert!(!d.needs_card);
        assert!(!d.derived);
        assert!(d.accepts_output("audio/wav"));
        assert!(!d.accepts_output("image/png"));
        assert_eq!(d.memory_cap_mb, Some(4096));
        assert_eq!(d.licence, None);
        assert!(
            k.get(TEXT2IMG).is_none(),
            "a file replaces the list, it does not add to it"
        );
    }

    #[test]
    fn card_kinds_default_to_comfyui_and_may_name_voicelab() {
        let k = JobKinds::builtin();
        for d in k.all() {
            let want = d.needs_card.then_some(CardEngine::Comfyui);
            assert_eq!(d.engine, want, "{}", d.id);
            assert_eq!(k.engine_of(&d.id), want, "{}", d.id);
        }
        assert_eq!(k.engine_of("nope"), None);
        let text = r#"
[[kind]]
id = "speech"
label = "Speech"
needs_card = true
engine = "voicelab"
worker_class = "voice"
outputs = ["audio/*"]

[[kind]]
id = "picture"
label = "Picture"
needs_card = true
worker_class = "comfyui"
"#;
        let k = JobKinds::from_toml(text).unwrap();
        assert_eq!(k.engine_of("speech"), Some(CardEngine::Voicelab));
        assert_eq!(k.engine_of("picture"), Some(CardEngine::Comfyui));
        // the engine survives print-kinds (to_toml) and is read back
        assert!(k.to_toml().contains("engine = \"voicelab\""));
        assert_eq!(JobKinds::from_toml(&k.to_toml()).unwrap(), k);
    }

    #[test]
    fn the_voice_example_file_uses_the_voice_engine() {
        let k = JobKinds::from_toml(include_str!("../../../deploy/jobkinds.voice.toml.example"))
            .unwrap();
        for id in ["speech", "voice_convert", "sound_effect"] {
            assert_eq!(k.engine_of(id), Some(CardEngine::Voicelab), "{id}");
        }
        assert_eq!(k.engine_of(TEXT2IMG), Some(CardEngine::Comfyui));
        assert_eq!(k.engine_of(REMOVE_BG), None);
    }

    #[test]
    fn vram_gb_is_optional_and_a_missing_one_means_the_whole_card() {
        let text = r#"
[[kind]]
id = "small"
label = "Small"
needs_card = true
vram_gb = 3.5
worker_class = "m"

[[kind]]
id = "unsized"
label = "Unsized"
needs_card = true
worker_class = "m"

[[kind]]
id = "cpu"
label = "Cpu"
worker_class = "m"
"#;
        let k = JobKinds::from_toml(text).unwrap();
        assert_eq!(k.get("small").unwrap().vram_gb, Some(3.5));
        assert_eq!(k.vram_gb_of("small"), 3.5);
        assert_eq!(k.get("unsized").unwrap().vram_gb, None);
        assert_eq!(k.vram_gb_of("unsized"), WHOLE_CARD_GB);
        assert_eq!(k.vram_gb_of("cpu"), 24.0);
        assert_eq!(k.vram_gb_of("nope"), 24.0);
        // survives print-kinds; a missing one stays missing
        assert_eq!(JobKinds::from_toml(&k.to_toml()).unwrap(), k);
        assert_eq!(k.to_toml().matches("vram_gb").count(), 1);
    }

    #[test]
    fn a_bad_vram_gb_is_refused() {
        let bad = |extra: &str, card: bool| {
            JobKinds::from_toml(&format!(
                "[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nneeds_card = {card}\n{extra}"
            ))
            .unwrap_err()
            .to_string()
        };
        assert!(bad("vram_gb = 4", false).contains("vram_gb is set but needs_card is false"));
        assert!(bad("vram_gb = 0", true).contains("above 0"));
        assert!(bad("vram_gb = -2.0", true).contains("above 0"));
        assert!(bad("vram_gb = 25", true).contains("at most 24"));
        assert!(bad("vram_gb = \"big\"", true).starts_with("the job kinds file is not valid TOML"));
    }

    #[test]
    fn the_shipped_kinds_say_their_video_memory_where_the_docs_give_a_number() {
        // docs/WORKER-CONTRACT.md: ComfyUI about 14 GB, Voice Lab about 8 GB
        let voice =
            JobKinds::from_toml(include_str!("../../../deploy/jobkinds.voice.toml.example"))
                .unwrap();
        for k in [JobKinds::builtin(), voice.clone()] {
            for id in [FACE_CLOSEUP, TEXT2IMG, BODY_VIEW, POSE, UPSCALE] {
                assert_eq!(k.vram_gb_of(id), 14.0, "{id}");
            }
            assert_eq!(k.get(REMOVE_BG).unwrap().vram_gb, None);
        }
        for id in ["speech", "voice_convert", "sound_effect"] {
            assert_eq!(voice.vram_gb_of(id), 8.0, "{id}");
        }
    }

    #[test]
    fn an_engine_without_needs_card_or_an_unknown_engine_is_refused() {
        let bad = |text: &str| JobKinds::from_toml(text).unwrap_err().to_string();
        let e =
            bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nengine = \"voicelab\"");
        assert!(e.starts_with("job kind a:"), "{e}");
        assert!(e.contains("engine is set but needs_card is false"), "{e}");
        // also the default engine, spelled out, is wrong for a kind without the card
        let e = bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nneeds_card = false\nengine = \"comfyui\"");
        assert!(e.contains("needs_card is false"), "{e}");
        let e = bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nneeds_card = true\nengine = \"cpu\"");
        assert!(e.contains("comfyui") && e.contains("voicelab"), "{e}");
    }

    #[test]
    fn bad_files_are_refused_with_a_reason() {
        let bad = |text: &str| JobKinds::from_toml(text).unwrap_err().to_string();
        assert!(bad("not toml at all [[[").starts_with("the job kinds file is not valid TOML"));
        assert!(bad("").contains("no [[kind]]"));
        assert!(
            bad("[[kind]]\nid = \"Song\"\nlabel = \"S\"\nworker_class = \"m\"")
                .contains("lowercase")
        );
        assert!(
            bad("[[kind]]\nid = \"a\"\nlabel = \"\"\nworker_class = \"m\"")
                .contains("label is empty")
        );
        assert!(
            bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"\"")
                .contains("worker_class")
        );
        assert!(bad(
            "[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nmax_runtime_secs = 0"
        )
        .contains("max_runtime_secs"));
        assert!(bad(
            "[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\noutputs = [\"png\"]"
        )
        .contains("media types"));
        assert!(
            bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nsurprise = 1")
                .starts_with("the job kinds file is not valid TOML")
        );
        let twice = "[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\n[[kind]]\nid = \"a\"\nlabel = \"B\"\nworker_class = \"m\"";
        assert!(bad(twice).contains("listed twice"));
        assert!(bad("[[kind]]\nid = \"a\"\nlabel = \"A\"\nworker_class = \"m\"\nparams.x = { type = \"colour\" }")
            .starts_with("the job kinds file is not valid TOML"));
    }

    #[test]
    fn params_are_checked_against_the_schema() {
        let k = JobKinds::builtin();
        let ok = json!({"template": "klein-multiref", "prompt": "a face", "refs": ["a1"], "seed": 42, "cfg": 1.5, "negative": null, "extra": {}, "something_new": true});
        assert_eq!(k.check_params(FACE_CLOSEUP, &ok).unwrap().id, FACE_CLOSEUP);
        let text = |e: KindsError| e.to_string();
        assert_eq!(
            text(
                k.check_params(FACE_CLOSEUP, &json!({"template": "t", "prompt": "p"}))
                    .unwrap_err()
            ),
            "job kind face_closeup: parameter 'refs' is required"
        );
        assert_eq!(
            text(
                k.check_params(
                    FACE_CLOSEUP,
                    &json!({"template": "t", "prompt": "p", "refs": []})
                )
                .unwrap_err()
            ),
            "job kind face_closeup: parameter 'refs' needs at least one asset"
        );
        assert_eq!(
            text(
                k.check_params(TEXT2IMG, &json!({"template": "t", "prompt": ""}))
                    .unwrap_err()
            ),
            "job kind text2img: parameter 'prompt' is required"
        );
        assert_eq!(
            text(
                k.check_params(
                    TEXT2IMG,
                    &json!({"template": "t", "prompt": "p", "seed": "7"})
                )
                .unwrap_err()
            ),
            "job kind text2img: parameter 'seed' must be a whole number"
        );
        assert_eq!(
            text(
                k.check_params(
                    TEXT2IMG,
                    &json!({"template": "t", "prompt": "p", "refs": [1]})
                )
                .unwrap_err()
            ),
            "job kind text2img: parameter 'refs' must be a list of asset ids"
        );
        assert!(k
            .check_params(
                TEXT2IMG,
                &json!({"template": "t", "prompt": "p", "refs": []})
            )
            .is_ok());
        assert!(k.check_params(TEXT2IMG, &json!([])).is_err());
        assert!(k
            .check_params("nope", &json!({}))
            .unwrap_err()
            .to_string()
            .starts_with("Unknown job kind"));
        // remove_bg: only the picture is required
        assert!(k
            .check_params(REMOVE_BG, &json!({"refs": ["a1"], "template": ""}))
            .is_ok());
    }
}
