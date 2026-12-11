use k3_syntax::fast_hash::FastMap;
use std::fmt::Write;
use std::fs;
use std::io;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageMeta {
    pub name: String,
    pub version: String,
    pub main: String,
    pub description: String,
}

impl Default for PackageMeta {
    fn default() -> Self {
        Self {
            name: "app".to_string(),
            version: "0.1.0".to_string(),
            main: "src/Main.kt".to_string(),
            description: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KotlinConfig {
    pub version: String,
    pub jvm_target: String,
    pub backend: String,
}

impl Default for KotlinConfig {
    fn default() -> Self {
        Self {
            version: "2.4.21".to_string(),
            jvm_target: "21".to_string(),
            backend: "k2".to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DependencySpec {
    pub coordinate: String,
    pub version: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildConfig {
    pub target: String,
    pub parallel: bool,
    pub incremental: bool,
    pub opt_level: String,
    pub jvm_args: Vec<String>,
}

impl Default for BuildConfig {
    fn default() -> Self {
        Self {
            target: "jvm".to_string(),
            parallel: true,
            incremental: true,
            opt_level: "fast".to_string(),
            jvm_args: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct K3Manifest {
    pub package: PackageMeta,
    pub kotlin: KotlinConfig,
    pub dependencies: FastMap<String, DependencySpec>,
    pub dev_dependencies: FastMap<String, DependencySpec>,
    pub build: BuildConfig,
    pub repositories: Vec<String>,
}

impl K3Manifest {
    pub fn from_file(path: &Path) -> io::Result<Self> {
        let txt = fs::read_to_string(path)?;
        Ok(Self::parse(&txt))
    }

    pub fn parse(src: &str) -> Self {
        let mut m = Self::default();
        let mut section = String::new();
        for raw_line in src.lines() {
            let line = raw_line.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].trim().to_string();
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let key = k.trim();
                let val = trim_quotes(v.trim());
                match section.as_str() {
                    "package" => match key {
                        "name" => m.package.name = val,
                        "version" => m.package.version = val,
                        "main" => m.package.main = val,
                        "description" => m.package.description = val,
                        _ => {}
                    },
                    "kotlin" => match key {
                        "version" => m.kotlin.version = val,
                        "jvm-target" => m.kotlin.jvm_target = val,
                        "backend" => m.kotlin.backend = val,
                        _ => {}
                    },
                    "build" => match key {
                        "target" => m.build.target = val,
                        "parallel" => m.build.parallel = val == "true",
                        "incremental" => m.build.incremental = val == "true",
                        "opt-level" => m.build.opt_level = val,
                        _ => {}
                    },
                    "dependencies" => {
                        m.dependencies.insert(
                            trim_quotes(key),
                            parse_dep_value(&trim_quotes(key), v.trim()),
                        );
                    }
                    "dev-dependencies" => {
                        m.dev_dependencies.insert(
                            trim_quotes(key),
                            parse_dep_value(&trim_quotes(key), v.trim()),
                        );
                    }
                    _ => {}
                }
            }
        }
        m
    }

    pub fn serialize(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "[package]");
        let _ = writeln!(out, "name = \"{}\"", self.package.name);
        let _ = writeln!(out, "version = \"{}\"", self.package.version);
        let _ = writeln!(out, "main = \"{}\"", self.package.main);
        if !self.package.description.is_empty() {
            let _ = writeln!(out, "description = \"{}\"", self.package.description);
        }
        let _ = writeln!(out, "\n[kotlin]");
        let _ = writeln!(out, "version = \"{}\"", self.kotlin.version);
        let _ = writeln!(out, "jvm-target = \"{}\"", self.kotlin.jvm_target);
        let _ = writeln!(out, "backend = \"{}\"", self.kotlin.backend);

        let _ = writeln!(out, "\n[dependencies]");
        let mut dep_keys: Vec<&String> = self.dependencies.keys().collect();
        dep_keys.sort();
        for k in dep_keys {
            let d = &self.dependencies[k];
            if d.coordinate.is_empty() || d.coordinate == *k {
                let _ = writeln!(out, "\"{k}\" = \"{}\"", d.version);
            } else {
                let _ = writeln!(out, "{k} = \"{}:{}\"", d.coordinate, d.version);
            }
        }

        let _ = writeln!(out, "\n[dev-dependencies]");
        let mut dev_keys: Vec<&String> = self.dev_dependencies.keys().collect();
        dev_keys.sort();
        for k in dev_keys {
            let d = &self.dev_dependencies[k];
            let _ = writeln!(out, "\"{k}\" = \"{}\"", d.version);
        }

        let _ = writeln!(out, "\n[build]");
        let _ = writeln!(out, "target = \"{}\"", self.build.target);
        let _ = writeln!(out, "parallel = {}", self.build.parallel);
        let _ = writeln!(out, "incremental = {}", self.build.incremental);
        let _ = writeln!(out, "opt-level = \"{}\"", self.build.opt_level);
        out
    }

    pub fn write_to(&self, path: &Path) -> io::Result<()> {
        fs::write(path, self.serialize())
    }
}

fn trim_quotes(s: &str) -> String {
    s.trim().trim_matches('"').trim_matches('\'').to_string()
}

fn parse_dep_value(alias: &str, raw: &str) -> DependencySpec {
    let val = trim_quotes(raw);
    if val.contains(':') {
        let parts: Vec<&str> = val.split(':').collect();
        if parts.len() >= 3 {
            return DependencySpec {
                coordinate: format!("{}:{}", parts[0], parts[1]),
                version: parts[2].to_string(),
            };
        }
    }
    DependencySpec {
        coordinate: alias.to_string(),
        version: val,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_roundtrip() {
        let mut m = K3Manifest::default();
        m.package.name = "hello".to_string();
        m.dependencies.insert(
            "org.jetbrains.kotlin:kotlin-stdlib".to_string(),
            DependencySpec {
                coordinate: "org.jetbrains.kotlin:kotlin-stdlib".to_string(),
                version: "2.4.21".to_string(),
            },
        );
        let txt = m.serialize();
        let parsed = K3Manifest::parse(&txt);
        assert_eq!(parsed.package.name, "hello");
        assert_eq!(
            parsed.dependencies["org.jetbrains.kotlin:kotlin-stdlib"].version,
            "2.4.21"
        );
    }
}
