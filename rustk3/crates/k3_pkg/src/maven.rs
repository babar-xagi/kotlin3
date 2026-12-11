use crate::fs_util::ensure_dir;
use crate::sha256::sha256_hex;
use k3_syntax::fast_hash::{FastMap, FastSet};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct MavenArtifact {
    pub coordinate: String,
    pub version: String,
    pub jar_path: PathBuf,
    pub sha256: String,
    pub repository: String,
}

#[derive(Clone, Debug, Default)]
pub struct XmlNode {
    pub tag: String,
    pub text: String,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|c| c.tag == name)
    }

    pub fn child_text(&self, name: &str) -> Option<&str> {
        self.child(name).map(|c| c.text.trim())
    }
}

pub fn parse_xml(input: &str) -> XmlNode {
    let cleaned = strip_xml_comments(input);
    let mut root = XmlNode {
        tag: "root".to_string(),
        ..Default::default()
    };
    let mut pos = 0usize;
    parse_children(&cleaned, &mut pos, &mut root);
    root.children.into_iter().next().unwrap_or_default()
}

fn strip_xml_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        if let Some(end) = rest[start + 4..].find("-->") {
            rest = &rest[start + 4 + end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn parse_children(src: &str, pos: &mut usize, parent: &mut XmlNode) {
    let bytes = src.as_bytes();
    while *pos < bytes.len() {
        let Some(rel_lt) = src[*pos..].find('<') else {
            parent.text.push_str(&src[*pos..]);
            *pos = bytes.len();
            return;
        };
        parent.text.push_str(&src[*pos..*pos + rel_lt]);
        *pos += rel_lt;

        if src[*pos..].starts_with("</") {
            if let Some(gt) = src[*pos..].find('>') {
                *pos += gt + 1;
            } else {
                *pos = bytes.len();
            }
            return;
        }
        if src[*pos..].starts_with("<?") || src[*pos..].starts_with("<!") {
            if let Some(gt) = src[*pos..].find('>') {
                *pos += gt + 1;
            } else {
                *pos = bytes.len();
            }
            continue;
        }

        let Some(gt) = src[*pos..].find('>') else {
            *pos = bytes.len();
            return;
        };
        let inside = src[*pos + 1..*pos + gt].trim();
        let self_closing = inside.ends_with('/');
        let raw_head = inside
            .trim_end_matches('/')
            .split_whitespace()
            .next()
            .unwrap_or("");
        let tag = raw_head
            .rsplit_once(':')
            .map(|(_, t)| t)
            .unwrap_or(raw_head)
            .to_string();
        *pos += gt + 1;

        let mut node = XmlNode {
            tag,
            ..Default::default()
        };
        if !self_closing {
            parse_children(src, pos, &mut node);
        }
        parent.children.push(node);
    }
}

pub fn expand_props(raw: &str, props: &FastMap<String, String>) -> String {
    let mut cur = raw.trim().to_string();
    for _ in 0..4 {
        let mut changed = false;
        let mut next = String::with_capacity(cur.len());
        let mut i = 0;
        while i < cur.len() {
            if cur[i..].starts_with("${") {
                if let Some(end) = cur[i + 2..].find('}') {
                    let key = &cur[i + 2..i + 2 + end];
                    if let Some(val) = props.get(key) {
                        next.push_str(val);
                        changed = true;
                        i += 2 + end + 1;
                        continue;
                    }
                }
            }
            let ch = cur[i..].chars().next().unwrap();
            next.push(ch);
            i += ch.len_utf8();
        }
        cur = next;
        if !changed {
            break;
        }
    }
    cur
}

pub fn maven_rel_path(group: &str, artifact: &str, version: &str, ext: &str) -> String {
    let gpath = group.replace('.', "/");
    format!("{gpath}/{artifact}/{version}/{artifact}-{version}.{ext}")
}

pub fn fetch_maven_url(repo: &str, rel_path: &str, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        ensure_dir(parent).map_err(|e| format!("Failed creating maven cache dir: {e}"))?;
    }
    let clean_repo = repo.trim_end_matches('/');
    let url = format!("{clean_repo}/{rel_path}");
    if let Some(local_dir) = url.strip_prefix("file://") {
        let src = Path::new(local_dir);
        if src.is_file() {
            fs::copy(src, dest).map_err(|e| format!("Failed copying local maven artifact: {e}"))?;
            return Ok(());
        }
        return Err(format!("Not found in local repo: {local_dir}"));
    }
    let out = Command::new("curl")
        .arg("-fsSL")
        .arg(&url)
        .arg("-o")
        .arg(dest)
        .output()
        .map_err(|e| format!("Failed spawning curl: {e}"))?;
    if !out.status.success() {
        return Err(format!("Failed downloading {url}"));
    }
    Ok(())
}

pub fn resolve_dependencies(
    k3_home: &Path,
    roots: &[(String, String)],
    repos: &[String],
) -> Result<Vec<MavenArtifact>, String> {
    let default_repos = if repos.is_empty() {
        vec!["https://repo1.maven.org/maven2".to_string()]
    } else {
        repos.to_vec()
    };

    let maven_dir = k3_home.join("maven");
    let mut visited: FastSet<String> = FastSet::default();
    let mut resolved = Vec::new();
    let mut queue: VecDeque<(String, String)> = roots.iter().cloned().collect();

    while let Some((coord, version)) = queue.pop_front() {
        if !visited.insert(coord.clone()) {
            continue;
        }
        let Some((group, artifact)) = coord.split_once(':') else {
            return Err(format!("Invalid Maven coordinate '{coord}' (expected group:artifact)"));
        };

        let jar_rel = maven_rel_path(group, artifact, &version, "jar");
        let pom_rel = maven_rel_path(group, artifact, &version, "pom");
        let jar_dest = maven_dir.join(&jar_rel);
        let pom_dest = maven_dir.join(&pom_rel);

        let mut used_repo = default_repos[0].clone();
        if !jar_dest.is_file() {
            let mut ok = false;
            for r in &default_repos {
                if fetch_maven_url(r, &jar_rel, &jar_dest).is_ok() {
                    used_repo = r.clone();
                    ok = true;
                    break;
                }
            }
            if !ok {
                return Err(format!("Unable to download {coord}:{version}"));
            }
        }

        // Parse POM for transitive compile dependencies if available
        if !pom_dest.is_file() {
            for r in &default_repos {
                if fetch_maven_url(r, &pom_rel, &pom_dest).is_ok() {
                    break;
                }
            }
        }
        if let Ok(pom_xml) = fs::read_to_string(&pom_dest) {
            let doc = parse_xml(&pom_xml);
            let mut props: FastMap<String, String> = FastMap::default();
            props.insert("project.groupId".to_string(), group.to_string());
            props.insert("project.artifactId".to_string(), artifact.to_string());
            props.insert("project.version".to_string(), version.clone());
            if let Some(pnode) = doc.child("properties") {
                for ch in &pnode.children {
                    props.insert(ch.tag.clone(), ch.text.trim().to_string());
                }
            }
            if let Some(deps_node) = doc.child("dependencies") {
                for dep in &deps_node.children {
                    if dep.tag != "dependency" {
                        continue;
                    }
                    let scope = dep.child_text("scope").unwrap_or("compile");
                    let optional = dep.child_text("optional").unwrap_or("false");
                    if scope != "compile" && scope != "runtime" || optional == "true" {
                        continue;
                    }
                    if let (Some(dg), Some(da), Some(dv)) = (
                        dep.child_text("groupId"),
                        dep.child_text("artifactId"),
                        dep.child_text("version"),
                    ) {
                        let eg = expand_props(dg, &props);
                        let ea = expand_props(da, &props);
                        let ev = expand_props(dv, &props);
                        if !ev.contains('$') && !ev.is_empty() {
                            let child_coord = format!("{eg}:{ea}");
                            if !visited.contains(&child_coord) {
                                queue.push_back((child_coord, ev));
                            }
                        }
                    }
                }
            }
        }

        let jar_bytes =
            fs::read(&jar_dest).map_err(|e| format!("Failed reading {}: {e}", jar_dest.display()))?;
        let sha = sha256_hex(&jar_bytes);
        resolved.push(MavenArtifact {
            coordinate: coord,
            version,
            jar_path: jar_dest,
            sha256: sha,
            repository: used_repo,
        });
    }

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xml_parser_handles_comments_and_namespaces() {
        let xml = r#"
            <?xml version="1.0"?>
            <!-- comment -->
            <mvn:project xmlns:mvn="http://maven.apache.org/POM/4.0.0">
                <mvn:groupId>org.demo</mvn:groupId>
                <mvn:properties>
                    <kotlin.version>2.4.21</kotlin.version>
                </mvn:properties>
            </mvn:project>
        "#;
        let doc = parse_xml(xml);
        assert_eq!(doc.tag, "project");
        assert_eq!(doc.child_text("groupId"), Some("org.demo"));
        let mut props = FastMap::default();
        props.insert("kotlin.version".to_string(), "2.4.21".to_string());
        assert_eq!(expand_props("${kotlin.version}", &props), "2.4.21");
    }
}
