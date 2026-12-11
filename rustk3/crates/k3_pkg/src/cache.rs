use crate::fs_util::ensure_dir;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct JarCache {
    pub k3_home: PathBuf,
}

impl JarCache {
    pub fn new(k3_home: PathBuf) -> Self {
        Self { k3_home }
    }

    pub fn jar_path(&self, hash: &str) -> PathBuf {
        self.k3_home.join("cache").join(format!("{hash}.jar"))
    }

    pub fn is_cached(&self, hash: &str) -> bool {
        self.jar_path(hash).is_file()
    }

    pub fn clear(&self) -> std::io::Result<usize> {
        let dir = self.k3_home.join("cache");
        if !dir.exists() {
            return Ok(0);
        }
        let mut removed = 0usize;
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let p = entry.path();
            if p.is_file() {
                fs::remove_file(&p)?;
                removed += 1;
            }
        }
        Ok(removed)
    }
}

pub fn build_fat_jar(
    jar_bin: &str,
    output_jar: &Path,
    jars_to_merge: &[PathBuf],
    main_class: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = output_jar.parent() {
        ensure_dir(parent).map_err(|e| format!("Cannot create jar output dir: {e}"))?;
    }
    let stage = output_jar
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".k3-fat-stage-{}", std::process::id()));
    let _ = fs::remove_dir_all(&stage);
    ensure_dir(&stage).map_err(|e| format!("Failed creating staging dir: {e}"))?;

    let mut services: std::collections::BTreeMap<String, BTreeSet<String>> =
        std::collections::BTreeMap::new();

    for jar_path in jars_to_merge {
        if !jar_path.is_file() {
            continue;
        }
        let abs = fs::canonicalize(jar_path).unwrap_or_else(|_| jar_path.to_path_buf());
        let status = Command::new(jar_bin)
            .arg("xf")
            .arg(&abs)
            .current_dir(&stage)
            .status()
            .map_err(|e| format!("Failed invoking jar xf: {e}"))?;
        if !status.success() {
            let _ = fs::remove_dir_all(&stage);
            return Err(format!("jar xf failed for {}", jar_path.display()));
        }
        // Collect META-INF/services before merging
        let svc_dir = stage.join("META-INF").join("services");
        if svc_dir.is_dir() {
            if let Ok(entries) = fs::read_dir(&svc_dir) {
                for ent in entries.flatten() {
                    let p = ent.path();
                    if p.is_file() {
                        if let Ok(content) = fs::read_to_string(&p) {
                            let name = ent.file_name().to_string_lossy().into_owned();
                            let set = services.entry(name).or_default();
                            for line in content.lines() {
                                let t = line.trim();
                                if !t.is_empty() && !t.starts_with('#') {
                                    set.insert(t.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
        // Remove signature files from META-INF
        let meta_inf = stage.join("META-INF");
        if meta_inf.is_dir() {
            if let Ok(entries) = fs::read_dir(&meta_inf) {
                for ent in entries.flatten() {
                    let fname = ent.file_name().to_string_lossy().into_owned();
                    if fname == "MANIFEST.MF"
                        || fname.ends_with(".SF")
                        || fname.ends_with(".DSA")
                        || fname.ends_with(".RSA")
                    {
                        let _ = fs::remove_file(ent.path());
                    }
                }
            }
        }
    }

    // Write merged META-INF/services
    if !services.is_empty() {
        let svc_dir = stage.join("META-INF").join("services");
        ensure_dir(&svc_dir).map_err(|e| format!("Cannot create services dir: {e}"))?;
        for (name, lines) in services {
            let mut body = String::new();
            for l in lines {
                body.push_str(&l);
                body.push('\n');
            }
            fs::write(svc_dir.join(name), body)
                .map_err(|e| format!("Cannot write merged service file: {e}"))?;
        }
    }

    let manifest_path = stage.join("K3-MANIFEST.MF");
    let manifest_txt = match main_class {
        Some(mc) => format!("Manifest-Version: 1.0\r\nMain-Class: {mc}\r\n\r\n"),
        None => "Manifest-Version: 1.0\r\n\r\n".to_string(),
    };
    fs::write(&manifest_path, manifest_txt)
        .map_err(|e| format!("Failed writing fat jar manifest: {e}"))?;

    let abs_out = if output_jar.is_absolute() {
        output_jar.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(output_jar)
    };
    let status = Command::new(jar_bin)
        .arg("cfm")
        .arg(&abs_out)
        .arg(&manifest_path)
        .arg(".")
        .current_dir(&stage)
        .status()
        .map_err(|e| format!("Failed invoking jar cfm: {e}"))?;

    let _ = fs::remove_file(&manifest_path);
    let _ = fs::remove_dir_all(&stage);

    if !status.success() {
        return Err("jar cfm failed creating fat JAR".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jar_cache_path_format() {
        let c = JarCache::new(PathBuf::from("/tmp/k3test"));
        assert_eq!(
            c.jar_path("deadbeef"),
            PathBuf::from("/tmp/k3test/cache/deadbeef.jar")
        );
    }
}
