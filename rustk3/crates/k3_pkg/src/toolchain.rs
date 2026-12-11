use crate::fs_util::get_k3_home;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ToolchainInfo {
    pub k3_home: PathBuf,
    pub java_bin: Option<String>,
    pub javac_bin: Option<String>,
    pub kotlinc_bin: Option<String>,
    pub jar_bin: Option<String>,
    pub java_version: String,
    pub kotlin_version: String,
}

impl ToolchainInfo {
    pub fn detect() -> Self {
        let k3_home = get_k3_home();
        let java_bin = find_tool("java", "JAVA_HOME", "java");
        let javac_bin = find_tool("javac", "JAVA_HOME", "java");
        let jar_bin = find_tool("jar", "JAVA_HOME", "java");
        let kotlinc_bin = find_tool("kotlinc", "KOTLIN_HOME", "kotlin");

        let java_version = java_bin
            .as_deref()
            .and_then(read_java_version)
            .unwrap_or_else(|| "not installed".to_string());
        let kotlin_version = kotlinc_bin
            .as_deref()
            .and_then(read_kotlin_version)
            .unwrap_or_else(|| "not installed".to_string());

        Self {
            k3_home,
            java_bin,
            javac_bin,
            kotlinc_bin,
            jar_bin,
            java_version,
            kotlin_version,
        }
    }

    /// Build a `kotlinc` `Command` with JDK's `bin` dir prepended to `PATH` and `JAVA_HOME` set.
    pub fn kotlinc_command(&self) -> Result<Command, String> {
        let kotlinc = self
            .kotlinc_bin
            .as_deref()
            .ok_or_else(|| "kotlinc not found".to_string())?;
        let mut cmd = Command::new(kotlinc);
        if let Some(ref java_bin) = self.java_bin {
            if let Some(bin_dir) = Path::new(java_bin).parent() {
                if let Some(java_home) = bin_dir.parent() {
                    cmd.env("JAVA_HOME", java_home);
                }
                let cur_path = std::env::var("PATH").unwrap_or_default();
                let new_path = if cur_path.is_empty() {
                    bin_dir.display().to_string()
                } else {
                    format!("{}:{cur_path}", bin_dir.display())
                };
                cmd.env("PATH", new_path);
            }
        }
        Ok(cmd)
    }

    pub fn kotlin_stdlib_jar(&self) -> Option<PathBuf> {
        let kotlinc = self.kotlinc_bin.as_deref()?;
        let root = Path::new(kotlinc).parent().and_then(Path::parent)?;
        let stdlib = root.join("lib").join("kotlin-stdlib.jar");
        if stdlib.is_file() {
            Some(stdlib)
        } else {
            None
        }
    }
}

fn find_tool(bin: &str, home_env: &str, sdkman_cand: &str) -> Option<String> {
    if let Ok(val) = std::env::var(home_env) {
        if !val.is_empty() {
            let p = Path::new(&val).join("bin").join(bin);
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let p = Path::new(&home)
            .join(".sdkman")
            .join("candidates")
            .join(sdkman_cand)
            .join("current")
            .join("bin")
            .join(bin);
        if p.is_file() {
            return Some(p.to_string_lossy().into_owned());
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            if dir.is_empty() {
                continue;
            }
            let p = Path::new(dir).join(bin);
            if p.is_file() {
                return Some(p.to_string_lossy().into_owned());
            }
        }
    }
    None
}

fn read_java_version(java_bin: &str) -> Option<String> {
    // Fast path: read `<JAVA_HOME>/release` directly without spawning JVM (~0.03 ms vs ~45 ms)
    if let Some(root) = Path::new(java_bin).parent().and_then(Path::parent) {
        let rel = root.join("release");
        if let Ok(txt) = fs::read_to_string(&rel) {
            let mut ver = None;
            let mut impl_vendor = None;
            for line in txt.lines() {
                if let Some(v) = line.strip_prefix("JAVA_VERSION=") {
                    ver = Some(v.trim_matches('"').to_string());
                } else if let Some(v) = line.strip_prefix("IMPLEMENTOR=") {
                    let s = v.trim_matches('"');
                    if s.contains("Temurin") || s.contains("Eclipse") {
                        impl_vendor = Some("Temurin");
                    }
                }
            }
            if let Some(v) = ver {
                if let Some(vendor) = impl_vendor {
                    return Some(format!("{vendor} {v}"));
                }
                return Some(v);
            }
        }
    }
    let out = Command::new(java_bin).arg("-version").output().ok()?;
    let combined = if out.stderr.is_empty() {
        out.stdout
    } else {
        out.stderr
    };
    let line = String::from_utf8_lossy(&combined)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    if line.is_empty() { None } else { Some(line) }
}

fn read_kotlin_version(kotlinc_bin: &str) -> Option<String> {
    // Fast path: read `<KOTLIN_HOME>/build.txt`
    if let Some(root) = Path::new(kotlinc_bin).parent().and_then(Path::parent) {
        let build_txt = root.join("build.txt");
        if let Ok(txt) = fs::read_to_string(&build_txt) {
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                let ver = trimmed.split('-').next().unwrap_or(trimmed).trim();
                return Some(ver.to_string());
            }
        }
    }
    let out = Command::new(kotlinc_bin).arg("-version").output().ok()?;
    let txt = String::from_utf8_lossy(&out.stderr);
    let alt = String::from_utf8_lossy(&out.stdout);
    let combined = if txt.trim().is_empty() { &alt } else { &txt };
    combined
        .split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_string)
}

pub fn install_toolchains() -> Result<(), String> {
    println!("Checking SDKMAN / system toolchains for Kotlin3...");
    let tc = ToolchainInfo::detect();
    if tc.java_bin.is_some() && tc.kotlinc_bin.is_some() {
        println!(
            "Both Java ({}) and Kotlin ({}) are already installed.",
            tc.java_version, tc.kotlin_version
        );
        return Ok(());
    }
    let status = Command::new("bash")
        .arg("-lc")
        .arg("source \"$HOME/.sdkman/bin/sdkman-init.sh\" && sdk install java && sdk install kotlin")
        .status()
        .map_err(|e| format!("Failed launching SDKMAN installer: {e}"))?;
    if !status.success() {
        return Err("SDKMAN installation exited with non-zero status".to_string());
    }
    Ok(())
}
