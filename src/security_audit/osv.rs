//! Pencocokan paket dengan rekaman kerentanan OSV (format
//! https://ossf.github.io/osv-schema/). Sumber: basis data OSV lokal
//! (folder JSON atau arsip `all.zip`) atau OSV.dev online (opt-in).
//! Yang dikirim ke OSV.dev hanya (ekosistem, nama, versi).

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::deps::{Ecosystem, Package, pypi_normalize};
use super::model::Severity;

/// Satu kerentanan yang mengenai sebuah paket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Vuln {
    pub id: String,
    pub aliases: Vec<String>,
    pub summary: String,
    pub severity: Severity,
    /// Versi perbaikan dari rentang OSV.
    pub fixed: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OsvAnswer {
    /// (indeks paket, kerentanan)
    pub found: Vec<(usize, Vuln)>,
    /// Indeks paket yang tidak bisa dicek.
    pub unchecked: Vec<usize>,
    /// Alasan untuk `unchecked`, mis. "OSV.dev not reachable".
    pub note: Option<String>,
    /// Jawaban dari cache: umur tertua dalam hari.
    pub cache_age_days: Option<u32>,
}

/// Sumber jawaban OSV (online, offline, atau palsu di tes).
pub trait OsvSource: Sync {
    fn lookup(&self, pkgs: &[Package], cancel: &AtomicBool) -> OsvAnswer;
    /// "online" atau "offline", untuk kalimat "Scope and method".
    fn mode(&self) -> &'static str {
        "offline"
    }
}

/// Severity dari rekaman OSV: `database_specific.severity` (GHSA
/// LOW/MODERATE/HIGH/CRITICAL), id `MAL-` → Critical, selain itu Medium.
pub fn severity_of(record: &Value) -> Severity {
    let id = record.get("id").and_then(Value::as_str).unwrap_or("");
    if id.starts_with("MAL-") {
        return Severity::Critical;
    }
    let declared = record
        .get("database_specific")
        .and_then(|d| d.get("severity"))
        .and_then(Value::as_str)
        .or_else(|| {
            record
                .get("affected")
                .and_then(Value::as_array)
                .and_then(|a| {
                    a.iter()
                        .find_map(|x| x.get("database_specific")?.get("severity")?.as_str())
                })
        });
    match declared.map(|s| s.trim().to_ascii_uppercase()).as_deref() {
        Some("LOW") => Severity::Low,
        Some("MODERATE") | Some("MEDIUM") => Severity::Medium,
        Some("HIGH") => Severity::High,
        Some("CRITICAL") => Severity::Critical,
        _ => Severity::Medium,
    }
}

/// Nama paket untuk perbandingan per ekosistem.
fn norm_name(eco: Ecosystem, name: &str) -> String {
    match eco {
        Ecosystem::PyPI => pypi_normalize(name),
        Ecosystem::Packagist => name.trim().to_ascii_lowercase(),
        _ => name.trim().to_string(),
    }
}

/// Ekosistem OSV (`"PyPI"`, `"npm"`, …) tanpa akhiran rilis (`"Debian:11"`).
fn eco_matches(record_eco: &str, eco: Ecosystem) -> bool {
    record_eco.split(':').next().unwrap_or("") == eco.osv_name()
}

/// Versi semver longgar: awalan `v` dibuang, `1.2` → `1.2.0`.
fn loose_semver(v: &str) -> Option<semver::Version> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    if let Ok(x) = semver::Version::parse(v) {
        return Some(x);
    }
    let parts: Vec<&str> = v.split('.').collect();
    if (1..3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    {
        let mut padded = parts.join(".");
        for _ in parts.len()..3 {
            padded.push_str(".0");
        }
        return semver::Version::parse(&padded).ok();
    }
    None
}

fn same_version(a: &str, b: &str) -> bool {
    let strip = |s: &str| s.trim().trim_start_matches('v').to_string();
    a.trim() == b.trim() || strip(a) == strip(b)
}

/// Rentang terkena: (awal inklusif; None = sejak awal, akhir, akhir inklusif?).
fn in_ranges(ranges: &[Value], v: &semver::Version) -> Option<bool> {
    let mut comparable = false;
    for r in ranges {
        let kind = r.get("type").and_then(Value::as_str).unwrap_or("");
        if kind != "SEMVER" && kind != "ECOSYSTEM" {
            continue;
        }
        let mut start: Option<Option<semver::Version>> = None;
        let hit = |start: &Option<semver::Version>, end: Option<(&semver::Version, bool)>| {
            let after_start = start.as_ref().is_none_or(|s| v >= s);
            let before_end = match end {
                None => true,
                Some((e, inclusive)) => {
                    if inclusive {
                        v <= e
                    } else {
                        v < e
                    }
                }
            };
            after_start && before_end
        };
        for ev in r
            .get("events")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(i) = ev.get("introduced").and_then(Value::as_str) {
                comparable = true;
                start = Some(if i == "0" { None } else { loose_semver(i) });
                if i != "0" && start.as_ref().is_some_and(Option::is_none) {
                    // Batas bukan semver: rentang ini tidak bisa dibandingkan.
                    start = None;
                    comparable = false;
                }
            } else if let Some(f) = ev.get("fixed").and_then(Value::as_str) {
                if let (Some(s), Some(e)) = (start.take(), loose_semver(f)) {
                    if hit(&s, Some((&e, false))) {
                        return Some(true);
                    }
                }
            } else if let Some(l) = ev.get("last_affected").and_then(Value::as_str) {
                if let (Some(s), Some(e)) = (start.take(), loose_semver(l)) {
                    if hit(&s, Some((&e, true))) {
                        return Some(true);
                    }
                }
            }
        }
        if let Some(s) = start {
            if hit(&s, None) {
                return Some(true);
            }
        }
    }
    comparable.then_some(false)
}

/// Bagian `affected[]` rekaman untuk paket ini.
fn affected_entries<'a>(record: &'a Value, pkg: &Package) -> Vec<&'a Value> {
    let want = norm_name(pkg.ecosystem, &pkg.name);
    record
        .get("affected")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|a| {
            let p = a.get("package");
            let eco = p
                .and_then(|p| p.get("ecosystem"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = p
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            eco_matches(eco, pkg.ecosystem) && norm_name(pkg.ecosystem, name) == want
        })
        .collect()
}

/// Paket terkena: cocok `affected[].package` (nama dinormalisasi per
/// ekosistem: PyPI lower-case dengan `-`/`_`/`.` disamakan) dan versi ada di
/// `versions`, atau di dalam rentang `SEMVER`/`ECOSYSTEM`
/// (introduced/fixed/last_affected) bila versinya semver yang valid.
pub fn affects(record: &Value, pkg: &Package) -> bool {
    affects_detail(record, pkg) == Some(true)
}

/// `Some(true)` terkena, `Some(false)` tidak, `None` = tidak bisa dibandingkan
/// (tanpa daftar `versions` dan versi bukan semver).
fn affects_detail(record: &Value, pkg: &Package) -> Option<bool> {
    let entries = affected_entries(record, pkg);
    if entries.is_empty() {
        return Some(false);
    }
    let parsed = loose_semver(&pkg.version);
    let mut undecided = false;
    for a in entries {
        let versions = a.get("versions").and_then(Value::as_array);
        if versions
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|v| same_version(v, &pkg.version))
        {
            return Some(true);
        }
        let ranges = a
            .get("ranges")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match &parsed {
            Some(v) => match in_ranges(ranges, v) {
                Some(true) => return Some(true),
                Some(false) => {}
                None => undecided |= versions.is_none(),
            },
            None => undecided |= versions.is_none() && !ranges.is_empty(),
        }
    }
    if undecided { None } else { Some(false) }
}

pub fn vuln_from(record: &Value) -> Vuln {
    let s = |k: &str| {
        record
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let summary = {
        let sum = s("summary");
        if sum.trim().is_empty() {
            s("details").lines().next().unwrap_or("").trim().to_string()
        } else {
            sum
        }
    };
    let mut fixed: Vec<String> = Vec::new();
    for a in record
        .get("affected")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for r in a
            .get("ranges")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            for ev in r
                .get("events")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(f) = ev.get("fixed").and_then(Value::as_str)
                    && !fixed.iter().any(|x| x == f)
                {
                    fixed.push(f.to_string());
                }
            }
        }
    }
    Vuln {
        id: s("id"),
        aliases: record
            .get("aliases")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        summary,
        severity: severity_of(record),
        fixed,
    }
}

/// Catatan untuk paket yang versinya tidak bisa dibandingkan secara offline.
pub const NOT_COMPARABLE: &str = "version not comparable offline";

/// Cocokkan paket dengan rekaman yang sudah terkumpul.
pub(crate) fn match_records(pkgs: &[Package], records: &[Value]) -> OsvAnswer {
    let mut by_name: HashMap<(Ecosystem, String), Vec<&Value>> = HashMap::new();
    let wanted: HashSet<(Ecosystem, String)> = pkgs
        .iter()
        .map(|p| (p.ecosystem, norm_name(p.ecosystem, &p.name)))
        .collect();
    for r in records {
        for a in r
            .get("affected")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let p = a.get("package");
            let eco = p
                .and_then(|p| p.get("ecosystem"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let name = p
                .and_then(|p| p.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            for (e, n) in wanted.iter().filter(|(e, _)| eco_matches(eco, *e)) {
                if &norm_name(*e, name) == n {
                    let list = by_name.entry((*e, n.clone())).or_default();
                    if !list.iter().any(|x| std::ptr::eq(*x, r)) {
                        list.push(r);
                    }
                }
            }
        }
    }
    let mut ans = OsvAnswer::default();
    for (i, p) in pkgs.iter().enumerate() {
        let key = (p.ecosystem, norm_name(p.ecosystem, &p.name));
        let mut undecided = false;
        for r in by_name.get(&key).into_iter().flatten() {
            match affects_detail(r, p) {
                Some(true) => ans.found.push((i, vuln_from(r))),
                Some(false) => {}
                None => undecided = true,
            }
        }
        if undecided && !ans.found.iter().any(|(j, _)| *j == i) {
            ans.unchecked.push(i);
        }
    }
    if !ans.unchecked.is_empty() {
        ans.note = Some(NOT_COMPARABLE.into());
    }
    ans
}

/// Basis data OSV lokal: folder berisi `*.json`, arsip ekosistem `all.zip`
/// (dump resmi OSV per ekosistem), atau path arsip itu langsung. Hanya
/// rekaman untuk paket yang ditanyakan yang disimpan di memori.
pub struct OfflineOsv {
    pub path: PathBuf,
}

/// Rekaman yang menyebut salah satu nama paket di `names` (cek cepat teks
/// sebelum parse JSON).
fn keep_record(text: &str, names: &HashSet<String>) -> Option<Value> {
    if !names.iter().any(|n| text.contains(n.as_str())) {
        return None;
    }
    serde_json::from_str(text).ok()
}

fn read_zip(
    path: &Path,
    names: &HashSet<String>,
    cancel: &AtomicBool,
    out: &mut Vec<Value>,
) -> Result<(), String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("{}: {e}", path.display()))?;
    for i in 0..archive.len() {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        let Ok(mut entry) = archive.by_index(i) else {
            continue;
        };
        if !entry.name().ends_with(".json") || entry.size() > 16 * 1024 * 1024 {
            continue;
        }
        let mut text = String::new();
        if entry.read_to_string(&mut text).is_ok()
            && let Some(v) = keep_record(&text, names)
        {
            out.push(v);
        }
    }
    Ok(())
}

impl OfflineOsv {
    /// Semua rekaman yang mungkin relevan untuk `pkgs`.
    fn records(&self, pkgs: &[Package], cancel: &AtomicBool) -> Result<Vec<Value>, String> {
        // Nama mentah dan ternormalisasi, untuk saringan teks.
        let names: HashSet<String> = pkgs
            .iter()
            .flat_map(|p| [p.name.clone(), norm_name(p.ecosystem, &p.name)])
            .collect();
        let mut out = Vec::new();
        let p = &self.path;
        if p.is_file() {
            read_zip(p, &names, cancel, &mut out)?;
            return Ok(out);
        }
        let entries = std::fs::read_dir(p).map_err(|e| format!("{}: {e}", p.display()))?;
        for entry in entries.flatten() {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            let path = entry.path();
            match path.extension().and_then(|e| e.to_str()) {
                Some("json") => {
                    if let Ok(text) = std::fs::read_to_string(&path)
                        && let Some(v) = keep_record(&text, &names)
                    {
                        out.push(v);
                    }
                }
                Some("zip") => read_zip(&path, &names, cancel, &mut out)?,
                _ => {}
            }
        }
        Ok(out)
    }
}

impl OsvSource for OfflineOsv {
    fn lookup(&self, pkgs: &[Package], cancel: &AtomicBool) -> OsvAnswer {
        match self.records(pkgs, cancel) {
            Ok(records) => match_records(pkgs, &records),
            Err(e) => OsvAnswer {
                unchecked: (0..pkgs.len()).collect(),
                note: Some(format!("offline OSV database could not be read ({e})")),
                ..Default::default()
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn pkg(eco: Ecosystem, name: &str, version: &str) -> Package {
        Package {
            ecosystem: eco,
            name: name.into(),
            version: version.into(),
            lockfile: "package-lock.json".into(),
        }
    }

    fn ghsa_versions() -> Value {
        json!({
            "id": "GHSA-aaaa-bbbb-cccc",
            "aliases": ["CVE-2024-0001"],
            "summary": "Prototype pollution in lodash",
            "database_specific": {"severity": "HIGH"},
            "affected": [{
                "package": {"ecosystem": "npm", "name": "lodash"},
                "versions": ["4.17.19", "4.17.20"],
                "ranges": [{"type": "SEMVER", "events": [{"introduced": "0"}, {"fixed": "4.17.21"}]}]
            }]
        })
    }

    fn semver_only() -> Value {
        json!({
            "id": "GHSA-dddd-eeee-ffff",
            "summary": "Bug in django",
            "database_specific": {"severity": "MODERATE"},
            "affected": [{
                "package": {"ecosystem": "PyPI", "name": "django"},
                "ranges": [{"type": "ECOSYSTEM", "events": [{"introduced": "1.0.0"}, {"fixed": "1.2.4"}]}]
            }]
        })
    }

    fn malware() -> Value {
        json!({
            "id": "MAL-2024-1",
            "summary": "Malicious package",
            "affected": [{"package": {"ecosystem": "npm", "name": "evil"}, "versions": ["1.0.0"]}]
        })
    }

    #[test]
    fn matches_explicit_versions_and_semver_ranges() {
        let r = semver_only();
        assert!(affects(&r, &pkg(Ecosystem::PyPI, "Django", "1.2.3")));
        assert!(!affects(&r, &pkg(Ecosystem::PyPI, "django", "1.2.4")));
        assert!(!affects(&r, &pkg(Ecosystem::PyPI, "django", "0.9.0")));
        assert!(!affects(&r, &pkg(Ecosystem::Npm, "django", "1.2.3")));
        let g = ghsa_versions();
        assert!(affects(&g, &pkg(Ecosystem::Npm, "lodash", "4.17.20")));
        assert!(affects(&g, &pkg(Ecosystem::Npm, "lodash", "4.0.0")));
        assert!(!affects(&g, &pkg(Ecosystem::Npm, "lodash", "4.17.21")));
        // Versi bukan semver tanpa daftar versions: tidak bisa dibandingkan.
        let ans = match_records(&[pkg(Ecosystem::PyPI, "django", "2.0rc1")], &[r.clone()]);
        assert!(ans.found.is_empty());
        assert_eq!(ans.unchecked, vec![0]);
        assert_eq!(ans.note.as_deref(), Some(NOT_COMPARABLE));
        let v = vuln_from(&g);
        assert_eq!(v.fixed, vec!["4.17.21"]);
        assert_eq!(v.aliases, vec!["CVE-2024-0001"]);
    }

    #[test]
    fn severity_mapping() {
        assert_eq!(severity_of(&ghsa_versions()), Severity::High);
        assert_eq!(severity_of(&semver_only()), Severity::Medium);
        assert_eq!(severity_of(&malware()), Severity::Critical);
        assert_eq!(severity_of(&json!({"id": "OSV-1"})), Severity::Medium);
        assert_eq!(
            severity_of(&json!({"id": "X", "database_specific": {"severity": "low"}})),
            Severity::Low
        );
        assert_eq!(
            severity_of(&json!({"id": "X", "database_specific": {"severity": "CRITICAL"}})),
            Severity::Critical
        );
    }

    #[test]
    fn offline_db_from_dir_and_zip() {
        let dir = std::env::temp_dir().join(format!("tabular-osv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("json")).unwrap();
        std::fs::write(dir.join("json/a.json"), ghsa_versions().to_string()).unwrap();
        std::fs::write(dir.join("json/b.json"), malware().to_string()).unwrap();
        let zip_path = dir.join("all.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut w = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            for (name, rec) in [("a.json", ghsa_versions()), ("b.json", malware())] {
                w.start_file(name, opts).unwrap();
                std::io::Write::write_all(&mut w, rec.to_string().as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        let pkgs = vec![
            pkg(Ecosystem::Npm, "lodash", "4.17.20"),
            pkg(Ecosystem::Npm, "evil", "1.0.0"),
            pkg(Ecosystem::Npm, "safe", "1.0.0"),
        ];
        let cancel = AtomicBool::new(false);
        let from_dir = OfflineOsv {
            path: dir.join("json"),
        }
        .lookup(&pkgs, &cancel);
        let from_zip = OfflineOsv { path: zip_path }.lookup(&pkgs, &cancel);
        let ids = |a: &OsvAnswer| {
            let mut v: Vec<(usize, String)> =
                a.found.iter().map(|(i, v)| (*i, v.id.clone())).collect();
            v.sort();
            v
        };
        assert_eq!(
            ids(&from_dir),
            vec![
                (0, "GHSA-aaaa-bbbb-cccc".to_string()),
                (1, "MAL-2024-1".to_string())
            ]
        );
        assert_eq!(ids(&from_dir), ids(&from_zip));
        assert!(from_dir.unchecked.is_empty());
        let missing = OfflineOsv {
            path: dir.join("nope"),
        }
        .lookup(&pkgs, &cancel);
        assert_eq!(missing.unchecked.len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
