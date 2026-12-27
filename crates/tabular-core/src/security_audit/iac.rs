//! Aturan Dockerfile dan docker-compose (CODE-IAC-001..006). Murni: teks
//! masuk, [`CodeHit`] keluar; hit mengalir lewat loop `check_code` yang sama
//! (batas, fingerprint, aturan path tes). Referensi: CIS Docker Benchmark dan
//! OWASP Docker Security Cheat Sheet.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use super::code::{CodeHit, is_test_path, redact_line};
use crate::repo_setup::yaml::{self, Yaml};

static PIPE_TO_SHELL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:curl|wget)\b[^|;&]*\|\s*(?:sudo\s+)?(?:ba|z|da)?sh\b")
        .expect("regex valid")
});

fn file_name(rel: &str) -> String {
    rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase()
}

/// Dockerfile, `*.Dockerfile`, `Dockerfile.*`.
pub fn is_dockerfile(rel: &str) -> bool {
    let n = file_name(rel);
    n == "dockerfile" || n.ends_with(".dockerfile") || n.starts_with("dockerfile.")
}

/// File compose (nama yang sama dengan repository setup).
pub fn is_compose(rel: &str) -> bool {
    crate::repo_setup::compose::is_compose_file(&file_name(rel))
}

fn hit(check: &'static str, rel: &str, line: usize, text: &str, key: String) -> CodeHit {
    CodeHit {
        check,
        file: rel.to_string(),
        line: line.max(1) as u32,
        excerpt: redact_line(text),
        key,
        in_tests: is_test_path(rel),
        raised: false,
    }
}

/// Instruksi Dockerfile: (baris awal 1-based, teks gabungan sambungan `\`).
fn instructions(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur: Option<(usize, String)> = None;
    for (i, raw) in text.lines().enumerate() {
        let t = raw.trim();
        if cur.is_none() && (t.is_empty() || t.starts_with('#')) {
            continue;
        }
        if cur.is_some() && t.starts_with('#') {
            continue;
        }
        let (start, mut acc) = cur.take().unwrap_or((i + 1, String::new()));
        if let Some(body) = t.strip_suffix('\\') {
            acc.push_str(body.trim_end());
            acc.push(' ');
            cur = Some((start, acc));
        } else {
            acc.push_str(t);
            out.push((start, acc));
        }
    }
    if let Some(c) = cur {
        out.push(c);
    }
    out
}

/// Pisah `FROM [--platform=x] image [AS name]` → (image, alias).
fn parse_from(args: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = args
        .split_whitespace()
        .filter(|p| !p.starts_with("--"))
        .collect();
    let image = parts.first().copied().unwrap_or("").to_string();
    let alias = match parts.as_slice() {
        [_, as_kw, name, ..] if as_kw.eq_ignore_ascii_case("as") => Some(name.to_ascii_lowercase()),
        _ => None,
    };
    (image, alias)
}

fn is_root_user(user: &str) -> bool {
    let u = user.split(':').next().unwrap_or(user).trim();
    u.eq_ignore_ascii_case("root") || u == "0"
}

/// Image tidak dipin: tanpa tag atau `:latest`, dan tanpa digest.
fn unpinned(image: &str) -> bool {
    if image.contains("@sha256:") || image.contains('$') {
        return false;
    }
    let last = image.rsplit('/').next().unwrap_or(image);
    match last.split_once(':') {
        None => true,
        Some((_, tag)) => tag.eq_ignore_ascii_case("latest"),
    }
}

pub fn dockerfile_hits(rel: &str, text: &str) -> Vec<CodeHit> {
    let mut out = Vec::new();
    // Per stage: alias → USER terakhir (diwarisi stage yang FROM alias itu).
    let mut stage_user: HashMap<String, Option<String>> = HashMap::new();
    let mut final_from: Option<(usize, String)> = None;
    let mut user: Option<(usize, String)> = None;
    let mut alias: Option<String> = None;
    for (line, ins) in instructions(text) {
        let (kw, args) = ins
            .split_once(char::is_whitespace)
            .unwrap_or((ins.as_str(), ""));
        let args = args.trim();
        match kw.to_ascii_uppercase().as_str() {
            "FROM" => {
                if let Some(a) = alias.take() {
                    stage_user.insert(a, user.as_ref().map(|(_, u)| u.clone()));
                }
                let (image, new_alias) = parse_from(args);
                let lower = image.to_ascii_lowercase();
                let from_stage = stage_user.contains_key(&lower);
                user = if from_stage {
                    stage_user.get(&lower).cloned().flatten().map(|u| (line, u))
                } else {
                    None
                };
                if !from_stage && lower != "scratch" && unpinned(&image) {
                    out.push(hit("CODE-IAC-003", rel, line, &ins, lower.clone()));
                }
                alias = new_alias;
                final_from = Some((line, ins.clone()));
            }
            "USER" => user = Some((line, args.to_string())),
            "RUN" if PIPE_TO_SHELL.is_match(args) => {
                out.push(hit(
                    "CODE-IAC-002",
                    rel,
                    line,
                    &ins,
                    ins.to_ascii_lowercase(),
                ));
            }
            "ADD" => {
                let lower = args.to_ascii_lowercase();
                if lower.contains("http://") || lower.contains("https://") {
                    out.push(hit("CODE-IAC-002", rel, line, &ins, lower));
                }
            }
            _ => {}
        }
    }
    if let Some((from_line, from_text)) = final_from {
        match &user {
            None => out.push(hit(
                "CODE-IAC-001",
                rel,
                from_line,
                &from_text,
                "final stage".into(),
            )),
            Some((line, u)) if is_root_user(u) => out.push(hit(
                "CODE-IAC-001",
                rel,
                *line,
                &format!("USER {u}"),
                "final stage".into(),
            )),
            _ => {}
        }
    }
    out
}

/// Baris pertama (1-based) yang memuat `needle` setelah baris service; 1 bila tidak ada.
fn line_of(lines: &[&str], service: &str, needle: &str) -> usize {
    let start = lines
        .iter()
        .position(|l| {
            let t = l.trim();
            t.trim_matches(|c| c == '"' || c == '\'')
                .starts_with(&format!("{service}:"))
                || t.starts_with(&format!("\"{service}\":"))
                || t.starts_with(&format!("'{service}':"))
        })
        .unwrap_or(0);
    lines
        .iter()
        .enumerate()
        .skip(start)
        .find(|(_, l)| l.contains(needle))
        .map(|(i, _)| i + 1)
        .unwrap_or(1)
}

fn truthy(v: Option<&Yaml>) -> bool {
    v.and_then(Yaml::as_str)
        .is_some_and(|s| s.trim().eq_ignore_ascii_case("true"))
}

/// Port tanpa IP host (atau dengan 0.0.0.0) dari entri `ports` bentuk pendek.
fn published_on_all(entry: &str) -> bool {
    let e = entry.trim().trim_matches(|c| c == '"' || c == '\'');
    let e = e.split('/').next().unwrap_or(e);
    if e.starts_with('[') {
        return e.starts_with("[::]");
    }
    let parts: Vec<&str> = e.split(':').collect();
    match parts.len() {
        0..=2 => true,
        _ => parts[0].trim() == "0.0.0.0" || parts[0].trim().is_empty(),
    }
}

pub fn compose_hits(rel: &str, text: &str) -> Vec<CodeHit> {
    let doc = yaml::parse(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    for (name, svc) in doc.get("services").map(Yaml::as_map).unwrap_or_default() {
        let mut push = |check: &'static str, needle: &str, what: &str, key: &str| {
            let line = line_of(&lines, name, needle);
            let excerpt = lines
                .get(line - 1)
                .map(|l| l.to_string())
                .unwrap_or_else(|| format!("{name}: {what}"));
            out.push(hit(check, rel, line, &excerpt, format!("{name}:{key}")));
        };
        if truthy(svc.get("privileged")) {
            push(
                "CODE-IAC-004",
                "privileged",
                "privileged: true",
                "privileged",
            );
        }
        for key in ["network_mode", "pid"] {
            if svc
                .get(key)
                .and_then(Yaml::as_str)
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("host"))
            {
                push("CODE-IAC-004", key, &format!("{key}: host"), key);
            }
        }
        for cap in svc.get("cap_add").map(Yaml::as_list).unwrap_or_default() {
            let c = cap.as_str().unwrap_or_default().trim().to_ascii_uppercase();
            let c = c.trim_start_matches("CAP_").to_string();
            if c == "ALL" || c == "SYS_ADMIN" {
                push(
                    "CODE-IAC-004",
                    &c,
                    &format!("cap_add: {c}"),
                    &format!("cap_add {c}"),
                );
            }
        }
        for vol in svc.get("volumes").map(Yaml::as_list).unwrap_or_default() {
            let source = match vol {
                Yaml::Str(s) => s.split(':').next().unwrap_or("").trim().to_string(),
                m @ Yaml::Map(_) => m
                    .get("source")
                    .and_then(Yaml::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                _ => String::new(),
            };
            if source.trim_matches(|c| c == '"' || c == '\'') == "/var/run/docker.sock" {
                push(
                    "CODE-IAC-005",
                    "docker.sock",
                    "/var/run/docker.sock",
                    "docker.sock",
                );
            }
        }
        let image = svc.get("image").and_then(Yaml::as_str).unwrap_or_default();
        if crate::repo_setup::compose::image_type(image).is_some() {
            for port in svc.get("ports").map(Yaml::as_list).unwrap_or_default() {
                let (open, label) = match port {
                    Yaml::Str(s) => (published_on_all(s), s.trim().to_string()),
                    m @ Yaml::Map(_) => {
                        let host_ip = m.get("host_ip").and_then(Yaml::as_str).unwrap_or("");
                        let published = m
                            .get("published")
                            .and_then(Yaml::as_str)
                            .unwrap_or("")
                            .to_string();
                        (
                            host_ip.trim().is_empty() || host_ip.trim() == "0.0.0.0",
                            published,
                        )
                    }
                    _ => (false, String::new()),
                };
                if open {
                    let needle = label.trim_matches(|c| c == '"' || c == '\'').to_string();
                    let needle = if needle.is_empty() {
                        "ports".to_string()
                    } else {
                        needle
                    };
                    push(
                        "CODE-IAC-006",
                        &needle,
                        &format!("ports: {label}"),
                        &format!("port {label}"),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checks(hits: &[CodeHit]) -> Vec<&str> {
        hits.iter().map(|h| h.check).collect()
    }

    #[test]
    fn names_recognised() {
        assert!(is_dockerfile("Dockerfile"));
        assert!(is_dockerfile("svc/api.Dockerfile"));
        assert!(is_dockerfile("Dockerfile.prod"));
        assert!(!is_dockerfile("docker/README.md"));
        assert!(is_compose("deploy/docker-compose.yml"));
        assert!(is_compose("compose.yaml"));
    }

    #[test]
    fn root_user() {
        let pos = dockerfile_hits("Dockerfile", "FROM node:20\nRUN npm ci\n");
        assert_eq!(checks(&pos), vec!["CODE-IAC-001"]);
        let root = dockerfile_hits("Dockerfile", "FROM node:20\nUSER app\nUSER root\n");
        assert_eq!(checks(&root), vec!["CODE-IAC-001"]);
        assert_eq!(root[0].line, 3);
        let multi = "FROM golang:1.22 AS build\nRUN go build\nFROM debian:12-slim\nCOPY --from=build /a /a\nUSER app\n";
        assert!(dockerfile_hits("Dockerfile", multi).is_empty());
        let inherit = "FROM node:20 AS base\nUSER node\nFROM base\nCMD [\"node\"]\n";
        assert!(dockerfile_hits("Dockerfile", inherit).is_empty());
    }

    #[test]
    fn remote_script() {
        let pos = dockerfile_hits(
            "Dockerfile",
            "FROM alpine:3.20\nRUN curl -fsSL https://x.test/i.sh \\\n  | sh\nADD https://x.test/a.tgz /a\nUSER app\n",
        );
        assert_eq!(checks(&pos), vec!["CODE-IAC-002", "CODE-IAC-002"]);
        assert_eq!(pos[0].line, 2);
        let neg = dockerfile_hits(
            "Dockerfile",
            "FROM alpine:3.20\nRUN curl -fsSL -o /tmp/i.sh https://x.test/i.sh && sha256sum -c sums\nADD ./a /a\nUSER app\n",
        );
        assert!(neg.is_empty(), "{neg:?}");
    }

    #[test]
    fn unpinned_base_image() {
        let pos = dockerfile_hits("Dockerfile", "FROM node\nUSER app\n");
        assert_eq!(checks(&pos), vec!["CODE-IAC-003"]);
        let latest = dockerfile_hits(
            "Dockerfile",
            "FROM --platform=linux/amd64 node:latest\nUSER app\n",
        );
        assert_eq!(checks(&latest), vec!["CODE-IAC-003"]);
        let neg = dockerfile_hits(
            "Dockerfile",
            "FROM registry.local:5000/node:20\nFROM node@sha256:abcd\nFROM scratch\nUSER 1000\n",
        );
        assert!(neg.is_empty(), "{neg:?}");
    }

    #[test]
    fn host_privileges() {
        let pos = compose_hits(
            "docker-compose.yml",
            "services:\n  app:\n    image: myapp:1\n    privileged: true\n    network_mode: host\n    cap_add:\n      - SYS_ADMIN\n",
        );
        assert_eq!(
            checks(&pos),
            vec!["CODE-IAC-004", "CODE-IAC-004", "CODE-IAC-004"]
        );
        assert_eq!(pos[0].line, 4);
        let neg = compose_hits(
            "docker-compose.yml",
            "services:\n  app:\n    image: myapp:1\n    privileged: false\n    cap_add:\n      - NET_BIND_SERVICE\n",
        );
        assert!(neg.is_empty(), "{neg:?}");
    }

    #[test]
    fn docker_socket() {
        let pos = compose_hits(
            "compose.yaml",
            "services:\n  agent:\n    image: agent:1\n    volumes:\n      - /var/run/docker.sock:/var/run/docker.sock\n",
        );
        assert_eq!(checks(&pos), vec!["CODE-IAC-005"]);
        assert_eq!(pos[0].line, 5);
        let neg = compose_hits(
            "compose.yaml",
            "services:\n  agent:\n    image: agent:1\n    volumes:\n      - ./data:/data\n",
        );
        assert!(neg.is_empty());
    }

    #[test]
    fn database_port_on_all_interfaces() {
        let pos = compose_hits(
            "docker-compose.yml",
            "services:\n  db:\n    image: postgres:16\n    ports:\n      - \"5432:5432\"\n",
        );
        assert_eq!(checks(&pos), vec!["CODE-IAC-006"]);
        assert_eq!(pos[0].line, 5);
        let local = compose_hits(
            "docker-compose.yml",
            "services:\n  db:\n    image: postgres:16\n    ports: [\"127.0.0.1:5432:5432\"]\n",
        );
        assert!(local.is_empty(), "{local:?}");
        let app = compose_hits(
            "docker-compose.yml",
            "services:\n  web:\n    image: nginx:1\n    ports:\n      - \"80:80\"\n",
        );
        assert!(app.is_empty());
    }
}
