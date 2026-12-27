//! Panduan pengguna yang dibundel di dalam aplikasi (headless).
//!
//! Isi Markdown dimasukkan saat kompilasi (`include_str!`), lalu ditulis ke
//! `<data dir>/help/<versi>/` supaya File Viewer bisa membukanya sebagai file
//! biasa dengan pratinjau Markdown.

use std::path::{Path, PathBuf};

pub struct Guide {
    pub file: &'static str,
    pub title: &'static str,
    pub body: &'static str,
}

macro_rules! guide {
    ($file:literal, $title:literal) => {
        Guide {
            file: $file,
            title: $title,
            body: include_str!(concat!("../../../docs/", $file)),
        }
    };
}

/// Panduan yang dibundel; `body` dari include_str!("../docs/<file>").
pub const GUIDES: &[Guide] = &[
    guide!("PROJECTS.md", "Projects"),
    guide!("PROJECT_HOME.md", "Project Home and the trail"),
    guide!("QUERY_DIAGNOSTICS.md", "Error checking in the query editor"),
    guide!(
        "HTTP_API_REPOSITORY.md",
        "HTTP API folders linked to a code repository"
    ),
    guide!("GIT_CLIENT.md", "Git client"),
    guide!("DATA_TRANSFER.md", "Import, export and transfer"),
    guide!("SECURITY_AUDIT.md", "Security Audit"),
    guide!("REPO_SETUP.md", "Set up from a Git folder"),
    guide!("FILE_VIEWER.md", "File Viewer"),
    guide!("HISTORY_HARNESS.md", "Harness History"),
    guide!(
        "BACKUP_RESTORE.md",
        "Native Database Backup & Restore Wizard"
    ),
    guide!(
        "DBA_MONITORING.md",
        "DBA Process Monitoring, User Management & Enterprise Security"
    ),
    guide!("PLATFORM_INTEGRATION.md", "Platform integration"),
    guide!(
        "MCP.md",
        "Tabular as an MCP server (for AI agent harnesses)"
    ),
];

pub const WHATS_NEW: Guide = guide!("WHATS_NEW.md", "What's New in Tabular");
pub const USER_GUIDE: Guide = guide!("USER_GUIDE.md", "Tabular User Guide");

/// `<data dir>/help/<CARGO_PKG_VERSION>/`.
pub fn help_dir() -> PathBuf {
    crate::config::get_data_dir()
        .join("help")
        .join(env!("CARGO_PKG_VERSION"))
}

/// Tulis `guide` ke `dir` bila belum ada atau isinya berbeda (tulis ke
/// file .tmp lalu rename). Mengembalikan path file.
pub fn materialize(dir: &Path, guide: &Guide) -> Result<PathBuf, String> {
    let path = dir.join(guide.file);
    if std::fs::read_to_string(&path).is_ok_and(|current| current == guide.body) {
        return Ok(path);
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dir.join(format!("{}.tmp", guide.file));
    std::fs::write(&tmp, guide.body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })?;
    Ok(path)
}

/// true bila `last_seen` versi semver yang sah dan lebih lama dari `current`.
pub fn should_show_whats_new(last_seen: &str, current: &str) -> bool {
    match (
        semver::Version::parse(last_seen.trim()),
        semver::Version::parse(current.trim()),
    ) {
        (Ok(seen), Ok(now)) => seen < now,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_new_only_after_upgrade() {
        assert!(!should_show_whats_new("", "1.18.0"));
        assert!(!should_show_whats_new("garbage", "1.18.0"));
        assert!(should_show_whats_new("1.17.2", "1.18.0"));
        assert!(!should_show_whats_new("1.18.0", "1.18.0"));
        assert!(!should_show_whats_new("1.19.0", "1.18.0"));
    }

    #[test]
    fn materialize_writes_once_and_rewrites_changed_file() {
        let dir = std::env::temp_dir().join(format!("tabular-help-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let guide = Guide {
            file: "FAKE.md",
            title: "Fake",
            body: "# Fake\n\nBody\n",
        };
        let path = materialize(dir.as_path(), &guide).expect("first write");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), guide.body);
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        materialize(dir.as_path(), &guide).expect("second call");
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);
        std::fs::write(&path, "edited").unwrap();
        materialize(dir.as_path(), &guide).expect("restore");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), guide.body);
        assert!(!dir.join("FAKE.md.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn whats_new_top_heading_is_not_newer_than_the_app() {
        let top = WHATS_NEW
            .body
            .lines()
            .find_map(|l| l.strip_prefix("## "))
            .expect("a ## version heading");
        let top = semver::Version::parse(top.trim()).expect("semver heading");
        let app = semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
        assert!(top <= app, "WHATS_NEW lists {top}, app is {app}");
    }

    #[test]
    fn guides_have_titles() {
        for g in GUIDES.iter().chain([&WHATS_NEW, &USER_GUIDE]) {
            let heading = g
                .body
                .lines()
                .find_map(|l| l.strip_prefix("# "))
                .unwrap_or_default();
            assert!(!g.title.is_empty(), "{}", g.file);
            assert_eq!(g.title, heading.trim(), "{}", g.file);
        }
    }
}
