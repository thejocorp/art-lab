//! Storing files as assets: data/assets/<blake3>.<ext>, with provenance and
//! a licence row (never optional).

use anyhow::{Context, Result};
use artlab_core::{now, Asset, Consent, Licence, Provenance};
use artlab_db::Db;
use std::path::Path;

/// The user's own reference art.
pub const LICENCE_OWN_REFERENCE: &str = "Own reference art, private use";
/// Pictures the local engines made.
pub const LICENCE_GENERATED: &str = "Made at home with a local model, private use";

pub struct Store {
    data_dir: std::path::PathBuf,
    assets_dir: std::path::PathBuf,
}

pub struct NewAsset {
    pub asset: Asset,
    /// True when the same bytes were already stored.
    pub existed: bool,
}

fn ext_for(mime: &str, name: &str) -> String {
    match mime {
        "image/png" => "png".into(),
        "image/jpeg" => "jpg".into(),
        "image/webp" => "webp".into(),
        "image/gif" => "gif".into(),
        "model/gltf-binary" => "glb".into(),
        "audio/wav" => "wav".into(),
        "audio/mpeg" => "mp3".into(),
        "audio/ogg" => "ogg".into(),
        "audio/flac" => "flac".into(),
        _ => Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .filter(|e| {
                !e.is_empty() && e.len() <= 12 && e.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .unwrap_or_else(|| "bin".into()),
    }
}

/// Sniff the picture type from the bytes; falls back to the file name.
pub fn sniff_mime(bytes: &[u8], name: &str) -> String {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png".into();
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return "image/jpeg".into();
    }
    if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp".into();
    }
    if bytes.starts_with(b"GIF8") {
        return "image/gif".into();
    }
    if bytes.starts_with(b"glTF") {
        return "model/gltf-binary".into();
    }
    // audio from the voice and sound workers: by the bytes, whatever the file is called
    if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        return "audio/wav".into();
    }
    if bytes.starts_with(b"ID3") || (bytes.len() > 1 && bytes[0] == 0xff && bytes[1] & 0xe0 == 0xe0)
    {
        return "audio/mpeg".into();
    }
    if bytes.starts_with(b"OggS") {
        return "audio/ogg".into();
    }
    if bytes.starts_with(b"fLaC") {
        return "audio/flac".into();
    }
    mime_guess::from_path(name)
        .first_raw()
        .unwrap_or("application/octet-stream")
        .to_string()
}

impl Store {
    pub fn new(data_dir: &Path, assets_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(assets_dir)
            .with_context(|| format!("create {}", assets_dir.display()))?;
        std::fs::create_dir_all(data_dir.join("thumbs"))
            .with_context(|| format!("create {}", data_dir.join("thumbs").display()))?;
        Ok(Self {
            data_dir: data_dir.to_path_buf(),
            assets_dir: assets_dir.to_path_buf(),
        })
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn full_path(&self, asset: &Asset) -> std::path::PathBuf {
        // asset.path is "assets/<hash>.<ext>"
        self.data_dir.join(&asset.path)
    }

    /// The thumbnail bytes of a picture, made on first use.
    pub async fn thumb(&self, asset: &Asset) -> Result<Vec<u8>> {
        crate::thumbs::ensure_thumb(&self.data_dir, &self.full_path(asset), asset).await
    }

    /// Writes the bytes (if new) and records asset + provenance + licence (+ consent).
    pub async fn add(
        &self,
        db: &Db,
        bytes: &[u8],
        original_name: &str,
        provenance: Provenance,
        licence: Licence,
        consent: Option<Consent>,
    ) -> Result<NewAsset> {
        let hash = blake3::hash(bytes).to_hex().to_string();
        if let Some(existing) = db.asset_by_blake3(&hash).await? {
            return Ok(NewAsset {
                asset: existing,
                existed: true,
            });
        }
        let mime = sniff_mime(bytes, original_name);
        let ext = ext_for(&mime, original_name);
        let file_name = format!("{hash}.{ext}");
        let rel = format!("assets/{file_name}");
        let full = self.assets_dir.join(&file_name);
        if !full.exists() {
            let tmp = self.assets_dir.join(format!(".{file_name}.part"));
            tokio::fs::write(&tmp, bytes)
                .await
                .with_context(|| format!("write {}", tmp.display()))?;
            tokio::fs::rename(&tmp, &full).await?;
        }
        let (width, height) = imagesize::blob_size(bytes)
            .map(|s| (Some(s.width as i64), Some(s.height as i64)))
            .unwrap_or((None, None));
        let asset = Asset {
            id: uuid::Uuid::new_v4().to_string(),
            kind: if mime.starts_with("image/") {
                "image".into()
            } else if mime == "model/gltf-binary" {
                "model3d".into()
            } else if mime.starts_with("audio/") {
                "audio".into()
            } else {
                "file".into()
            },
            path: rel,
            blake3: hash,
            mime,
            width,
            height,
            created_at: now(),
            archived_at: None,
        };
        let prov = Provenance {
            asset_id: asset.id.clone(),
            ..provenance
        };
        let lic = Licence {
            asset_id: asset.id.clone(),
            ..licence
        };
        let cons = consent.map(|c| Consent {
            asset_id: asset.id.clone(),
            ..c
        });
        db.insert_asset(&asset, &prov, &lic, cons.as_ref()).await?;
        if asset.mime.starts_with("image/") {
            if let Err(e) = self.thumb(&asset).await {
                tracing::warn!("thumbnail for {}: {e:#}", asset.id);
            }
        }
        Ok(NewAsset {
            asset,
            existed: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use artlab_core::SourceKind;

    #[test]
    fn sniffs() {
        assert_eq!(sniff_mime(b"\x89PNG\r\n\x1a\nxxxx", "a"), "image/png");
        assert_eq!(sniff_mime(b"\xff\xd8\xff\xe0", "a"), "image/jpeg");
        assert_eq!(sniff_mime(b"RIFF\0\0\0\0WEBPVP8 ", "a"), "image/webp");
        assert_eq!(sniff_mime(b"nothing", "x.png"), "image/png");
        assert_eq!(sniff_mime(b"glTF\x02\0\0\0", "a.glb"), "model/gltf-binary");
        assert_eq!(sniff_mime(b"RIFF\x2c\0\0\0WAVEfmt ", "speech"), "audio/wav");
        assert_eq!(sniff_mime(b"ID3\x03\0\0\0\0\0\0", "a.dat"), "audio/mpeg");
        assert_eq!(sniff_mime(b"\xff\xfb\x90\x00", "a"), "audio/mpeg");
        assert_eq!(sniff_mime(b"OggS\0\x02", "a"), "audio/ogg");
        assert_eq!(sniff_mime(b"fLaC\0\0", "a"), "audio/flac");
        assert_eq!(
            sniff_mime(b"nothing", "x.weird"),
            "application/octet-stream"
        );
    }

    #[test]
    fn ext_for_sanitizes_unusual_extensions() {
        assert_eq!(ext_for("application/octet-stream", "a.glb"), "glb");
        assert_eq!(ext_for("application/octet-stream", "a.PNG"), "png");
        assert_eq!(ext_for("application/octet-stream", "a.tar.gz!"), "bin");
        assert_eq!(
            ext_for("application/octet-stream", "a.verylongextensionname"),
            "bin"
        );
        assert_eq!(ext_for("application/octet-stream", "a.x y"), "bin");
        assert_eq!(ext_for("application/octet-stream", "noext"), "bin");
    }

    #[tokio::test]
    async fn add_dedups_by_hash() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path(), &dir.path().join("assets")).unwrap();
        let db = Db::open_memory().await.unwrap();
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x05\0\0\0\x03\x08\x06\0\0\0";
        let prov = Provenance {
            asset_id: String::new(),
            source_kind: SourceKind::Uploaded,
            engine: None,
            model: None,
            prompt: None,
            seed: None,
            params_json: None,
            parent_asset_ids: vec![],
        };
        let lic = Licence {
            asset_id: String::new(),
            text: LICENCE_OWN_REFERENCE.into(),
            commercial_ok: false,
            note: None,
        };
        let a = store
            .add(&db, png, "x.png", prov.clone(), lic.clone(), None)
            .await
            .unwrap();
        assert!(!a.existed);
        assert_eq!(a.asset.mime, "image/png");
        assert_eq!((a.asset.width, a.asset.height), (Some(5), Some(3)));
        assert!(store.full_path(&a.asset).exists());
        let b = store.add(&db, png, "y.png", prov, lic, None).await.unwrap();
        assert!(b.existed);
        assert_eq!(b.asset.id, a.asset.id);
        assert_eq!(db.assets(10).await.unwrap().len(), 1);
        assert_eq!(
            db.licence(&a.asset.id).await.unwrap().unwrap().text,
            LICENCE_OWN_REFERENCE
        );
    }
}
