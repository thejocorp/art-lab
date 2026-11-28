//! Thumbnails: a WebP of at most `THUMB_PX` on the long side per picture,
//! stored next to the assets as `data/thumbs/<blake3>.webp`. Made on import
//! and for every result; made on first request for anything older.

use anyhow::{anyhow, Context, Result};
use artlab_core::Asset;
use image::imageops::FilterType;
use image::GenericImageView;
use std::path::{Path, PathBuf};

/// Long side of a thumbnail, in pixels.
pub const THUMB_PX: u32 = 384;
/// WebP quality (0-100).
const QUALITY: f32 = 80.0;

/// Decodes any supported picture, fits it inside `max` px and encodes a lossy WebP.
pub fn make_thumb(bytes: &[u8], max: u32) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes).context("decode picture")?;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err(anyhow!("the picture is empty"));
    }
    let small = if w > max || h > max {
        img.resize(max, max, FilterType::Triangle)
    } else {
        img
    };
    let rgba = small.to_rgba8();
    let enc = webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height());
    Ok(enc.encode(QUALITY).to_vec())
}

/// Where the thumbnail of an asset lives.
pub fn thumb_path(data_dir: &Path, asset: &Asset) -> PathBuf {
    data_dir
        .join("thumbs")
        .join(format!("{}.webp", asset.blake3))
}

/// Makes the thumbnail if it is not there yet. Returns the bytes.
pub async fn ensure_thumb(data_dir: &Path, full: &Path, asset: &Asset) -> Result<Vec<u8>> {
    let tp = thumb_path(data_dir, asset);
    if let Ok(b) = tokio::fs::read(&tp).await {
        return Ok(b);
    }
    if !asset.mime.starts_with("image/") {
        return Err(anyhow!("not a picture"));
    }
    let bytes = tokio::fs::read(full)
        .await
        .with_context(|| format!("read {}", full.display()))?;
    let thumb = tokio::task::spawn_blocking(move || make_thumb(&bytes, THUMB_PX)).await??;
    write_thumb(&tp, &thumb).await?;
    Ok(thumb)
}

async fn write_thumb(tp: &Path, thumb: &[u8]) -> Result<()> {
    if let Some(dir) = tp.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    let tmp = tp.with_extension("part");
    tokio::fs::write(&tmp, thumb).await?;
    tokio::fs::rename(&tmp, tp).await?;
    Ok(())
}

/// Makes thumbnails for every picture that has none yet (start-up catch-up).
pub async fn catch_up(data_dir: &Path, items: Vec<(Asset, PathBuf)>) -> usize {
    let mut made = 0;
    for (asset, full) in items {
        if !asset.mime.starts_with("image/") || thumb_path(data_dir, &asset).exists() {
            continue;
        }
        match ensure_thumb(data_dir, &full, &asset).await {
            Ok(_) => made += 1,
            Err(e) => tracing::warn!("thumbnail for {}: {e:#}", asset.id),
        }
    }
    made
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, 120, 255])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut out, image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    #[test]
    fn fits_the_long_side_and_is_webp() {
        let t = make_thumb(&png(1600, 1000), 384).unwrap();
        assert_eq!(&t[..4], b"RIFF");
        assert_eq!(&t[8..12], b"WEBP");
        let back = image::load_from_memory(&t).unwrap();
        assert_eq!(back.dimensions(), (384, 240));
        assert!(t.len() < 60_000, "thumb is {} bytes", t.len());
    }

    #[test]
    fn small_pictures_are_not_enlarged() {
        let t = make_thumb(&png(100, 50), 384).unwrap();
        assert_eq!(image::load_from_memory(&t).unwrap().dimensions(), (100, 50));
    }

    #[test]
    fn junk_is_an_error() {
        assert!(make_thumb(b"not a picture", 384).is_err());
    }

    #[tokio::test]
    async fn ensure_makes_once_and_catches_up() {
        let dir = tempfile::tempdir().unwrap();
        let full = dir.path().join("a.png");
        std::fs::write(&full, png(800, 800)).unwrap();
        let a = Asset {
            id: "a".into(),
            kind: "image".into(),
            path: "assets/a.png".into(),
            blake3: "abc".into(),
            mime: "image/png".into(),
            width: Some(800),
            height: Some(800),
            created_at: 0,
            archived_at: None,
        };
        let t1 = ensure_thumb(dir.path(), &full, &a).await.unwrap();
        assert!(thumb_path(dir.path(), &a).exists());
        let t2 = ensure_thumb(dir.path(), &full, &a).await.unwrap();
        assert_eq!(t1, t2);
        let b = Asset {
            id: "b".into(),
            blake3: "def".into(),
            ..a.clone()
        };
        let made = catch_up(dir.path(), vec![(a, full.clone()), (b, full)]).await;
        assert_eq!(made, 1);
        let m = Asset {
            id: "m".into(),
            mime: "model/gltf-binary".into(),
            ..b_like()
        };
        assert!(ensure_thumb(dir.path(), &dir.path().join("x.glb"), &m)
            .await
            .is_err());
    }

    fn b_like() -> Asset {
        Asset {
            id: "x".into(),
            kind: "model3d".into(),
            path: "assets/x.glb".into(),
            blake3: "xyz".into(),
            mime: "model/gltf-binary".into(),
            width: None,
            height: None,
            created_at: 0,
            archived_at: None,
        }
    }
}
