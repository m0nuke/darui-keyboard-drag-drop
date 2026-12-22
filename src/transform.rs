//! Per-drop transforms: image resize / recompress / EXIF strip, and rename.
//! Originals are never touched; changed copies go to the temp dir.
use std::{fs, path::{Path, PathBuf}};

use anyhow::{Context, Result};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, ImageFormat};

#[derive(Default)]
pub struct Opts {
    /// max long edge in px
    pub resize: Option<u32>,
    /// JPEG quality 1-100 (converts the image to JPEG)
    pub quality: Option<u8>,
    /// re-encode to drop EXIF/metadata
    pub strip: bool,
    /// rename template: {name} {ext} {date} {time} {n}
    pub rename: Option<String>,
}

impl Opts {
    pub fn any(&self) -> bool {
        self.resize.is_some() || self.quality.is_some() || self.strip || self.rename.is_some()
    }
    fn image_work(&self) -> bool { self.resize.is_some() || self.quality.is_some() || self.strip }
}

fn is_image(p: &Path) -> bool {
    p.is_file() && matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp"))
}

pub fn apply(items: &[PathBuf], o: &Opts, tmp: &Path) -> Result<Vec<PathBuf>> {
    if !o.any() { return Ok(items.to_vec()) }
    let dir = tmp.join(format!("t{}", chrono::Local::now().format("%H%M%S%f")));
    fs::create_dir_all(&dir)?;
    let now = chrono::Local::now();
    let mut out = Vec::new();
    for (i, src) in items.iter().enumerate() {
        let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut ext = src.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
        let jpeg_out = o.quality.is_some() && is_image(src);
        if jpeg_out { ext = "jpg".into() }

        let name = match &o.rename {
            Some(t) => t.replace("{name}", &stem)
                .replace("{date}", &now.format("%Y%m%d").to_string())
                .replace("{time}", &now.format("%H%M%S").to_string())
                .replace("{n}", &(i + 1).to_string())
                .replace("{ext}", &ext),
            None => stem.clone(),
        };
        // add the extension unless the template already ended with it
        let file = if ext.is_empty() || o.rename.as_ref().map_or(false, |t| t.contains("{ext}")) { name }
                   else { format!("{name}.{ext}") };
        let dst = dir.join(file);

        if o.image_work() && is_image(src) {
            let mut img = image::open(src).with_context(|| format!("cannot read image {}", src.display()))?;
            if let Some(max) = o.resize {
                if img.width().max(img.height()) > max { img = img.resize(max, max, FilterType::Lanczos3) }
            }
            // re-encoding writes pixels only -> EXIF/metadata is gone
            if let Some(q) = o.quality {
                let f = fs::File::create(&dst)?;
                JpegEncoder::new_with_quality(f, q.clamp(1, 100)).encode_image(&img.to_rgb8())?;
            } else {
                img.save_with_format(&dst, ImageFormat::from_path(src)?)?;
            }
        } else if src.is_dir() {
            // dirs: only rename matters -> symlink keeps it cheap
            std::os::unix::fs::symlink(src, &dst)?;
        } else if o.rename.is_some() {
            // non-images: hard link if possible (instant), else copy
            if fs::hard_link(src, &dst).is_err() { fs::copy(src, &dst)?; }
        } else {
            out.push(src.clone());
            continue;
        }
        out.push(dst);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resize_jpeg_rename() {
        let d = std::env::temp_dir().join("darui-test"); let _ = fs::remove_dir_all(&d); fs::create_dir_all(&d).unwrap();
        let src = d.join("shot.png");
        image::RgbImage::new(3000, 1000).save(&src).unwrap();
        let txt = d.join("note.txt"); fs::write(&txt, "hi").unwrap();
        let o = Opts { resize: Some(1500), quality: Some(80), strip: true, rename: Some("{date}_{name}".into()) };
        let out = apply(&[src, txt], &o, &d).unwrap();
        println!("{out:?}");
        let img = image::open(&out[0]).unwrap();
        assert_eq!((img.width(), img.height()), (1500, 500));
        assert!(out[0].to_string_lossy().ends_with("_shot.jpg"));
        assert!(out[1].to_string_lossy().ends_with("_note.txt"));
    }
}
