use crate::fs_util::ensure_dir;
use crate::lockfile::{K3Lockfile, LockedDependency};
use crate::manifest::{DependencySpec, K3Manifest};
use crate::maven::resolve_dependencies;
use crate::toolchain::ToolchainInfo;
use std::fs;
use std::path::Path;

pub fn init_project(dir: &Path, project_name: &str) -> Result<(), String> {
    ensure_dir(&dir.join("src")).map_err(|e| format!("Failed creating src dir: {e}"))?;
    ensure_dir(&dir.join("tests")).map_err(|e| format!("Failed creating tests dir: {e}"))?;

    let tc = ToolchainInfo::detect();
    let kotlin_ver = if tc.kotlin_version != "not installed" {
        tc.kotlin_version
    } else {
        "2.4.21".to_string()
    };

    let mut manifest = K3Manifest::default();
    manifest.package.name = project_name.to_string();
    manifest.kotlin.version = kotlin_ver.clone();
    manifest
        .write_to(&dir.join("k3.toml"))
        .map_err(|e| format!("Failed writing k3.toml: {e}"))?;

    let main_kt = dir.join("src").join("Main.kt");
    if !main_kt.exists() {
        let starter = format!(
            "fun main() {{\n    println(\"Hello from {project_name} (powered by Kotlin3)!\")\n}}\n"
        );
        fs::write(&main_kt, starter).map_err(|e| format!("Failed writing Main.kt: {e}"))?;
    }

    let test_kt = dir.join("tests").join("MainTest.kt");
    if !test_kt.exists() {
        let test_src = "import k3.test.*\n\nfun main() {\n    runTests(\"MainTest\") {\n        test(\"sanity check\") {\n            expectEquals(2, 1 + 1)\n        }\n    }\n}\n";
        fs::write(&test_kt, test_src).map_err(|e| format!("Failed writing MainTest.kt: {e}"))?;
    }

    let gitignore = dir.join(".gitignore");
    if !gitignore.exists() {
        fs::write(&gitignore, "build/\n*.jar\n.k3/\n")
            .map_err(|e| format!("Failed writing .gitignore: {e}"))?;
    }

    let lock = K3Lockfile {
        version: 1,
        kotlin_version: kotlin_ver,
        packages: Vec::new(),
    };
    lock.write_to(&dir.join("k3.lock"))
        .map_err(|e| format!("Failed writing k3.lock: {e}"))?;
    Ok(())
}

pub fn add_dependency(
    dir: &Path,
    coord: &str,
    version: &str,
    dev: bool,
) -> Result<(), String> {
    let manifest_path = dir.join("k3.toml");
    let mut manifest =
        K3Manifest::from_file(&manifest_path).map_err(|e| format!("Cannot read k3.toml: {e}"))?;
    let spec = DependencySpec {
        coordinate: coord.to_string(),
        version: version.to_string(),
    };
    if dev {
        manifest.dev_dependencies.insert(coord.to_string(), spec);
    } else {
        manifest.dependencies.insert(coord.to_string(), spec);
    }
    manifest
        .write_to(&manifest_path)
        .map_err(|e| format!("Failed updating k3.toml: {e}"))?;
    sync_project(dir, true).map(|_| ())
}

pub fn remove_dependency(dir: &Path, coord: &str) -> Result<(), String> {
    let manifest_path = dir.join("k3.toml");
    let mut manifest =
        K3Manifest::from_file(&manifest_path).map_err(|e| format!("Cannot read k3.toml: {e}"))?;
    let removed_main = manifest.dependencies.remove(coord).is_some();
    let removed_dev = manifest.dev_dependencies.remove(coord).is_some();
    if !removed_main && !removed_dev {
        return Err(format!("Dependency '{coord}' not found in k3.toml"));
    }
    manifest
        .write_to(&manifest_path)
        .map_err(|e| format!("Failed updating k3.toml: {e}"))?;
    Ok(())
}

pub fn sync_project(dir: &Path, _refresh: bool) -> Result<Vec<LockedDependency>, String> {
    let tc = ToolchainInfo::detect();
    let manifest_path = dir.join("k3.toml");
    let manifest =
        K3Manifest::from_file(&manifest_path).map_err(|e| format!("Cannot read k3.toml: {e}"))?;

    let mut roots = Vec::new();
    for spec in manifest.dependencies.values() {
        roots.push((spec.coordinate.clone(), spec.version.clone()));
    }
    for spec in manifest.dev_dependencies.values() {
        roots.push((spec.coordinate.clone(), spec.version.clone()));
    }

    let artifacts = if roots.is_empty() {
        Vec::new()
    } else {
        resolve_dependencies(&tc.k3_home, &roots, &manifest.repositories)?
    };

    let packages: Vec<LockedDependency> = artifacts
        .into_iter()
        .map(|a| LockedDependency {
            coordinate: a.coordinate,
            version: a.version,
            sha256: a.sha256,
            repository: a.repository,
        })
        .collect();

    let lock = K3Lockfile {
        version: 1,
        kotlin_version: manifest.kotlin.version.clone(),
        packages: packages.clone(),
    };
    lock.write_to(&dir.join("k3.lock"))
        .map_err(|e| format!("Failed writing k3.lock: {e}"))?;

    Ok(packages)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_and_sync_empty_project() {
        let dir = std::env::temp_dir().join(format!("k3_rust_pkg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        init_project(&dir, "demo_app").unwrap();
        assert!(dir.join("k3.toml").is_file());
        assert!(dir.join("src").join("Main.kt").is_file());
        let deps = sync_project(&dir, false).unwrap();
        assert!(deps.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
