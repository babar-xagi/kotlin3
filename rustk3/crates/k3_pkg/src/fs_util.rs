use crate::sha256::{bytes_to_hex, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn get_k3_home() -> PathBuf {
    if let Ok(env) = std::env::var("K3_HOME") {
        if !env.is_empty() {
            return PathBuf::from(env);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home).join(".k3");
        }
    }
    PathBuf::from("/tmp/.k3")
}

pub fn ensure_dir(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

pub fn collect_kt_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    if dir.exists() {
        walk_kt(dir, &mut out)?;
        out.sort();
    }
    Ok(out)
}

fn walk_kt(dir: &Path, out: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let p = entry.path();
        if p.is_dir() {
            walk_kt(&p, out)?;
        } else if p.extension().and_then(|e| e.to_str()) == Some("kt") {
            out.push(p);
        }
    }
    Ok(())
}

pub fn hash_sources_and_tag(files: &[PathBuf], tag: &str) -> io::Result<String> {
    let mut h = Sha256::new();
    h.update(tag.as_bytes());
    h.update(&[0]);
    for p in files {
        h.update(p.to_string_lossy().as_bytes());
        h.update(&[0]);
        let data = fs::read(p)?;
        h.update(&data);
        h.update(&[0]);
    }
    Ok(bytes_to_hex(&h.finalize()))
}
