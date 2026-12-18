//! Folder migrasi project: daftar file bernomor, validasi, checksum, dan
//! penulisan migrasi baru secara atomik.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Nama folder migrasi di bawah folder query project.
pub const MIGRATIONS_DIR: &str = "Migrations";

/// Folder migrasi: `<query root>/<folder project>/Migrations`, atau
/// `<query root>/Migrations` tanpa project (pola `harness_root`).
pub fn migrations_root(query_root: &Path, project_query_folder: Option<&str>) -> PathBuf {
    match project_query_folder
        .map(str::trim)
        .filter(|f| !f.is_empty())
    {
        Some(folder) => query_root.join(folder).join(MIGRATIONS_DIR),
        None => query_root.join(MIGRATIONS_DIR),
    }
}

/// Bagian file migrasi.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Up,
    Down,
    /// `000001_nama.sql`: hanya up.
    Single,
}

/// Urai nama file: `(versi, stem "000001_nama", nama, bagian)`.
fn parse_file_name(file: &str) -> Option<(u64, String, String, Part)> {
    let stem = file.strip_suffix(".sql")?;
    let (stem, part) = if let Some(s) = stem.strip_suffix(".up") {
        (s, Part::Up)
    } else if let Some(s) = stem.strip_suffix(".down") {
        (s, Part::Down)
    } else {
        (stem, Part::Single)
    };
    let (num, name) = stem.split_once('_')?;
    if num.is_empty() || !num.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let version = num.parse::<u64>().ok()?;
    Some((version, stem.to_string(), name.to_string(), part))
}

/// Satu migrasi: versi, nama, file up, file down (opsional) dan checksum
/// isi file up (sha256 hex).
#[derive(Clone, Debug, PartialEq)]
pub struct MigrationFile {
    pub version: u64,
    pub name: String,
    pub up: PathBuf,
    pub down: Option<PathBuf>,
    pub checksum: String,
}

#[derive(Debug, thiserror::Error)]
pub enum MigrationError {
    #[error("Duplicate migration version {0}: {1} and {2}")]
    Duplicate(u64, String, String),
    #[error("{0} has a down file but no up file")]
    MissingUp(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Invalid(String),
}

/// Daftar migrasi di `dir`, urut versi. Folder yang belum ada = daftar kosong.
pub fn list(dir: &Path) -> Result<Vec<MigrationFile>, MigrationError> {
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let io = |e: std::io::Error| MigrationError::Io(format!("{}: {e}", dir.display()));
    let mut names: Vec<String> = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        if entry.file_type().map_err(io)?.is_file() {
            names.push(entry.file_name().to_string_lossy().to_string());
        }
    }
    // Urutan read_dir tidak tentu; urutkan agar pesan error stabil.
    names.sort();

    struct Entry {
        stem: String,
        name: String,
        up: Option<String>,
        down: Option<String>,
    }
    let mut by_version: std::collections::BTreeMap<u64, Entry> = Default::default();
    for file in names {
        let Some((version, stem, name, part)) = parse_file_name(&file) else {
            continue;
        };
        let e = by_version.entry(version).or_insert_with(|| Entry {
            stem: stem.clone(),
            name: name.clone(),
            up: None,
            down: None,
        });
        let other = e.up.clone().or_else(|| e.down.clone()).unwrap_or_default();
        if e.stem != stem {
            return Err(MigrationError::Duplicate(version, other, file));
        }
        let slot = match part {
            Part::Up | Part::Single => &mut e.up,
            Part::Down => &mut e.down,
        };
        if let Some(existing) = slot {
            return Err(MigrationError::Duplicate(version, existing.clone(), file));
        }
        *slot = Some(file);
    }

    let mut out = Vec::new();
    for (version, e) in by_version {
        let Some(up) = e.up else {
            return Err(MigrationError::MissingUp(e.down.unwrap_or_default()));
        };
        let up = dir.join(up);
        let bytes = std::fs::read(&up)
            .map_err(|err| MigrationError::Io(format!("{}: {err}", up.display())))?;
        out.push(MigrationFile {
            version,
            name: e.name,
            checksum: checksum(&bytes),
            up,
            down: e.down.map(|d| dir.join(d)),
        });
    }
    Ok(out)
}

/// Nama file yang aman: huruf kecil ASCII, `[a-z0-9_]`, maksimal 60 karakter.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
    }
    out.truncate(60);
    let out = out.trim_end_matches('_');
    if out.is_empty() {
        "migration".to_string()
    } else {
        out.to_string()
    }
}

/// Versi berikutnya: versi terbesar + 1, minimal 1.
pub fn next_version(files: &[MigrationFile]) -> u64 {
    files
        .iter()
        .map(|f| f.version)
        .max()
        .map_or(1, |m| m.saturating_add(1))
}

/// Tulis pasangan `up`/`down` baru dengan versi berikutnya. Tidak pernah
/// menimpa file yang sudah ada; ditulis ke file sementara lalu di-rename.
pub fn write_new(
    dir: &Path,
    name: &str,
    up_sql: &str,
    down_sql: &str,
) -> Result<MigrationFile, MigrationError> {
    let version = next_version(&list(dir)?);
    write_at(dir, version, name, up_sql, down_sql)
}

/// Tulis `text` ke `path` lewat file sementara di folder yang sama, lalu
/// pindahkan tanpa menimpa: hard link gagal bila tujuan sudah ada.
fn write_atomic(path: &Path, text: &str) -> Result<(), MigrationError> {
    let io = |e: std::io::Error| MigrationError::Io(format!("{}: {e}", path.display()));
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text).map_err(io)?;
    let linked = std::fs::hard_link(&tmp, path);
    let result = match linked {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(MigrationError::Invalid(
            format!("{} already exists", path.display()),
        )),
        // File system tanpa hard link: periksa lalu rename.
        Err(_) if !path.exists() => std::fs::rename(&tmp, path).map_err(io),
        Err(e) => Err(io(e)),
    };
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Tulis pasangan `up`/`down` pada versi `version`. Gagal bila salah satu
/// file versi itu sudah ada.
pub fn write_at(
    dir: &Path,
    version: u64,
    name: &str,
    up_sql: &str,
    down_sql: &str,
) -> Result<MigrationFile, MigrationError> {
    std::fs::create_dir_all(dir)
        .map_err(|e| MigrationError::Io(format!("{}: {e}", dir.display())))?;
    if list(dir)?.iter().any(|f| f.version == version) {
        return Err(MigrationError::Invalid(format!(
            "Migration version {version} already exists"
        )));
    }
    let slug = slugify(name);
    let base = format!("{version:06}_{slug}");
    let up = dir.join(format!("{base}.up.sql"));
    let down = dir.join(format!("{base}.down.sql"));
    write_atomic(&up, up_sql)?;
    if let Err(e) = write_atomic(&down, down_sql) {
        // Jangan tinggalkan setengah pasangan.
        let _ = std::fs::remove_file(&up);
        return Err(e);
    }
    Ok(MigrationFile {
        version,
        name: slug,
        up,
        down: Some(down),
        checksum: checksum(up_sql.as_bytes()),
    })
}

/// Teks file migrasi yang dinormalkan: BOM UTF-8 dibuang dan CRLF menjadi
/// LF, sehingga checksum dan pemecahan statement tidak bergantung pada editor
/// atau `core.autocrlf`.
pub fn normalize_sql(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    text.replace("\r\n", "\n")
}

/// Checksum sha256 (hex) isi file yang sudah dinormalkan ([`normalize_sql`]).
pub fn checksum(bytes: &[u8]) -> String {
    let digest = Sha256::digest(normalize_sql(bytes).as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Folder sementara unik untuk satu tes.
    pub(crate) fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tabular-migrations-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    pub(crate) fn put(dir: &Path, name: &str, body: &str) {
        std::fs::write(dir.join(name), body).expect("write fixture");
    }

    #[test]
    fn root_follows_project_query_folder() {
        let root = Path::new("/q");
        assert_eq!(
            migrations_root(root, Some("shop")),
            PathBuf::from("/q/shop/Migrations")
        );
        assert_eq!(
            migrations_root(root, Some(" ")),
            PathBuf::from("/q/Migrations")
        );
        assert_eq!(migrations_root(root, None), PathBuf::from("/q/Migrations"));
    }

    #[test]
    fn lists_pairs_sorted_by_version() {
        let dir = temp_dir("pairs");
        put(
            &dir,
            "000002_add_note.up.sql",
            "ALTER TABLE t ADD note TEXT;",
        );
        put(
            &dir,
            "000002_add_note.down.sql",
            "ALTER TABLE t DROP COLUMN note;",
        );
        put(&dir, "000001_create_t.up.sql", "CREATE TABLE t (id INT);");
        put(&dir, "000001_create_t.down.sql", "DROP TABLE t;");
        put(&dir, "README.md", "ignored");
        put(&dir, "notes.sql", "ignored: no version");
        let files = list(&dir).expect("list");
        assert_eq!(
            files
                .iter()
                .map(|f| (f.version, f.name.as_str()))
                .collect::<Vec<_>>(),
            vec![(1, "create_t"), (2, "add_note")]
        );
        assert!(files.iter().all(|f| f.down.is_some()));
        assert_eq!(files[0].up, dir.join("000001_create_t.up.sql"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_lists_nothing() {
        let dir = std::env::temp_dir().join("tabular-migrations-does-not-exist-xyz");
        assert!(list(&dir).expect("list").is_empty());
    }

    #[test]
    fn single_sql_file_is_up_only() {
        let dir = temp_dir("single");
        put(&dir, "7_seed.sql", "INSERT INTO t VALUES (1);");
        let files = list(&dir).expect("list");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].version, 7);
        assert_eq!(files[0].name, "seed");
        assert_eq!(files[0].down, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_versions_are_rejected() {
        let dir = temp_dir("dup");
        put(&dir, "000002_a.up.sql", "SELECT 1;");
        put(&dir, "2_b.up.sql", "SELECT 2;");
        match list(&dir) {
            Err(MigrationError::Duplicate(2, a, b)) => {
                assert!(a.contains("000002_a") || b.contains("000002_a"), "{a} {b}");
                assert!(a.contains("2_b") || b.contains("2_b"), "{a} {b}");
            }
            other => panic!("expected duplicate, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn down_without_up_is_an_error() {
        let dir = temp_dir("downonly");
        put(&dir, "000003_x.down.sql", "DROP TABLE x;");
        assert!(matches!(list(&dir), Err(MigrationError::MissingUp(_))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_new_refuses_existing_and_pads_version() {
        let dir = temp_dir("write").join("Migrations");
        put_dir_files(&dir);
        let f = write_new(
            &dir,
            "Add Orders!",
            "CREATE TABLE o (id INT);",
            "DROP TABLE o;",
        )
        .expect("write");
        assert_eq!(f.version, 3);
        assert_eq!(f.up, dir.join("000003_add_orders.up.sql"));
        assert_eq!(f.down, Some(dir.join("000003_add_orders.down.sql")));
        assert_eq!(
            std::fs::read_to_string(&f.up).expect("up"),
            "CREATE TABLE o (id INT);"
        );
        // Versi yang sama tidak boleh ditimpa.
        assert!(write_at(&dir, 3, "other", "SELECT 1;", "SELECT 2;").is_err());
        assert_eq!(
            std::fs::read_to_string(&f.up).expect("up"),
            "CREATE TABLE o (id INT);"
        );
        // Tidak ada file sementara yang tertinggal.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .expect("dir")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap_or(&dir));
    }

    fn put_dir_files(dir: &Path) {
        std::fs::create_dir_all(dir).expect("dir");
        put(dir, "000001_a.up.sql", "SELECT 1;");
        put(dir, "000002_b.up.sql", "SELECT 2;");
    }

    #[test]
    fn slug_and_next_version() {
        assert_eq!(slugify("Add Orders!"), "add_orders");
        assert_eq!(slugify("  --x  y--  "), "x_y");
        assert_eq!(slugify(&"a".repeat(80)).len(), 60);
        assert_eq!(slugify("!!!"), "migration");
        assert_eq!(next_version(&[]), 1);
    }

    #[test]
    fn checksum_changes_with_content() {
        let dir = temp_dir("sum");
        put(&dir, "000001_a.up.sql", "SELECT 1;");
        let a = list(&dir).expect("list")[0].checksum.clone();
        put(&dir, "000001_a.up.sql", "SELECT 2;");
        let b = list(&dir).expect("list")[0].checksum.clone();
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checksum_ignores_bom_and_crlf() {
        let lf = checksum(b"CREATE TABLE t (id INT);\nSELECT 1;\n");
        assert_eq!(checksum(b"CREATE TABLE t (id INT);\r\nSELECT 1;\r\n"), lf);
        assert_eq!(
            checksum(b"\xEF\xBB\xBFCREATE TABLE t (id INT);\r\nSELECT 1;\r\n"),
            lf
        );
        assert_eq!(
            normalize_sql(b"\xEF\xBB\xBFSELECT 1;\r\nSELECT 2;"),
            "SELECT 1;\nSELECT 2;"
        );
        // File di disk: checksum daftar sama dengan versi LF tanpa BOM.
        let dir = temp_dir("bom");
        put(&dir, "000001_a.up.sql", "\u{feff}SELECT 1;\r\n");
        assert_eq!(
            list(&dir).expect("list")[0].checksum,
            checksum(b"SELECT 1;\n")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
