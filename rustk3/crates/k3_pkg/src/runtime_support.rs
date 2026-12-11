use crate::fs_util::ensure_dir;
use crate::sha256::sha256_hex;
use crate::toolchain::ToolchainInfo;
use std::fs;
use std::path::{Path, PathBuf};

pub const RUNTIME_KT: &str =
    include_str!("../../../../runtime/src/main/kotlin/k3/runtime/Runtime.kt");
pub const TEST_KT: &str = include_str!("../../../../runtime/src/main/kotlin/k3/test/Test.kt");

pub fn ensure_runtime_jar(
    k3_home: &Path,
    tc: &ToolchainInfo,
    force_rebuild: bool,
) -> Result<PathBuf, String> {
    let rt_dir = k3_home.join("runtime").join("src").join("k3");
    let rt_pkg = rt_dir.join("runtime");
    let test_pkg = rt_dir.join("test");
    ensure_dir(&rt_pkg).map_err(|e| format!("Failed creating runtime dir: {e}"))?;
    ensure_dir(&test_pkg).map_err(|e| format!("Failed creating test runtime dir: {e}"))?;

    let rt_path = rt_pkg.join("Runtime.kt");
    let test_path = test_pkg.join("Test.kt");
    write_if_changed(&rt_path, RUNTIME_KT)?;
    write_if_changed(&test_path, TEST_KT)?;

    let cache_dir = k3_home.join("cache");
    ensure_dir(&cache_dir).map_err(|e| format!("Failed creating cache dir: {e}"))?;

    let rt_jar = cache_dir.join("k3-runtime.jar");
    let stamp_path = cache_dir.join("k3-runtime.sha256");
    let expected_hash = sha256_hex(format!("{RUNTIME_KT}\n{TEST_KT}\n{}", tc.kotlin_version).as_bytes());

    if !force_rebuild && rt_jar.exists() {
        if let Ok(cur) = fs::read_to_string(&stamp_path) {
            if cur.trim() == expected_hash {
                return Ok(rt_jar);
            }
        }
    }

    let mut cmd = tc.kotlinc_command()?;
    let out = cmd
        .arg(&rt_path)
        .arg(&test_path)
        .arg("-d")
        .arg(&rt_jar)
        .output()
        .map_err(|e| format!("Failed spawning kotlinc: {e}"))?;

    if !out.status.success() {
        return Err(format!(
            "kotlinc failed building runtime JAR: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }

    let _ = fs::write(&stamp_path, &expected_hash);
    Ok(rt_jar)
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    fs::write(path, content).map_err(|e| format!("Failed writing {}: {e}", path.display()))
}
