//! Character library: import a folder of pictures as one character.

use crate::assets::LICENCE_OWN_REFERENCE;
use crate::state::Shared;
use anyhow::{anyhow, Result};
use artlab_core::Asset;
use artlab_core::{
    now, slugify, Character, CharacterAsset, CharacterAssetRole, Consent, Licence, Provenance,
    SourceKind,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Serialize)]
pub struct ImportReport {
    pub character: Character,
    pub added: usize,
    pub already_there: usize,
    pub skipped_files: Vec<String>,
}

/// Licence of the Meshy models (the user's account, Meshy terms).
pub const LICENCE_MESHY: &str = "Meshy output from the owner's account";

/// First look notes for the seven beings, written from their reference pictures
/// and the 3D previews. The user edits them on the character page.
pub const DEFAULT_LOOKS: [(&str, &str); 7] = [
    (
        "g0ter",
        "a fully masked armoured guard, no visible human face, a smooth dark helmet with both round eye \
         lenses glowing orange, dark blue and black plate armour with thin orange light lines, a navy \
         scarf around the neck and a short navy cape, black gloves, a broad solid build",
    ),
    (
        "pulser",
        "a tall pale elf man with long straight black hair and a black feather in it, one glowing blue eye, \
         a long black cloak made of raven feathers with gold edges, a dark fitted coat with gold \
         embroidery, a red gem brooch at the collar, a small earring, black boots",
    ),
    (
        "nexer",
        "a sleek glossy black android, no hair, no human skin, a smooth featureless face with two small \
         glowing blue eyes, fine blue circuit lines over the whole body, a round glowing blue core in the \
         chest, slim athletic build",
    ),
    (
        "codexer",
        "a young mage boy with short messy black-purple hair, violet eyes, small gold earrings, a hooded \
         dark purple robe with gold embroidery along the edges, an amethyst brooch at the throat, often \
         holding an old leather book",
    ),
    (
        "forger",
        "a fox engineer standing upright, orange-brown fur with a white muzzle and chest, big pointed ears, \
         glowing amber eyes with dark fur around them, a rusty dark leather smith's apron, dark gloves, a \
         tool pouch on the belt with a wrench, a bushy fox tail with a white tip, bare clawed feet",
    ),
    (
        "emberer",
        "a dark-skinned woman with long curly black hair, a green headband, a long silver-white coat with \
         green trim and a green cross, a dark green shirt and silver-white trousers, green cross earrings, \
         a calm healer's face",
    ),
    (
        "sprouter",
        "a slender plant girl made of green vines and dewy leaves, green skin, big green eyes, leaves \
         for hair with small orange flowers, glowing pale sap lines along the arms and legs, barefoot, \
         no clothes other than leaves and vines",
    ),
];

/// The default look for a slug, if there is one.
pub fn default_look(slug: &str) -> Option<&'static str> {
    DEFAULT_LOOKS
        .iter()
        .find(|(s, _)| *s == slug)
        .map(|(_, l)| *l)
}

/// Writes the first look notes into characters that have none yet (start-up).
pub async fn seed_looks(state: &Shared) -> Result<usize> {
    let mut n = 0;
    for c in state.db.characters().await? {
        if c.look.as_deref().map(str::trim).unwrap_or("").is_empty() {
            if let Some(l) = default_look(&c.slug) {
                state.db.set_character_look(&c.id, Some(l)).await?;
                n += 1;
            }
        }
    }
    if n > 0 {
        tracing::info!("wrote first look notes for {n} characters");
    }
    Ok(n)
}

/// One picture from the phone: into the library, and as a reference of a character when given.
pub async fn add_uploaded_picture(
    state: &Shared,
    character: Option<&Character>,
    bytes: &[u8],
    file_name: &str,
) -> Result<Asset> {
    let subject = character.map(|c| c.name.clone()).unwrap_or_default();
    let added = state
        .store
        .add(
            &state.db,
            bytes,
            file_name,
            Provenance {
                asset_id: String::new(),
                source_kind: SourceKind::Uploaded,
                engine: None,
                model: None,
                prompt: None,
                seed: None,
                params_json: Some(
                    serde_json::json!({"original_name": file_name, "from": "phone upload"})
                        .to_string(),
                ),
                parent_asset_ids: vec![],
            },
            Licence {
                asset_id: String::new(),
                text: LICENCE_OWN_REFERENCE.into(),
                commercial_ok: false,
                note: None,
            },
            Some(Consent {
                asset_id: String::new(),
                subject: if subject.is_empty() {
                    "owner".into()
                } else {
                    subject
                },
                kind: "own_work".into(),
                evidence: Some("uploaded from the page".into()),
            }),
        )
        .await?;
    if added.asset.archived_at.is_some() {
        state.db.set_archived(&added.asset.id, None).await?;
    }
    if let Some(c) = character {
        let already = state
            .db
            .asset_characters(&added.asset.id)
            .await?
            .iter()
            .any(|l| l.character_id == c.id);
        if !already {
            state
                .db
                .link_character_asset(&CharacterAsset::new(
                    &c.id,
                    &added.asset.id,
                    CharacterAssetRole::Reference,
                ))
                .await?;
        }
    }
    Ok(added.asset)
}

/// A light GLB (made from the user's Meshy model) becomes the character's 3D model.
pub async fn import_model(state: &Shared, c: &Character, path: &Path) -> Result<Asset> {
    let file = allowed(&state.cfg.import_roots, path)?;
    if !file.is_file() || file.extension().and_then(|e| e.to_str()) != Some("glb") {
        return Err(anyhow!("{} is not a .glb file", file.display()));
    }
    let bytes = tokio::fs::read(&file).await?;
    if !bytes.starts_with(b"glTF") {
        return Err(anyhow!("{} is not a binary glTF file", file.display()));
    }
    let file_name = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model.glb")
        .to_string();
    let added = state
        .store
        .add(
            &state.db,
            &bytes,
            &file_name,
            Provenance {
                asset_id: String::new(),
                source_kind: SourceKind::Derived,
                engine: Some("gltf-transform".into()),
                model: Some("Meshy".into()),
                prompt: None,
                seed: None,
                params_json: Some(
                    serde_json::json!({
                        "original_name": file_name,
                        "from": format!("{}-meshy-texture.glb (Meshy, the user's account), welded, simplified with meshoptimizer to about 50-70k triangles, textures 2048 px WebP", c.slug),
                        "tool": "@gltf-transform/cli 4.2.1"
                    })
                    .to_string(),
                ),
                parent_asset_ids: vec![],
            },
            Licence {
                asset_id: String::new(),
                text: LICENCE_MESHY.into(),
                commercial_ok: false,
                note: Some("check the Meshy plan's terms before selling".into()),
            },
            None,
        )
        .await?;
    state
        .db
        .link_character_asset(&CharacterAsset::new(
            &c.id,
            &added.asset.id,
            CharacterAssetRole::Model3d,
        ))
        .await?;
    // the Blender preview next to it is the fallback picture for the viewer
    let preview = file.with_file_name(format!("{}-preview.png", c.slug));
    if preview.is_file() {
        let bytes = tokio::fs::read(&preview).await?;
        let pv = state
            .store
            .add(
                &state.db,
                &bytes,
                &format!("{}-preview.png", c.slug),
                Provenance {
                    asset_id: String::new(),
                    source_kind: SourceKind::Derived,
                    engine: Some("blender".into()),
                    model: Some("Meshy".into()),
                    prompt: None,
                    seed: None,
                    params_json: Some(
                        serde_json::json!({"from": "Blender 4.3 render of the Meshy model"})
                            .to_string(),
                    ),
                    parent_asset_ids: vec![added.asset.id.clone()],
                },
                Licence {
                    asset_id: String::new(),
                    text: LICENCE_MESHY.into(),
                    commercial_ok: false,
                    note: None,
                },
                None,
            )
            .await?;
        state
            .db
            .link_character_asset(&CharacterAsset::new(
                &c.id,
                &pv.asset.id,
                CharacterAssetRole::Model3d,
            ))
            .await?;
    }
    Ok(added.asset)
}

/// "g0ter" -> "G0ter", "pulser" -> "Pulser".
pub fn display_name(folder: &str) -> String {
    let mut c = folder.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn is_picture(p: &Path) -> bool {
    matches!(
        p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp")
    )
}

fn is_sheet_or_readme(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.contains("readme") || n.contains("sheet") || n.contains("overview")
}

/// The folder must sit inside one of the configured import roots.
pub fn allowed(roots: &[PathBuf], folder: &Path) -> Result<PathBuf> {
    if roots.is_empty() {
        return Err(anyhow!(
            "no import folders are allowed yet: set import_roots in the config"
        ));
    }
    let canon = folder
        .canonicalize()
        .map_err(|e| anyhow!("cannot open {}: {e}", folder.display()))?;
    for r in roots {
        if let Ok(rc) = r.canonicalize() {
            if canon.starts_with(&rc) {
                return Ok(canon);
            }
        }
    }
    Err(anyhow!(
        "{} is outside the allowed import folders",
        folder.display()
    ))
}

pub async fn import_folder(
    state: &Shared,
    folder: &Path,
    name: Option<String>,
) -> Result<ImportReport> {
    let folder = allowed(&state.cfg.import_roots, folder)?;
    if !folder.is_dir() {
        return Err(anyhow!("{} is not a folder", folder.display()));
    }
    let folder_name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("character")
        .to_string();
    let name = name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| display_name(&folder_name));
    let slug = slugify(&name);
    if slug.is_empty() {
        return Err(anyhow!("the name needs at least one letter or digit"));
    }
    let character = match state.db.character_by_slug(&slug).await? {
        Some(c) => c,
        None => {
            let c = Character {
                id: uuid::Uuid::new_v4().to_string(),
                slug: slug.clone(),
                name: name.clone(),
                notes: Some(format!("Imported from {}", folder.display())),
                look: default_look(&slug).map(str::to_string),
                created_at: now(),
            };
            state.db.insert_character(&c).await?;
            c
        }
    };

    let mut entries: Vec<PathBuf> = std::fs::read_dir(&folder)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();

    let mut report = ImportReport {
        character: character.clone(),
        added: 0,
        already_there: 0,
        skipped_files: vec![],
    };
    for path in entries {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if !is_picture(&path) || is_sheet_or_readme(&file_name) {
            report.skipped_files.push(file_name);
            continue;
        }
        let bytes = tokio::fs::read(&path).await?;
        let added = state
            .store
            .add(
                &state.db,
                &bytes,
                &file_name,
                Provenance {
                    asset_id: String::new(),
                    source_kind: SourceKind::Uploaded,
                    engine: None,
                    model: None,
                    prompt: None,
                    seed: None,
                    params_json: Some(
                        serde_json::json!({"original_name": file_name, "folder": folder_name})
                            .to_string(),
                    ),
                    parent_asset_ids: vec![],
                },
                Licence {
                    asset_id: String::new(),
                    text: LICENCE_OWN_REFERENCE.into(),
                    commercial_ok: false,
                    note: None,
                },
                Some(Consent {
                    asset_id: String::new(),
                    subject: name.clone(),
                    kind: "own_work".into(),
                    evidence: None,
                }),
            )
            .await?;
        let linked = state
            .db
            .asset_characters(&added.asset.id)
            .await?
            .iter()
            .any(|l| l.character_id == character.id);
        if linked {
            report.already_there += 1;
            continue;
        }
        state
            .db
            .link_character_asset(&CharacterAsset::new(
                &character.id,
                &added.asset.id,
                CharacterAssetRole::Reference,
            ))
            .await?;
        report.added += 1;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_filters() {
        assert_eq!(display_name("g0ter"), "G0ter");
        assert_eq!(display_name("pulser"), "Pulser");
        assert_eq!(display_name(""), "");
        assert!(is_picture(Path::new("a.PNG")));
        assert!(!is_picture(Path::new("a.txt")));
        assert!(is_sheet_or_readme("README.md"));
        assert!(is_sheet_or_readme("g0ter-sheet.png"));
        assert!(!is_sheet_or_readme("09-head-3q.png"));
    }

    #[test]
    fn default_looks_name_what_the_being_is() {
        assert_eq!(DEFAULT_LOOKS.len(), 7);
        assert!(default_look("g0ter").unwrap().contains("masked"));
        assert!(default_look("forger").unwrap().contains("fox"));
        assert!(default_look("sprouter").unwrap().contains("plant"));
        assert!(default_look("nexer").unwrap().contains("android"));
        assert!(default_look("someone-else").is_none());
    }

    #[test]
    fn import_roots_are_enforced() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("c");
        std::fs::create_dir(&inside).unwrap();
        assert!(allowed(&[], &inside).is_err());
        assert!(allowed(&[dir.path().to_path_buf()], &inside).is_ok());
        let other = tempfile::tempdir().unwrap();
        assert!(allowed(&[other.path().to_path_buf()], &inside).is_err());
        assert!(allowed(&[dir.path().to_path_buf()], &dir.path().join("missing")).is_err());
    }
}
