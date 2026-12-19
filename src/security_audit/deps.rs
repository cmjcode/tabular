//! Pembaca lockfile untuk cek dependensi rentan (OSV). Murni: teks masuk,
//! daftar paket keluar. Tidak ada format TOML/YAML penuh; `Cargo.lock`,
//! `poetry.lock`, `pnpm-lock.yaml` dan `Gemfile.lock` dibaca per baris.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::model::Skipped;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Ecosystem {
    CratesIo,
    Npm,
    PyPI,
    Go,
    Packagist,
    RubyGems,
}

impl Ecosystem {
    /// Nama ekosistem di OSV.
    pub fn osv_name(self) -> &'static str {
        match self {
            Ecosystem::CratesIo => "crates.io",
            Ecosystem::Npm => "npm",
            Ecosystem::PyPI => "PyPI",
            Ecosystem::Go => "Go",
            Ecosystem::Packagist => "Packagist",
            Ecosystem::RubyGems => "RubyGems",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Package {
    pub ecosystem: Ecosystem,
    pub name: String,
    pub version: String,
    /// Path relatif lockfile.
    pub lockfile: String,
}

pub const MAX_PACKAGES: usize = 20_000;

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// Jenis lockfile dari nama file.
fn kind(rel: &str) -> Option<&'static str> {
    let name = file_name(rel);
    Some(match name {
        "Cargo.lock" => "cargo",
        "package-lock.json" | "npm-shrinkwrap.json" => "npm",
        "yarn.lock" => "yarn",
        "pnpm-lock.yaml" => "pnpm",
        "poetry.lock" => "poetry",
        "Pipfile.lock" => "pipfile",
        "go.sum" => "gosum",
        "composer.lock" => "composer",
        "Gemfile.lock" => "gemfile",
        n if n.starts_with("requirements") && n.ends_with(".txt") => "requirements",
        _ => return None,
    })
}

pub fn is_lockfile(rel: &str) -> bool {
    kind(rel).is_some()
}

/// Hasil parse satu lockfile: paket dan jumlah baris yang dilewati (hanya
/// `requirements*.txt`: baris tanpa versi pasti).
struct Parsed {
    pkgs: BTreeSet<(Ecosystem, String, String)>,
    unpinned: usize,
}

impl Parsed {
    fn new() -> Self {
        Self {
            pkgs: BTreeSet::new(),
            unpinned: 0,
        }
    }

    fn add(&mut self, eco: Ecosystem, name: &str, version: &str) {
        let (name, version) = (name.trim(), version.trim());
        if !name.is_empty() && !version.is_empty() {
            self.pkgs
                .insert((eco, name.to_string(), version.to_string()));
        }
    }
}

/// Nilai `key = "value"` (TOML sederhana).
fn toml_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = line.trim().strip_prefix(key)?.trim_start();
    let rest = rest.strip_prefix('=')?.trim();
    Some(rest.trim_matches('"'))
}

fn parse_cargo(text: &str, out: &mut Parsed) {
    // Blok [[package]]: name, version, source (tanpa source = anggota workspace).
    let mut flush = |name: &mut Option<String>, ver: &mut Option<String>, src: &mut bool| {
        if let (Some(n), Some(v), true) = (name.take(), ver.take(), *src) {
            out.add(Ecosystem::CratesIo, &n, &v);
        }
        *src = false;
    };
    let (mut name, mut ver, mut src) = (None, None, false);
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            flush(&mut name, &mut ver, &mut src);
            continue;
        }
        if let Some(v) = toml_value(t, "name") {
            name = Some(v.to_string());
        } else if let Some(v) = toml_value(t, "version") {
            ver = Some(v.to_string());
        } else if toml_value(t, "source").is_some() {
            src = true;
        }
    }
    flush(&mut name, &mut ver, &mut src);
}

/// Nama paket dari kunci `node_modules/...` (termasuk bersarang dan scoped).
fn npm_name_from_key(key: &str) -> Option<&str> {
    let idx = key.rfind("node_modules/")?;
    Some(&key[idx + "node_modules/".len()..])
}

fn parse_npm(text: &str, out: &mut Parsed) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    if let Some(pkgs) = v.get("packages").and_then(|p| p.as_object()) {
        for (key, meta) in pkgs {
            if meta.get("link").and_then(|l| l.as_bool()) == Some(true) {
                continue;
            }
            let Some(name) = npm_name_from_key(key) else {
                continue;
            };
            let name = meta.get("name").and_then(|n| n.as_str()).unwrap_or(name);
            if let Some(ver) = meta.get("version").and_then(|x| x.as_str()) {
                out.add(Ecosystem::Npm, name, ver);
            }
        }
        return Ok(());
    }
    fn walk(deps: &serde_json::Map<String, serde_json::Value>, out: &mut Parsed) {
        for (name, meta) in deps {
            if let Some(ver) = meta.get("version").and_then(|x| x.as_str()) {
                // Versi v1 bisa berupa URL/path untuk dependensi lokal.
                if !ver.contains(':') && !ver.contains('/') {
                    out.add(Ecosystem::Npm, name, ver);
                }
            }
            if let Some(inner) = meta.get("dependencies").and_then(|d| d.as_object()) {
                walk(inner, out);
            }
        }
    }
    if let Some(deps) = v.get("dependencies").and_then(|d| d.as_object()) {
        walk(deps, out);
    }
    Ok(())
}

/// Nama dari spesifikasi `name@range` (nama scoped diawali `@`).
fn name_before_at(spec: &str) -> &str {
    let s = spec.trim().trim_matches('"');
    let from = usize::from(s.starts_with('@'));
    match s[from..].find('@') {
        Some(i) => &s[..from + i],
        None => s,
    }
}

fn parse_yarn(text: &str, out: &mut Parsed) {
    let mut current: Vec<String> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') && line.trim_end().ends_with(':') {
            let header = line.trim_end().trim_end_matches(':');
            current = header
                .split(", ")
                .map(name_before_at)
                .filter(|n| !n.is_empty() && *n != "__metadata")
                .map(str::to_string)
                .collect();
            current.dedup();
            continue;
        }
        let t = line.trim();
        let ver = t
            .strip_prefix("version:")
            .or_else(|| t.strip_prefix("version "))
            .map(|v| v.trim().trim_matches('"'));
        if let (Some(ver), true) = (ver, line.starts_with("  ") && !line.starts_with("    ")) {
            for name in &current {
                out.add(Ecosystem::Npm, name, ver);
            }
        }
    }
}

/// Kunci paket pnpm: `/name@1.2.3`, `/name/1.2.3`, `name@1.2.3(peer)`,
/// `/@scope/name@1.2.3`.
fn pnpm_key(key: &str) -> Option<(String, String)> {
    let k = key.trim().trim_matches(|c| c == '\'' || c == '"');
    let k = k.strip_prefix('/').unwrap_or(k);
    let k = k.split('(').next().unwrap_or(k);
    let scoped = k.starts_with('@');
    let body = if scoped { &k[1..] } else { k };
    if let Some(i) = body.rfind('@') {
        let (name, ver) = (&body[..i], &body[i + 1..]);
        let name = if scoped {
            format!("@{name}")
        } else {
            name.to_string()
        };
        return Some((name, ver.to_string()));
    }
    // Bentuk lama `/name/1.2.3`.
    let i = k.rfind('/')?;
    let (name, ver) = (&k[..i], &k[i + 1..]);
    ver.chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
        .then(|| (name.to_string(), ver.to_string()))
}

fn parse_pnpm(text: &str, out: &mut Parsed) {
    let mut in_packages = false;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.trim().is_empty() {
            in_packages = line.trim_end() == "packages:";
            continue;
        }
        if !in_packages {
            continue;
        }
        // Kunci paket berada tepat dua spasi di bawah `packages:`.
        if line.starts_with("  ") && !line.starts_with("   ") && line.trim_end().ends_with(':') {
            let key = line.trim().trim_end_matches(':');
            if let Some((name, ver)) = pnpm_key(key) {
                out.add(Ecosystem::Npm, &name, &ver);
            }
        }
    }
}

/// Nama PyPI dinormalisasi (PEP 503): huruf kecil, `_`/`.` → `-`.
pub fn pypi_normalize(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut last_dash = false;
    for c in lower.chars() {
        if matches!(c, '-' | '_' | '.') {
            if !last_dash {
                out.push('-');
            }
            last_dash = true;
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    out
}

fn parse_requirements(text: &str, out: &mut Parsed) {
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('-') {
            continue;
        }
        let line = line.split(';').next().unwrap_or(line).trim();
        match line.split_once("==") {
            Some((name, ver)) if !ver.contains(['*', ',', '=']) => {
                let name = name.split('[').next().unwrap_or(name);
                out.add(Ecosystem::PyPI, &pypi_normalize(name), ver.trim());
            }
            _ => out.unpinned += 1,
        }
    }
}

fn parse_poetry(text: &str, out: &mut Parsed) {
    let (mut name, mut ver): (Option<String>, Option<String>) = (None, None);
    let mut in_pkg = false;
    let mut flush = |name: &mut Option<String>, ver: &mut Option<String>| {
        if let (Some(n), Some(v)) = (name.take(), ver.take()) {
            out.add(Ecosystem::PyPI, &pypi_normalize(&n), &v);
        }
    };
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_pkg {
                flush(&mut name, &mut ver);
            }
            in_pkg = t == "[[package]]";
            continue;
        }
        if !in_pkg {
            continue;
        }
        if let Some(v) = toml_value(t, "name") {
            name = Some(v.to_string());
        } else if let Some(v) = toml_value(t, "version") {
            ver = Some(v.to_string());
        }
    }
    if in_pkg {
        flush(&mut name, &mut ver);
    }
}

fn parse_pipfile(text: &str, out: &mut Parsed) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    for section in ["default", "develop"] {
        let Some(map) = v.get(section).and_then(|s| s.as_object()) else {
            continue;
        };
        for (name, meta) in map {
            if let Some(ver) = meta.get("version").and_then(|x| x.as_str())
                && let Some(ver) = ver.strip_prefix("==")
            {
                out.add(Ecosystem::PyPI, &pypi_normalize(name), ver);
            }
        }
    }
    Ok(())
}

fn parse_gosum(text: &str, out: &mut Parsed) {
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let (Some(module), Some(ver)) = (parts.next(), parts.next()) else {
            continue;
        };
        let ver = ver.strip_suffix("/go.mod").unwrap_or(ver);
        out.add(Ecosystem::Go, module, ver);
    }
}

fn parse_composer(text: &str, out: &mut Parsed) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    for section in ["packages", "packages-dev"] {
        for p in v
            .get(section)
            .and_then(|s| s.as_array())
            .into_iter()
            .flatten()
        {
            if let (Some(n), Some(ver)) = (
                p.get("name").and_then(|x| x.as_str()),
                p.get("version").and_then(|x| x.as_str()),
            ) {
                out.add(Ecosystem::Packagist, n, ver);
            }
        }
    }
    Ok(())
}

fn parse_gemfile(text: &str, out: &mut Parsed) {
    let mut in_specs = false;
    for line in text.lines() {
        let t = line.trim_end();
        if t.trim() == "specs:" {
            in_specs = true;
            continue;
        }
        if !t.starts_with(' ') {
            in_specs = false;
            continue;
        }
        // Hanya entri tingkat pertama (4 spasi), bukan dependensinya (6 spasi).
        if in_specs && t.starts_with("    ") && !t.starts_with("     ") {
            let entry = t.trim();
            if let Some((name, rest)) = entry.split_once(" (") {
                let ver = rest.trim_end_matches(')');
                // Sufiks platform: `1.13.1-x86_64-linux`.
                let ver = ver.split('-').next().unwrap_or(ver);
                out.add(Ecosystem::RubyGems, name, ver);
            }
        }
    }
}

/// `None` bila bukan lockfile yang dikenal. Paket unik per (ekosistem, nama, versi).
pub fn parse_lockfile(rel: &str, text: &str) -> Option<Vec<Package>> {
    parse_with_notes(rel, text).map(|r| r.map(|(p, _)| p).unwrap_or_default())
}

/// Seperti [`parse_lockfile`] tetapi mengembalikan error parser dan jumlah
/// baris requirements tanpa versi pasti.
fn parse_with_notes(rel: &str, text: &str) -> Option<Result<(Vec<Package>, usize), String>> {
    let k = kind(rel)?;
    let mut p = Parsed::new();
    let res = match k {
        "cargo" => {
            parse_cargo(text, &mut p);
            Ok(())
        }
        "npm" => parse_npm(text, &mut p),
        "yarn" => {
            parse_yarn(text, &mut p);
            Ok(())
        }
        "pnpm" => {
            parse_pnpm(text, &mut p);
            Ok(())
        }
        "requirements" => {
            parse_requirements(text, &mut p);
            Ok(())
        }
        "poetry" => {
            parse_poetry(text, &mut p);
            Ok(())
        }
        "pipfile" => parse_pipfile(text, &mut p),
        "gosum" => {
            parse_gosum(text, &mut p);
            Ok(())
        }
        "composer" => parse_composer(text, &mut p),
        "gemfile" => {
            parse_gemfile(text, &mut p);
            Ok(())
        }
        _ => Ok(()),
    };
    Some(res.map(|()| {
        let pkgs = p
            .pkgs
            .into_iter()
            .map(|(ecosystem, name, version)| Package {
                ecosystem,
                name,
                version,
                lockfile: rel.to_string(),
            })
            .collect();
        (pkgs, p.unpinned)
    }))
}

/// Semua lockfile ter-track (lewati `repo_scan::SKIP_DIRS`), dibaca dari disk.
pub fn collect(root: &Path, tracked: &[String]) -> (Vec<Package>, Vec<Skipped>) {
    let mut out: Vec<Package> = Vec::new();
    let mut skipped = Vec::new();
    let mut truncated = false;
    for rel in tracked {
        if rel
            .split('/')
            .any(|d| crate::repo_scan::SKIP_DIRS.contains(&d))
            || !is_lockfile(rel)
        {
            continue;
        }
        let path = root.join(rel);
        let text = match std::fs::metadata(&path) {
            Ok(m) if m.len() > 64 * 1024 * 1024 => {
                skipped.push(Skipped {
                    check: "CODE-DEP-001".into(),
                    target: rel.clone(),
                    reason: "lockfile over 64 MB was not read".into(),
                });
                continue;
            }
            _ => match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    skipped.push(Skipped {
                        check: "CODE-DEP-001".into(),
                        target: rel.clone(),
                        reason: format!("lockfile could not be read: {e}"),
                    });
                    continue;
                }
            },
        };
        match parse_with_notes(rel, &text) {
            Some(Ok((pkgs, unpinned))) => {
                if unpinned > 0 {
                    skipped.push(Skipped {
                        check: "CODE-DEP-001".into(),
                        target: rel.clone(),
                        reason: format!("{unpinned} unpinned requirements not checked"),
                    });
                }
                for p in pkgs {
                    if out.len() >= MAX_PACKAGES {
                        truncated = true;
                        break;
                    }
                    out.push(p);
                }
            }
            Some(Err(e)) => skipped.push(Skipped {
                check: "CODE-DEP-001".into(),
                target: rel.clone(),
                reason: format!("lockfile could not be parsed: {e}"),
            }),
            None => {}
        }
    }
    if truncated {
        skipped.push(Skipped {
            check: "CODE-DEP-001".into(),
            target: "lockfiles".into(),
            reason: format!("only the first {MAX_PACKAGES} packages were checked"),
        });
    }
    (out, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(rel: &str, text: &str) -> BTreeSet<(Ecosystem, String, String)> {
        parse_lockfile(rel, text)
            .expect("known lockfile")
            .into_iter()
            .map(|p| (p.ecosystem, p.name, p.version))
            .collect()
    }

    fn want(eco: Ecosystem, items: &[(&str, &str)]) -> BTreeSet<(Ecosystem, String, String)> {
        items
            .iter()
            .map(|(n, v)| (eco, n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn cargo_lock() {
        let text = r#"
version = 3

[[package]]
name = "myapp"
version = "0.1.0"
dependencies = ["serde"]

[[package]]
name = "serde"
version = "1.0.200"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "abc"

[[package]]
name = "regex"
version = "1.10.4"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;
        assert_eq!(
            set("Cargo.lock", text),
            want(
                Ecosystem::CratesIo,
                &[("serde", "1.0.200"), ("regex", "1.10.4")]
            )
        );
    }

    #[test]
    fn npm_v1_and_v3() {
        let v3 = r#"{"lockfileVersion":3,"packages":{
            "":{"name":"app","version":"1.0.0"},
            "node_modules/lodash":{"version":"4.17.20"},
            "node_modules/@scope/pkg":{"version":"2.0.0"},
            "node_modules/a/node_modules/lodash":{"version":"3.10.1"},
            "node_modules/local":{"link":true}}}"#;
        assert_eq!(
            set("web/package-lock.json", v3),
            want(
                Ecosystem::Npm,
                &[
                    ("lodash", "4.17.20"),
                    ("@scope/pkg", "2.0.0"),
                    ("lodash", "3.10.1")
                ]
            )
        );
        let v1 = r#"{"lockfileVersion":1,"dependencies":{
            "express":{"version":"4.17.1","dependencies":{"debug":{"version":"2.6.9"}}},
            "mine":{"version":"file:../mine"}}}"#;
        assert_eq!(
            set("package-lock.json", v1),
            want(Ecosystem::Npm, &[("express", "4.17.1"), ("debug", "2.6.9")])
        );
        assert!(parse_with_notes("package-lock.json", "{").unwrap().is_err());
    }

    #[test]
    fn yarn_v1_and_berry() {
        let v1 = r#"# yarn lockfile v1

"@babel/core@^7.0.0", "@babel/core@^7.1.0":
  version "7.1.2"
  dependencies:
    debug "^4.1.0"

lodash@^4.17.0:
  version "4.17.21"
"#;
        assert_eq!(
            set("yarn.lock", v1),
            want(
                Ecosystem::Npm,
                &[("@babel/core", "7.1.2"), ("lodash", "4.17.21")]
            )
        );
        let berry = r#"__metadata:
  version: 6

"left-pad@npm:^1.3.0":
  version: 1.3.0
  resolution: "left-pad@npm:1.3.0"
"#;
        assert_eq!(
            set("yarn.lock", berry),
            want(Ecosystem::Npm, &[("left-pad", "1.3.0")])
        );
    }

    #[test]
    fn pnpm() {
        let text = "lockfileVersion: '6.0'\n\ndependencies:\n  react:\n    specifier: ^18.0.0\n    version: 18.2.0\n\npackages:\n\n  /react@18.2.0:\n    resolution: {integrity: sha512-x}\n\n  /old/1.0.0:\n    dev: false\n\n  /@scope/pkg@2.1.0:\n    dev: true\n\n  styled@5.0.0(react@18.2.0):\n    dev: false\n";
        assert_eq!(
            set("pnpm-lock.yaml", text),
            want(
                Ecosystem::Npm,
                &[
                    ("react", "18.2.0"),
                    ("old", "1.0.0"),
                    ("@scope/pkg", "2.1.0"),
                    ("styled", "5.0.0")
                ]
            )
        );
    }

    #[test]
    fn requirements_pinned_only() {
        let text = "Django==4.2.1\nrequests[socks]==2.31.0 ; python_version > '3'\nflask>=2.0\n# comment\n-r base.txt\nnumpy\n";
        let parsed = parse_with_notes("requirements-dev.txt", text)
            .unwrap()
            .unwrap();
        let got: BTreeSet<_> = parsed
            .0
            .into_iter()
            .map(|p| (p.ecosystem, p.name, p.version))
            .collect();
        assert_eq!(
            got,
            want(
                Ecosystem::PyPI,
                &[("django", "4.2.1"), ("requests", "2.31.0")]
            )
        );
        assert_eq!(parsed.1, 2);
    }

    #[test]
    fn poetry_and_pipfile() {
        let poetry = "[[package]]\nname = \"Jinja2\"\nversion = \"3.1.2\"\n\n[package.dependencies]\nMarkupSafe = \">=2.0\"\n\n[[package]]\nname = \"markupsafe\"\nversion = \"2.1.3\"\n\n[metadata]\nlock-version = \"2.0\"\n";
        assert_eq!(
            set("poetry.lock", poetry),
            want(
                Ecosystem::PyPI,
                &[("jinja2", "3.1.2"), ("markupsafe", "2.1.3")]
            )
        );
        let pipfile = r#"{"_meta":{},"default":{"urllib3":{"version":"==1.26.5"}},"develop":{"pytest":{"version":"==7.0.0"}}}"#;
        assert_eq!(
            set("Pipfile.lock", pipfile),
            want(
                Ecosystem::PyPI,
                &[("urllib3", "1.26.5"), ("pytest", "7.0.0")]
            )
        );
    }

    #[test]
    fn go_sum_dedup() {
        let text = "github.com/gin-gonic/gin v1.9.0 h1:abc=\ngithub.com/gin-gonic/gin v1.9.0/go.mod h1:def=\ngolang.org/x/net v0.10.0/go.mod h1:x=\n";
        assert_eq!(
            set("go.sum", text),
            want(
                Ecosystem::Go,
                &[
                    ("github.com/gin-gonic/gin", "v1.9.0"),
                    ("golang.org/x/net", "v0.10.0")
                ]
            )
        );
    }

    #[test]
    fn composer() {
        let text = r#"{"packages":[{"name":"laravel/framework","version":"v10.0.0"}],"packages-dev":[{"name":"phpunit/phpunit","version":"9.6.0"}]}"#;
        assert_eq!(
            set("composer.lock", text),
            want(
                Ecosystem::Packagist,
                &[
                    ("laravel/framework", "v10.0.0"),
                    ("phpunit/phpunit", "9.6.0")
                ]
            )
        );
    }

    #[test]
    fn gemfile() {
        let text = "GEM\n  remote: https://rubygems.org/\n  specs:\n    nokogiri (1.13.1-x86_64-linux)\n      racc (~> 1.4)\n    rails (7.0.4)\n\nPLATFORMS\n  ruby\n";
        assert_eq!(
            set("Gemfile.lock", text),
            want(
                Ecosystem::RubyGems,
                &[("nokogiri", "1.13.1"), ("rails", "7.0.4")]
            )
        );
        assert!(parse_lockfile("Gemfile", "").is_none());
    }
}
