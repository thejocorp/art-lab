//! Workflow templates: ComfyUI API-format graphs with `{{placeholders}}`.
//!
//! A template is a JSON object. One extra top-level key `_artlab` describes it
//! and is removed before the graph goes to the engine:
//!
//! ```json
//! "_artlab": {
//!   "name": "klein-multiref",
//!   "model": "flux-2-klein-4b-fp8.safetensors",
//!   "defaults": { "steps": 4, "cfg": 1.0 },
//!   "refs": { "prefix": "ref", "max": 4,
//!             "rewire": [["guider", "positive", "ref{n}_pos", 0]] }
//! }
//! ```
//!
//! Filling walks the JSON tree. A string value that is exactly `{{key}}` becomes
//! the parameter's JSON value (number stays number). A string that contains
//! `{{key}}` among other text gets the parameter's text spliced in as a string
//! value. User text is never pasted into raw JSON source.
//!
//! Reference pictures: nodes whose key starts with `ref<i>_` form one slot.
//! Slots above the number of given references are removed and the `rewire`
//! inputs are pointed at the last used slot.

use serde_json::{Map, Value};
use std::collections::BTreeSet;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum TemplateError {
    #[error("the template is not a JSON object")]
    NotAnObject,
    #[error("missing parameter: {0}")]
    MissingParam(String),
    #[error("this template takes 1 to {max} reference pictures, got {got}")]
    RefCount { max: usize, got: usize },
    #[error("the template's _artlab block is broken: {0}")]
    Meta(String),
}

/// What the `_artlab` block says about a template.
#[derive(Debug, Clone, PartialEq)]
pub struct TemplateInfo {
    pub name: String,
    pub model: String,
    pub defaults: Map<String, Value>,
    pub max_refs: usize,
}

pub fn info(template: &Value) -> Result<TemplateInfo, TemplateError> {
    let obj = template.as_object().ok_or(TemplateError::NotAnObject)?;
    let meta = obj
        .get("_artlab")
        .and_then(Value::as_object)
        .ok_or_else(|| TemplateError::Meta("no _artlab object".into()))?;
    let name = meta
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| TemplateError::Meta("no name".into()))?
        .to_string();
    let model = meta
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let defaults = meta
        .get("defaults")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let max_refs = meta
        .get("refs")
        .and_then(|r| r.get("max"))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    Ok(TemplateInfo {
        name,
        model,
        defaults,
        max_refs,
    })
}

/// Fill a template with parameters. `refs` (array of engine file names) is
/// only read for templates with a `refs` block.
pub fn fill(template: &Value, params: &Map<String, Value>) -> Result<Value, TemplateError> {
    let mut graph = template
        .as_object()
        .ok_or(TemplateError::NotAnObject)?
        .clone();
    let meta = graph
        .remove("_artlab")
        .and_then(|m| m.as_object().cloned())
        .unwrap_or_default();

    // defaults, then the given params on top
    let mut p: Map<String, Value> = meta
        .get("defaults")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (k, v) in params {
        p.insert(k.clone(), v.clone());
    }

    if let Some(refs_meta) = meta.get("refs").and_then(Value::as_object) {
        let prefix = refs_meta
            .get("prefix")
            .and_then(Value::as_str)
            .unwrap_or("ref")
            .to_string();
        let max = refs_meta.get("max").and_then(Value::as_u64).unwrap_or(1) as usize;
        let refs: Vec<String> = p
            .get("refs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let n = refs.len();
        if n == 0 || n > max {
            return Err(TemplateError::RefCount { max, got: n });
        }
        for (i, r) in refs.iter().enumerate() {
            p.insert(format!("{prefix}{}", i + 1), Value::String(r.clone()));
        }
        // drop the unused slots
        let unused: Vec<String> = graph
            .keys()
            .filter(|k| (n + 1..=max).any(|i| k.starts_with(&format!("{prefix}{i}_"))))
            .cloned()
            .collect();
        for k in unused {
            graph.remove(&k);
        }
        // point the chain ends at the last used slot
        if let Some(rewire) = refs_meta.get("rewire").and_then(Value::as_array) {
            for r in rewire {
                let arr = r
                    .as_array()
                    .ok_or_else(|| TemplateError::Meta("rewire entry".into()))?;
                let (node, input, pattern, slot) = match arr.as_slice() {
                    [Value::String(a), Value::String(b), Value::String(c), Value::Number(s)] => {
                        (a, b, c, s.as_u64().unwrap_or(0))
                    }
                    _ => return Err(TemplateError::Meta("rewire entry shape".into())),
                };
                let target = pattern.replace("{n}", &n.to_string());
                let inputs = graph
                    .get_mut(node)
                    .and_then(|v| v.get_mut("inputs"))
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| TemplateError::Meta(format!("rewire node {node}")))?;
                inputs.insert(
                    input.clone(),
                    Value::Array(vec![Value::String(target), Value::from(slot)]),
                );
            }
        }
    }

    let mut missing = BTreeSet::new();
    let mut out = Value::Object(graph);
    walk(&mut out, &p, &mut missing);
    if let Some(m) = missing.into_iter().next() {
        return Err(TemplateError::MissingParam(m));
    }
    Ok(out)
}

fn walk(v: &mut Value, p: &Map<String, Value>, missing: &mut BTreeSet<String>) {
    match v {
        Value::String(s) => {
            if let Some(key) = whole_placeholder(s) {
                match p.get(key) {
                    Some(val) => *v = val.clone(),
                    None => {
                        missing.insert(key.to_string());
                    }
                }
            } else if s.contains("{{") {
                let mut out = String::with_capacity(s.len());
                let mut rest = s.as_str();
                while let Some(start) = rest.find("{{") {
                    out.push_str(&rest[..start]);
                    let after = &rest[start + 2..];
                    match after.find("}}") {
                        Some(end) => {
                            let key = after[..end].trim();
                            match p.get(key) {
                                Some(val) => out.push_str(&as_text(val)),
                                None => {
                                    missing.insert(key.to_string());
                                }
                            }
                            rest = &after[end + 2..];
                        }
                        None => {
                            out.push_str(rest);
                            rest = "";
                        }
                    }
                }
                out.push_str(rest);
                *s = out;
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| walk(x, p, missing)),
        Value::Object(o) => o.values_mut().for_each(|x| walk(x, p, missing)),
        _ => {}
    }
}

fn whole_placeholder(s: &str) -> Option<&str> {
    let t = s.trim();
    let inner = t.strip_prefix("{{")?.strip_suffix("}}")?.trim();
    if inner.is_empty() || inner.contains("{{") || inner.contains("}}") {
        return None;
    }
    Some(inner)
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tpl() -> Value {
        json!({
            "_artlab": {
                "name": "t", "model": "m.safetensors",
                "defaults": {"steps": 4, "cfg": 1.0, "filename_prefix": "artlab"},
                "refs": {"prefix": "ref", "max": 3,
                         "rewire": [["guider", "positive", "ref{n}_pos", 0],
                                    ["guider", "negative", "ref{n}_neg", 0]]}
            },
            "text": {"class_type": "CLIPTextEncode", "inputs": {"text": "{{prompt}}", "clip": ["clip", 0]}},
            "noise": {"class_type": "RandomNoise", "inputs": {"noise_seed": "{{seed}}"}},
            "sched": {"class_type": "Flux2Scheduler", "inputs": {"steps": "{{steps}}", "width": "{{width}}", "height": "{{height}}"}},
            "guider": {"class_type": "CFGGuider", "inputs": {"cfg": "{{cfg}}", "positive": ["ref3_pos", 0], "negative": ["ref3_neg", 0]}},
            "save": {"class_type": "SaveImage", "inputs": {"filename_prefix": "{{filename_prefix}}-{{seed}}"}},
            "ref1_load": {"class_type": "LoadImage", "inputs": {"image": "{{ref1}}"}},
            "ref1_pos": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["text", 0]}},
            "ref1_neg": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["zero", 0]}},
            "ref2_load": {"class_type": "LoadImage", "inputs": {"image": "{{ref2}}"}},
            "ref2_pos": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["ref1_pos", 0]}},
            "ref2_neg": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["ref1_neg", 0]}},
            "ref3_load": {"class_type": "LoadImage", "inputs": {"image": "{{ref3}}"}},
            "ref3_pos": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["ref2_pos", 0]}},
            "ref3_neg": {"class_type": "ReferenceLatent", "inputs": {"conditioning": ["ref2_neg", 0]}}
        })
    }

    fn params(refs: &[&str]) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert(
            "prompt".into(),
            json!("a \"quoted\" prompt, {{not a key}} \\ done"),
        );
        m.insert("seed".into(), json!(1234567890123u64));
        m.insert("width".into(), json!(1024));
        m.insert("height".into(), json!(1024));
        m.insert("refs".into(), json!(refs));
        m
    }

    #[test]
    fn info_reads_meta() {
        let i = info(&tpl()).unwrap();
        assert_eq!(i.name, "t");
        assert_eq!(i.model, "m.safetensors");
        assert_eq!(i.max_refs, 3);
        assert_eq!(i.defaults["steps"], json!(4));
    }

    #[test]
    fn fills_typed_values_and_text() {
        let out = fill(&tpl(), &params(&["a.png", "b.png"])).unwrap();
        assert!(out.get("_artlab").is_none());
        assert_eq!(
            out["noise"]["inputs"]["noise_seed"],
            json!(1234567890123u64)
        );
        assert_eq!(out["sched"]["inputs"]["steps"], json!(4));
        assert_eq!(out["guider"]["inputs"]["cfg"], json!(1.0));
        assert_eq!(
            out["text"]["inputs"]["text"],
            json!("a \"quoted\" prompt, {{not a key}} \\ done")
        );
        assert_eq!(
            out["save"]["inputs"]["filename_prefix"],
            json!("artlab-1234567890123")
        );
    }

    #[test]
    fn user_text_is_not_spliced_into_raw_json() {
        // a prompt that looks like JSON must survive as one string value
        let mut p = params(&["a.png"]);
        p.insert(
            "prompt".into(),
            json!("\"}, \"evil\": {\"class_type\": \"X"),
        );
        let out = fill(&tpl(), &p).unwrap();
        assert!(out.get("evil").is_none());
        assert_eq!(
            out["text"]["inputs"]["text"].as_str().unwrap(),
            "\"}, \"evil\": {\"class_type\": \"X"
        );
    }

    #[test]
    fn prunes_unused_ref_slots_and_rewires() {
        let out = fill(&tpl(), &params(&["a.png", "b.png"])).unwrap();
        assert!(out.get("ref3_load").is_none());
        assert!(out.get("ref3_pos").is_none());
        assert!(out.get("ref3_neg").is_none());
        assert_eq!(out["ref1_load"]["inputs"]["image"], json!("a.png"));
        assert_eq!(out["ref2_load"]["inputs"]["image"], json!("b.png"));
        assert_eq!(out["guider"]["inputs"]["positive"], json!(["ref2_pos", 0]));
        assert_eq!(out["guider"]["inputs"]["negative"], json!(["ref2_neg", 0]));
        // no placeholder left anywhere (the prompt text keeps its own braces)
        let mut rest = out.clone();
        rest.as_object_mut().unwrap().remove("text");
        assert!(!rest.to_string().contains("{{"));

        let one = fill(&tpl(), &params(&["only.png"])).unwrap();
        assert!(one.get("ref2_load").is_none());
        assert_eq!(one["guider"]["inputs"]["positive"], json!(["ref1_pos", 0]));

        let three = fill(&tpl(), &params(&["1", "2", "3"])).unwrap();
        assert_eq!(three["ref3_load"]["inputs"]["image"], json!("3"));
        assert_eq!(
            three["guider"]["inputs"]["positive"],
            json!(["ref3_pos", 0])
        );
    }

    #[test]
    fn ref_count_is_checked() {
        assert_eq!(
            fill(&tpl(), &params(&[])),
            Err(TemplateError::RefCount { max: 3, got: 0 })
        );
        assert_eq!(
            fill(&tpl(), &params(&["1", "2", "3", "4"])),
            Err(TemplateError::RefCount { max: 3, got: 4 })
        );
    }

    #[test]
    fn missing_param_is_an_error() {
        let mut p = params(&["a.png"]);
        p.remove("prompt");
        assert_eq!(
            fill(&tpl(), &p),
            Err(TemplateError::MissingParam("prompt".into()))
        );
    }

    #[test]
    fn real_templates_fill_without_leftovers() {
        let klein: Value =
            serde_json::from_str(include_str!("../../../workflows/klein-multiref.json")).unwrap();
        let sdxl: Value =
            serde_json::from_str(include_str!("../../../workflows/sdxl-text2img.json")).unwrap();
        assert_eq!(info(&klein).unwrap().max_refs, 4);
        assert_eq!(info(&sdxl).unwrap().max_refs, 0);
        let mut p = Map::new();
        p.insert("prompt".into(), json!("a face"));
        p.insert("seed".into(), json!(5));
        p.insert("refs".into(), json!(["a.png", "b.png"]));
        let out = fill(&klein, &p).unwrap();
        assert!(!out.to_string().contains("{{"));
        assert_eq!(out["guider"]["inputs"]["positive"], json!(["ref2_pos", 0]));
        assert_eq!(
            out["ref2_pos"]["inputs"]["conditioning"],
            json!(["ref1_pos", 0])
        );
        assert_eq!(
            out["ref1_pos"]["inputs"]["conditioning"],
            json!(["text", 0])
        );
        assert_eq!(
            out["ref1_neg"]["inputs"]["conditioning"],
            json!(["zero", 0])
        );
        assert_eq!(out["sigmas"]["inputs"]["steps"], json!(4));
        assert_eq!(out["ref1_scale"]["inputs"]["megapixels"], json!(1.0));
        assert!(out.get("ref3_load").is_none() && out.get("ref4_neg").is_none());
        // every link points at a node that still exists
        for (k, node) in out.as_object().unwrap() {
            for (_, inp) in node["inputs"].as_object().unwrap() {
                if let Some(a) = inp.as_array() {
                    let target = a[0].as_str().unwrap();
                    assert!(out.get(target).is_some(), "{k} points at missing {target}");
                }
            }
        }
        let out = fill(&sdxl, &p).unwrap();
        assert!(!out.to_string().contains("{{"));
        assert_eq!(out["sampler"]["inputs"]["steps"], json!(25));
        assert_eq!(out["sampler"]["inputs"]["seed"], json!(5));
    }

    #[test]
    fn template_without_refs_block() {
        let t = json!({
            "_artlab": {"name": "plain", "model": "x", "defaults": {"steps": 25}},
            "k": {"class_type": "KSampler", "inputs": {"seed": "{{seed}}", "steps": "{{steps}}"}}
        });
        let mut p = Map::new();
        p.insert("seed".into(), json!(7));
        let out = fill(&t, &p).unwrap();
        assert_eq!(out["k"]["inputs"]["seed"], json!(7));
        assert_eq!(out["k"]["inputs"]["steps"], json!(25));
        assert_eq!(fill(&json!([1, 2]), &p), Err(TemplateError::NotAnObject));
    }
}
