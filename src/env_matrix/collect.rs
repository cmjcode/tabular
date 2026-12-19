//! Kumpulkan sumber variabel: environment project (secret lewat `lookup`,
//! hanya untuk sidik) dan file `.env*` di repository project. File template
//! (`.env.example`) menjadi kolom "Expected", bukan environment.
//!
//! I/O (baca file, keychain): jalankan di thread latar.

use std::path::{Path, PathBuf};

use super::{Fingerprint, Salt};
use crate::connection_env::Environment;
use crate::project::{Project, secret_name};
use crate::repo_setup::env_files;

/// Batas kedalaman folder saat mencari file `.env*`.
const MAX_DEPTH: usize = 5;
/// File `.env` lebih besar dari ini dilewati.
const MAX_FILE_BYTES: u64 = 512 * 1024;
/// Panjang pratinjau nilai biasa.
pub const PREVIEW_CHARS: usize = 120;
/// Folder yang tidak ditelusuri.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "vendor",
    "target",
    "dist",
    "build",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
];
/// Penanda nama file template.
const TEMPLATE_MARKERS: &[&str] = &["example", "sample", "template", "dist", "defaults", "tpl"];

/// Asal satu kolom matriks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SourceKind {
    /// Environment project (bisa ditulis).
    Project { env: String },
    /// File `.env*` di repository (baca saja).
    File { repo: PathBuf, rel: String },
    /// Template `.env.example` (kunci yang diharapkan).
    Template { repo: PathBuf, rel: String },
}

impl SourceKind {
    /// Path absolut file sumber.
    pub fn file_path(&self) -> Option<PathBuf> {
        match self {
            SourceKind::File { repo, rel } | SourceKind::Template { repo, rel } => {
                Some(repo.join(rel))
            }
            SourceKind::Project { .. } => None,
        }
    }
}

/// Satu variabel dari sumber, tanpa nilai secret.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceVar {
    /// Kunci seperti tertulis.
    pub key: String,
    /// Sidik nilai; `None` bila nilai kosong atau secret tidak terbaca.
    pub fingerprint: Option<Fingerprint>,
    pub empty: bool,
    /// Ditandai secret (project) atau terlihat seperti secret (file).
    pub secret: bool,
    /// Nilai secret project tidak ada di keychain.
    pub unreadable: bool,
    /// Pratinjau nilai biasa (bukan secret), dipotong.
    pub preview: Option<String>,
}

/// Satu kolom sumber.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvSource {
    pub kind: SourceKind,
    /// Nama environment (`Production`, ...) atau "Expected" untuk template.
    pub env_name: String,
    pub environment: Option<Environment>,
    pub vars: Vec<SourceVar>,
}

fn preview(value: &str) -> String {
    let mut out: String = value.chars().take(PREVIEW_CHARS).collect();
    if value.chars().count() > PREVIEW_CHARS {
        out.push('…');
    }
    out
}

/// Variabel dari teks `.env`.
fn file_vars(text: &str, salt: &Salt, template: bool) -> Vec<SourceVar> {
    env_files::parse(text)
        .into_iter()
        .map(|(key, value)| {
            let secret = env_files::is_secret(&key, &value);
            let empty = value.trim().is_empty();
            SourceVar {
                fingerprint: (!empty).then(|| salt.fingerprint(&value)),
                preview: (!secret && !empty && !template).then(|| preview(&value)),
                empty,
                secret,
                unreadable: false,
                key,
            }
        })
        .collect()
}

/// Variabel environment project. Secret dibaca lewat `lookup` (nama secret
/// keychain → nilai) hanya untuk sidik.
pub fn project_sources(
    project: &Project,
    salt: &Salt,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<EnvSource> {
    project
        .environments
        .iter()
        .map(|env| {
            let vars = env
                .variables
                .iter()
                .filter(|v| !v.key.trim().is_empty())
                .map(|v| {
                    if v.secret {
                        let value = lookup(&secret_name(&project.id, &env.name, &v.key));
                        let empty = value.as_deref().is_some_and(|s| s.trim().is_empty());
                        SourceVar {
                            key: v.key.trim().to_string(),
                            fingerprint: value
                                .as_deref()
                                .filter(|s| !s.trim().is_empty())
                                .map(|s| salt.fingerprint(s)),
                            empty,
                            secret: true,
                            unreadable: value.is_none(),
                            preview: None,
                        }
                    } else {
                        let empty = v.value.trim().is_empty();
                        SourceVar {
                            key: v.key.trim().to_string(),
                            fingerprint: (!empty).then(|| salt.fingerprint(&v.value)),
                            empty,
                            secret: false,
                            unreadable: false,
                            preview: (!empty).then(|| preview(&v.value)),
                        }
                    }
                })
                .collect();
            EnvSource {
                kind: SourceKind::Project {
                    env: env.name.clone(),
                },
                env_name: env.name.clone(),
                environment: env.environment(),
                vars,
            }
        })
        .collect()
}

/// Nama file template env (`.env.example`, `.env.sample`, `example.env`).
pub fn is_template_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let is_env_name = lower.starts_with(".env") || lower.ends_with(".env");
    is_env_name
        && lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| TEMPLATE_MARKERS.contains(&t))
}

/// Path relatif (pemisah `/`) file `.env*` di bawah `root`, terurut.
pub fn find_env_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    while let Some((dir, rel, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(ft) = entry.file_type() else { continue };
            let child = if rel.is_empty() {
                name.clone()
            } else {
                format!("{rel}/{name}")
            };
            if ft.is_dir() {
                if depth < MAX_DEPTH && !SKIP_DIRS.contains(&name.as_str()) {
                    stack.push((entry.path(), child, depth + 1));
                }
            } else if ft.is_file()
                && (is_template_file(&name) || env_files::environment_for_path(&child).is_some())
            {
                out.push(child);
            }
        }
    }
    out.sort();
    out
}

/// Sumber dari file `.env*` di `repo_roots`. File yang tidak terbaca atau
/// terlalu besar dilewati.
pub fn file_sources(repo_roots: &[PathBuf], salt: &Salt) -> Vec<EnvSource> {
    let mut out = Vec::new();
    for root in repo_roots {
        for rel in find_env_files(root) {
            let path = root.join(&rel);
            if std::fs::metadata(&path).map_or(true, |m| m.len() > MAX_FILE_BYTES) {
                continue;
            }
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            let name = rel.rsplit('/').next().unwrap_or(&rel);
            if is_template_file(name) {
                out.push(EnvSource {
                    kind: SourceKind::Template {
                        repo: root.clone(),
                        rel: rel.clone(),
                    },
                    env_name: "Expected".to_string(),
                    environment: None,
                    vars: file_vars(&text, salt, true),
                });
            } else if let Some(env) = env_files::environment_for_path(&rel) {
                out.push(EnvSource {
                    kind: SourceKind::File {
                        repo: root.clone(),
                        rel: rel.clone(),
                    },
                    env_name: env_files::project_env_name(env).to_string(),
                    environment: Some(env),
                    vars: file_vars(&text, salt, false),
                });
            }
        }
    }
    out
}

/// Semua sumber: environment project lalu file repository.
pub fn collect(
    repo_roots: &[PathBuf],
    project: &Project,
    salt: &Salt,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<EnvSource> {
    let mut out = project_sources(project, salt, lookup);
    out.extend(file_sources(repo_roots, salt));
    out
}

/// Baca nilai `key` dari file `.env` (reveal / salin dari file). I/O.
pub fn read_file_value(path: &Path, key: &str) -> std::io::Result<Option<String>> {
    let text = std::fs::read_to_string(path)?;
    let want = super::normalize_key(key);
    Ok(env_files::parse(&text)
        .into_iter()
        .find(|(k, _)| super::normalize_key(k) == want)
        .map(|(_, v)| v))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{EnvVar, ProjectEnv};

    fn salt() -> Salt {
        Salt::fixed([7; 16])
    }

    fn project() -> Project {
        let mut p = Project::new("Shop");
        p.id = "p1".into();
        p.environments = vec![ProjectEnv {
            name: "Production".into(),
            kind: Some("production".into()),
            variables: vec![
                EnvVar {
                    key: "DB_HOST".into(),
                    value: "db.prod".into(),
                    ..Default::default()
                },
                EnvVar {
                    key: "DB_PASSWORD".into(),
                    secret: true,
                    ..Default::default()
                },
                EnvVar {
                    key: "API_TOKEN".into(),
                    secret: true,
                    ..Default::default()
                },
            ],
            connections: Vec::new(),
        }];
        p
    }

    #[test]
    fn project_secrets_are_fingerprinted_not_kept() {
        let lookup = |name: &str| {
            (name == "project:p1:Production:DB_PASSWORD").then(|| "hunter2".to_string())
        };
        let src = project_sources(&project(), &salt(), &lookup);
        assert_eq!(src.len(), 1);
        let vars = &src[0].vars;
        assert_eq!(vars[0].preview.as_deref(), Some("db.prod"));
        assert!(vars[1].secret && vars[1].preview.is_none());
        assert_eq!(vars[1].fingerprint, Some(salt().fingerprint("hunter2")));
        assert!(vars[2].unreadable && vars[2].fingerprint.is_none());
        assert!(!format!("{src:?}").contains("hunter2"));
    }

    #[test]
    fn repo_files_and_templates() {
        let dir = super::super::TestDir::new();
        dir.write(".env", "DB_HOST=localhost\nDB_PASSWORD=dev-pass\n");
        dir.write(".env.production", "export DB_HOST=db.prod\n");
        dir.write("deploy/staging/.env", "DB_HOST=db.staging\n");
        dir.write(".env.example", "DB_HOST=\nDB_PASSWORD=\nREDIS_URL=\n");
        dir.write("node_modules/x/.env", "IGNORED=1\n");
        dir.write("README.md", "not env");
        let roots = vec![dir.path().to_path_buf()];
        let files = find_env_files(dir.path());
        assert_eq!(
            files,
            vec![
                ".env",
                ".env.example",
                ".env.production",
                "deploy/staging/.env"
            ]
        );
        let src = file_sources(&roots, &salt());
        let names: Vec<(&str, bool)> = src
            .iter()
            .map(|s| {
                (
                    s.env_name.as_str(),
                    matches!(s.kind, SourceKind::Template { .. }),
                )
            })
            .collect();
        assert_eq!(
            names,
            vec![
                ("Development", false),
                ("Expected", true),
                ("Production", false),
                ("Staging", false)
            ]
        );
        let dev = &src[0].vars;
        assert!(dev[1].secret && dev[1].preview.is_none());
        assert!(!format!("{src:?}").contains("dev-pass"));
        assert_eq!(src[2].vars[0].key, "DB_HOST", "export prefix removed");
        assert_eq!(
            read_file_value(&dir.path().join(".env"), "db_password").expect("read"),
            Some("dev-pass".to_string())
        );
    }

    #[test]
    fn template_names() {
        assert!(is_template_file(".env.example"));
        assert!(is_template_file(".env.sample"));
        assert!(is_template_file("example.env"));
        assert!(!is_template_file(".env.production"));
        assert!(!is_template_file("example.txt"));
    }
}
