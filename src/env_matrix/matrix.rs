//! Matriks kunci × kolom sumber dan temuan (kunci hilang, secret di file
//! yang ter-commit, secret yang sama di Production dan environment lain,
//! nilai kosong).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use super::collect::{EnvSource, SourceKind};
use super::{Fingerprint, normalize_key};
use crate::connection_env::Environment;

/// Kolom matriks.
#[derive(Clone, Debug, PartialEq)]
pub struct EnvColumn {
    /// Label kolom: nama environment, ditambah path file untuk sumber file.
    pub label: String,
    pub env_name: String,
    pub environment: Option<Environment>,
    pub source: SourceKind,
}

impl EnvColumn {
    pub fn is_project(&self) -> bool {
        matches!(self.source, SourceKind::Project { .. })
    }

    pub fn is_template(&self) -> bool {
        matches!(self.source, SourceKind::Template { .. })
    }

    fn is_production(&self) -> bool {
        self.environment == Some(Environment::Production)
    }

    /// Repository sumber file (untuk membandingkan file dalam repo yang sama).
    fn repo(&self) -> Option<&PathBuf> {
        match &self.source {
            SourceKind::File { repo, .. } | SourceKind::Template { repo, .. } => Some(repo),
            SourceKind::Project { .. } => None,
        }
    }
}

/// Isi satu sel.
#[derive(Clone, Debug, PartialEq)]
pub enum CellState {
    Missing,
    /// Ada tetapi kosong.
    Empty,
    Present {
        fingerprint: Option<Fingerprint>,
        /// Secret di sumber ini sendiri (mis. variabel project bertanda
        /// secret), bukan karena kunci yang sama secret di sumber lain.
        secret: bool,
        /// Pratinjau nilai biasa (tidak pernah untuk secret, dan tidak untuk
        /// baris yang secret di sumber mana pun).
        preview: Option<String>,
        /// Secret project yang tidak ada di keychain.
        unreadable: bool,
    },
}

impl CellState {
    pub fn is_missing(&self) -> bool {
        matches!(self, CellState::Missing)
    }

    pub fn fingerprint(&self) -> Option<Fingerprint> {
        match self {
            CellState::Present { fingerprint, .. } => *fingerprint,
            _ => None,
        }
    }

    pub fn is_secret(&self) -> bool {
        matches!(self, CellState::Present { secret: true, .. })
    }
}

/// Satu baris kunci.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyRow {
    /// Ejaan pertama yang ditemukan.
    pub key: String,
    pub cells: Vec<CellState>,
    /// Kunci secret di salah satu sumber.
    pub secret: bool,
    /// Nilai berbeda antar kolom dengan nama environment sama.
    pub differs: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EnvMatrix {
    pub columns: Vec<EnvColumn>,
    pub rows: Vec<KeyRow>,
}

fn column_label(src: &EnvSource) -> String {
    match &src.kind {
        SourceKind::Project { env } => env.clone(),
        SourceKind::File { repo, rel } | SourceKind::Template { repo, rel } => {
            let repo_name = repo
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            if repo_name.is_empty() {
                rel.clone()
            } else {
                format!("{repo_name}/{rel}")
            }
        }
    }
}

/// Bangun matriks: kolom environment project lebih dulu, lalu file per
/// environment, lalu template. Baris urut kunci.
pub fn build(mut sources: Vec<EnvSource>) -> EnvMatrix {
    let rank = |s: &EnvSource| match s.kind {
        SourceKind::Project { .. } => 0,
        SourceKind::File { .. } => 1,
        SourceKind::Template { .. } => 2,
    };
    // Urutan stabil: project tetap seperti di project, file per environment.
    sources.sort_by(|a, b| {
        rank(a).cmp(&rank(b)).then_with(|| {
            if rank(a) == 0 {
                std::cmp::Ordering::Equal
            } else {
                a.env_name
                    .cmp(&b.env_name)
                    .then_with(|| column_label(a).cmp(&column_label(b)))
            }
        })
    });
    let columns: Vec<EnvColumn> = sources
        .iter()
        .map(|s| EnvColumn {
            label: column_label(s),
            env_name: s.env_name.clone(),
            environment: s.environment,
            source: s.kind.clone(),
        })
        .collect();
    let n = columns.len();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<KeyRow> = Vec::new();
    for (ci, src) in sources.iter().enumerate() {
        for var in &src.vars {
            let norm = normalize_key(&var.key);
            if norm.is_empty() {
                continue;
            }
            let ri = *index.entry(norm).or_insert_with(|| {
                rows.push(KeyRow {
                    key: var.key.trim().to_string(),
                    cells: vec![CellState::Missing; n],
                    secret: false,
                    differs: false,
                });
                rows.len() - 1
            });
            let row = &mut rows[ri];
            row.secret |= var.secret;
            row.cells[ci] = if var.empty {
                CellState::Empty
            } else {
                CellState::Present {
                    fingerprint: var.fingerprint,
                    secret: var.secret,
                    preview: if var.secret {
                        None
                    } else {
                        var.preview.clone()
                    },
                    unreadable: var.unreadable,
                }
            };
        }
    }
    for row in &mut rows {
        // Secret di satu sumber: sembunyikan pratinjau di semua sel, tetapi
        // status secret tiap sel tetap milik sumbernya (Reveal dan "Mark as
        // secret" bergantung padanya).
        if row.secret {
            for cell in &mut row.cells {
                if let CellState::Present { preview, .. } = cell {
                    *preview = None;
                }
            }
        }
        row.differs = differs(&columns, &row.cells);
    }
    rows.sort_by_key(|a| a.key.to_ascii_uppercase());
    EnvMatrix { columns, rows }
}

/// Nilai berbeda antar kolom (bukan template) dengan environment yang sama.
fn differs(columns: &[EnvColumn], cells: &[CellState]) -> bool {
    let mut seen: HashMap<String, Fingerprint> = HashMap::new();
    for (col, cell) in columns.iter().zip(cells) {
        if col.is_template() {
            continue;
        }
        let Some(fp) = cell.fingerprint() else {
            continue;
        };
        let env = col.env_name.to_ascii_lowercase();
        match seen.get(&env) {
            Some(prev) if *prev != fp => return true,
            Some(_) => {}
            None => {
                seen.insert(env, fp);
            }
        }
    }
    false
}

/// Temuan matriks.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EnvFinding {
    /// Kunci tidak ada di kolom ini padahal ada di template atau di kolom
    /// sejenis (environment project lain / file lain di repo yang sama).
    MissingIn { key: String, column: usize },
    /// Kunci yang terlihat secret, dengan nilai, di file `.env` yang
    /// dilacak git.
    SecretInPlainFile { key: String, path: PathBuf },
    /// Nilai secret yang sama di Production dan environment lain.
    SameValueAcrossProdAndDev {
        key: String,
        production: usize,
        other: usize,
    },
    /// Nilai kosong (bukan di template).
    EmptyValue { key: String, column: usize },
}

impl EnvFinding {
    pub fn key(&self) -> &str {
        match self {
            EnvFinding::MissingIn { key, .. }
            | EnvFinding::SecretInPlainFile { key, .. }
            | EnvFinding::SameValueAcrossProdAndDev { key, .. }
            | EnvFinding::EmptyValue { key, .. } => key,
        }
    }

    /// Kalimat untuk user (tanpa nilai).
    pub fn describe(&self, m: &EnvMatrix) -> String {
        let label = |i: usize| m.columns.get(i).map_or("?", |c| c.label.as_str());
        match self {
            EnvFinding::MissingIn { key, column } => {
                format!("{key} is missing in {}", label(*column))
            }
            EnvFinding::SecretInPlainFile { key, path } => format!(
                "{key} looks like a secret and is stored in {}, which is committed to git",
                path.display()
            ),
            EnvFinding::SameValueAcrossProdAndDev {
                key,
                production,
                other,
            } => format!(
                "{key} has the same secret value in {} and {}",
                label(*production),
                label(*other)
            ),
            EnvFinding::EmptyValue { key, column } => {
                format!("{key} is empty in {}", label(*column))
            }
        }
    }
}

/// Temuan untuk matriks. `committed` = path absolut file `.env` yang
/// dilacak git (lihat [`super::committed`]).
pub fn findings(m: &EnvMatrix, committed: &HashSet<PathBuf>) -> Vec<EnvFinding> {
    let mut out = Vec::new();
    for row in &m.rows {
        let in_template = m
            .columns
            .iter()
            .zip(&row.cells)
            .any(|(c, cell)| c.is_template() && !cell.is_missing());
        for (ci, (col, cell)) in m.columns.iter().zip(&row.cells).enumerate() {
            if col.is_template() {
                continue;
            }
            match cell {
                CellState::Missing => {
                    let in_peer =
                        m.columns
                            .iter()
                            .zip(&row.cells)
                            .enumerate()
                            .any(|(oi, (other, oc))| {
                                oi != ci
                                    && !oc.is_missing()
                                    && !other.is_template()
                                    && if col.is_project() {
                                        other.is_project()
                                    } else {
                                        !other.is_project() && other.repo() == col.repo()
                                    }
                            });
                    let template_here = col.is_project()
                        || m.columns.iter().zip(&row.cells).any(|(c, tc)| {
                            c.is_template() && !tc.is_missing() && c.repo() == col.repo()
                        });
                    if in_peer || (in_template && template_here) {
                        out.push(EnvFinding::MissingIn {
                            key: row.key.clone(),
                            column: ci,
                        });
                    }
                }
                CellState::Empty => out.push(EnvFinding::EmptyValue {
                    key: row.key.clone(),
                    column: ci,
                }),
                CellState::Present { secret, .. } => {
                    if (*secret || row.secret)
                        && let Some(path) = col.source.file_path()
                        && committed.contains(&path)
                    {
                        out.push(EnvFinding::SecretInPlainFile {
                            key: row.key.clone(),
                            path,
                        });
                    }
                }
            }
        }
        if row.secret {
            if let Some((pi, pfp)) =
                m.columns
                    .iter()
                    .zip(&row.cells)
                    .enumerate()
                    .find_map(|(i, (c, cell))| {
                        (c.is_production() && !c.is_template())
                            .then(|| cell.fingerprint().map(|fp| (i, fp)))
                            .flatten()
                    })
            {
                for (oi, (c, cell)) in m.columns.iter().zip(&row.cells).enumerate() {
                    if oi != pi
                        && !c.is_template()
                        && !c.is_production()
                        && cell.fingerprint() == Some(pfp)
                    {
                        out.push(EnvFinding::SameValueAcrossProdAndDev {
                            key: row.key.clone(),
                            production: pi,
                            other: oi,
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::Salt;
    use super::super::collect::SourceVar;
    use super::*;

    fn salt() -> Salt {
        Salt::fixed([3; 16])
    }

    fn var(key: &str, value: &str, secret: bool) -> SourceVar {
        let s = salt();
        SourceVar {
            key: key.into(),
            fingerprint: (!value.is_empty()).then(|| s.fingerprint(value)),
            empty: value.is_empty(),
            secret,
            unreadable: false,
            preview: (!secret && !value.is_empty()).then(|| value.to_string()),
        }
    }

    fn project(env: &str, kind: Option<Environment>, vars: Vec<SourceVar>) -> EnvSource {
        EnvSource {
            kind: SourceKind::Project { env: env.into() },
            env_name: env.into(),
            environment: kind,
            vars,
        }
    }

    fn file(rel: &str, env: &str, kind: Option<Environment>, vars: Vec<SourceVar>) -> EnvSource {
        EnvSource {
            kind: SourceKind::File {
                repo: PathBuf::from("/r/api"),
                rel: rel.into(),
            },
            env_name: env.into(),
            environment: kind,
            vars,
        }
    }

    fn template(vars: Vec<SourceVar>) -> EnvSource {
        EnvSource {
            kind: SourceKind::Template {
                repo: PathBuf::from("/r/api"),
                rel: ".env.example".into(),
            },
            env_name: "Expected".into(),
            environment: None,
            vars,
        }
    }

    fn sample() -> EnvMatrix {
        build(vec![
            project(
                "Development",
                Some(Environment::Development),
                vec![
                    var("DB_HOST", "localhost", false),
                    var("API_TOKEN", "same", true),
                ],
            ),
            project(
                "Production",
                Some(Environment::Production),
                vec![
                    var("db_host", "db.prod", false),
                    var("API_TOKEN", "same", true),
                ],
            ),
            file(
                ".env",
                "Development",
                Some(Environment::Development),
                vec![
                    var("DB_HOST", "127.0.0.1", false),
                    var("DB_PASSWORD", "", false),
                ],
            ),
            template(vec![
                var("DB_HOST", "", false),
                var("DB_PASSWORD", "", false),
                var("REDIS_URL", "", false),
            ]),
        ])
    }

    #[test]
    fn build_merges_keys_and_marks_differences() {
        let m = sample();
        let labels: Vec<&str> = m.columns.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            ["Development", "Production", "api/.env", "api/.env.example"]
        );
        let keys: Vec<&str> = m.rows.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["API_TOKEN", "DB_HOST", "DB_PASSWORD", "REDIS_URL"]);
        let host = &m.rows[1];
        assert!(host.differs, "Development project vs .env differ");
        assert!(
            matches!(host.cells[1], CellState::Present { .. }),
            "case-insensitive"
        );
        let token = &m.rows[0];
        assert!(token.secret && !token.differs);
        assert!(m.rows[0].cells.iter().all(|c| !matches!(
            c,
            CellState::Present {
                preview: Some(_),
                ..
            }
        )));
    }

    #[test]
    fn findings_per_kind() {
        let m = sample();
        let mut committed = HashSet::new();
        let f = findings(&m, &committed);
        // REDIS_URL hilang di semua kolom (ada di template).
        assert!(f.contains(&EnvFinding::MissingIn {
            key: "REDIS_URL".into(),
            column: 0
        }));
        assert!(f.contains(&EnvFinding::MissingIn {
            key: "REDIS_URL".into(),
            column: 2
        }));
        // DB_PASSWORD ada di template: environment project juga diharapkan
        // memilikinya.
        assert!(f.contains(&EnvFinding::MissingIn {
            key: "DB_PASSWORD".into(),
            column: 1
        }));
        assert!(f.contains(&EnvFinding::EmptyValue {
            key: "DB_PASSWORD".into(),
            column: 2
        }));
        assert!(f.contains(&EnvFinding::SameValueAcrossProdAndDev {
            key: "API_TOKEN".into(),
            production: 1,
            other: 0
        }));
        assert!(
            !f.iter()
                .any(|x| matches!(x, EnvFinding::SecretInPlainFile { .. }))
        );

        // Secret dengan nilai di file yang di-commit.
        let m = build(vec![file(
            ".env",
            "Development",
            Some(Environment::Development),
            vec![var("STRIPE_SECRET", "sk_live_x", true)],
        )]);
        committed.insert(PathBuf::from("/r/api/.env"));
        assert_eq!(
            findings(&m, &committed),
            vec![EnvFinding::SecretInPlainFile {
                key: "STRIPE_SECRET".into(),
                path: PathBuf::from("/r/api/.env")
            }]
        );
        let text = findings(&m, &committed)[0].describe(&m);
        assert!(!text.contains("sk_live_x"), "{text}");
    }

    #[test]
    fn secret_flag_stays_per_source() {
        // API_KEY secret di Production, biasa di Development dan di file.
        let m = build(vec![
            project(
                "Development",
                Some(Environment::Development),
                vec![var("api_key", "dev-key", false)],
            ),
            project(
                "Production",
                Some(Environment::Production),
                vec![var("API_KEY", "prod-key", true)],
            ),
            file(
                ".env",
                "Development",
                Some(Environment::Development),
                vec![var("API_KEY", "file-key", false)],
            ),
        ]);
        let row = &m.rows[0];
        assert!(row.secret);
        assert!(!row.cells[0].is_secret(), "plain project value stays plain");
        assert!(row.cells[1].is_secret());
        assert!(!row.cells[2].is_secret());
        // Pratinjau tetap disembunyikan di seluruh baris.
        assert!(row.cells.iter().all(|c| !matches!(
            c,
            CellState::Present {
                preview: Some(_),
                ..
            }
        )));
        // File yang di-commit tetap dilaporkan walau sel file sendiri biasa.
        let committed: HashSet<PathBuf> = [PathBuf::from("/r/api/.env")].into();
        assert!(
            findings(&m, &committed).contains(&EnvFinding::SecretInPlainFile {
                key: "api_key".into(),
                path: PathBuf::from("/r/api/.env"),
            })
        );
    }

    #[test]
    fn missing_only_between_peers() {
        // Kunci di satu environment project saja → hilang di project lain,
        // tetapi file repo tidak ikut dianggap hilang.
        let m = build(vec![
            project("Development", None, vec![var("A", "1", false)]),
            project("Staging", None, vec![]),
            file(".env", "Development", None, vec![var("B", "2", false)]),
        ]);
        let f = findings(&m, &HashSet::new());
        assert_eq!(
            f,
            vec![EnvFinding::MissingIn {
                key: "A".into(),
                column: 1
            }]
        );
    }
}
