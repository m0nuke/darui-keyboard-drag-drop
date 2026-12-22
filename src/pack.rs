//! Zip packing and directory expansion.
use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

const GIT_NAMES: &[&str] = &[".git", ".gitignore", ".gitattributes", ".gitmodules", ".gitkeep"];

pub fn is_git(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).map_or(false, |n| GIT_NAMES.contains(&n))
}

/// All regular files under `dir` (recursive), skipping git stuff unless include_git.
pub fn all_files(dir: &Path, include_git: bool) -> Vec<PathBuf> {
    WalkDir::new(dir)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| include_git || !is_git(e.path()))
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .collect()
}

pub fn tmp_dir() -> PathBuf {
    std::env::temp_dir().join(format!("darui-{}", std::env::var("USER").unwrap_or_default()))
}

/// Remove our zips older than 1 hour.
pub fn cleanup() {
    let Ok(rd) = fs::read_dir(tmp_dir()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok()
            .and_then(|t| SystemTime::now().duration_since(t).ok())
            .map_or(false, |age| age > Duration::from_secs(3600));
        if old { let _ = fs::remove_file(e.path()).or_else(|_| fs::remove_dir_all(e.path())); }
    }
}

/// Zip `items` into one archive.
pub fn zip(items: &[PathBuf], include_git: bool) -> Result<PathBuf> {
    let stem = if items.len() == 1 {
        items[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or("darui".into())
    } else {
        "darui".into()
    };
    let dir = tmp_dir();
    fs::create_dir_all(&dir)?;
    let mut out = dir.join(format!("{stem}.zip"));
    let mut i = 2;
    while out.exists() { out = dir.join(format!("{stem}-{i}.zip")); i += 1; }

    let mut zw = ZipWriter::new(File::create(&out)?);
    let opt = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for item in items {
        let base = item.parent().unwrap_or(Path::new("/"));
        if item.is_dir() {
            for e in WalkDir::new(item).into_iter()
                .filter_entry(|e| include_git || !is_git(e.path())).filter_map(|e| e.ok())
            {
                let rel = e.path().strip_prefix(base)?.to_string_lossy().into_owned();
                if e.file_type().is_dir() { zw.add_directory(rel, opt)?; }
                else if e.file_type().is_file() {
                    zw.start_file(rel, opt)?;
                    io::copy(&mut File::open(e.path())?, &mut zw)?;
                }
            }
        } else {
            let rel = item.strip_prefix(base)?.to_string_lossy().into_owned();
            zw.start_file(rel, opt)?;
            io::copy(&mut File::open(item).with_context(|| format!("{}", item.display()))?, &mut zw)?;
        }
    }
    zw.finish()?;
    Ok(out)
}
