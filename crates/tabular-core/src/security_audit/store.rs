//! Penyimpanan per project: pengaturan (temuan yang diterima) dan riwayat run.
//!
//! Tata letak di bawah `audit_dir()`:
//! - `<project>.settings.json`
//! - `runs/<project>/<run_id>.json`

use std::path::{Path, PathBuf};

use super::model::{AuditRun, AuditSettings};

pub const MAX_RUNS_PER_PROJECT: usize = 50;

/// Nama folder audit di bawah direktori data aplikasi.
pub const AUDIT_DIR_NAME: &str = "security_audit";

pub fn audit_dir() -> PathBuf {
    crate::directory::get_app_data_dir().join(AUDIT_DIR_NAME)
}

/// Nama file aman: hanya `[A-Za-z0-9_-]`, sisanya `_`.
fn safe_id(id: &str) -> String {
    let s: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "_".into() } else { s }
}

fn settings_path(dir: &Path, project_id: &str) -> PathBuf {
    dir.join(format!("{}.settings.json", safe_id(project_id)))
}

fn runs_dir(dir: &Path, project_id: &str) -> PathBuf {
    dir.join("runs").join(safe_id(project_id))
}

/// File hilang -> default. File rusak -> dikarantina (`.corrupt`) lalu default.
pub fn load_settings_in(dir: &Path, project_id: &str) -> AuditSettings {
    let path = settings_path(dir, project_id);
    let mut settings = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<AuditSettings>(&bytes) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("[SECURITY_AUDIT] cannot read {}: {e}", path.display());
                let _ = std::fs::rename(&path, path.with_extension("json.corrupt"));
                AuditSettings::default()
            }
        },
        Err(_) => AuditSettings::default(),
    };
    settings.project_id = project_id.to_string();
    settings
}

pub fn save_settings_in(dir: &Path, settings: &AuditSettings) -> Result<(), String> {
    if settings.project_id.trim().is_empty() {
        return Err("Security Audit settings need a project".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save audit settings: {e}"))?;
    let json = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    crate::directory::write_file_atomically(
        &settings_path(dir, &settings.project_id),
        json.as_bytes(),
    )
    .map_err(|e| format!("Could not save audit settings: {e}"))
}

/// Simpan satu run lalu pangkas riwayat ke [`MAX_RUNS_PER_PROJECT`] terbaru.
pub fn save_run_in(dir: &Path, run: &AuditRun) -> Result<(), String> {
    if run.project_id.trim().is_empty() || run.run_id.trim().is_empty() {
        return Err("An audit run needs a project and a run id".into());
    }
    let rdir = runs_dir(dir, &run.project_id);
    std::fs::create_dir_all(&rdir).map_err(|e| format!("Could not save the audit run: {e}"))?;
    let json = serde_json::to_string_pretty(run).map_err(|e| e.to_string())?;
    crate::directory::write_file_atomically(
        &rdir.join(format!("{}.json", safe_id(&run.run_id))),
        json.as_bytes(),
    )
    .map_err(|e| format!("Could not save the audit run: {e}"))?;
    let runs = read_runs(&rdir);
    for (path, _) in runs.into_iter().skip(MAX_RUNS_PER_PROJECT) {
        if let Err(e) = std::fs::remove_file(&path) {
            log::warn!("[SECURITY_AUDIT] cannot prune {}: {e}", path.display());
        }
    }
    Ok(())
}

/// Semua run yang terbaca, terbaru dulu (menurut `started_at`, lalu `run_id`).
fn read_runs(rdir: &Path) -> Vec<(PathBuf, AuditRun)> {
    let Ok(entries) = std::fs::read_dir(rdir) else {
        return Vec::new();
    };
    let mut runs: Vec<(PathBuf, AuditRun)> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let bytes = std::fs::read(&p).ok()?;
            match serde_json::from_slice::<AuditRun>(&bytes) {
                Ok(run) => Some((p, run)),
                Err(e) => {
                    log::warn!("[SECURITY_AUDIT] skip unreadable run {}: {e}", p.display());
                    None
                }
            }
        })
        .collect();
    runs.sort_by(|a, b| {
        b.1.started_at
            .cmp(&a.1.started_at)
            .then_with(|| b.1.run_id.cmp(&a.1.run_id))
    });
    runs
}

pub fn load_runs_in(dir: &Path, project_id: &str, limit: usize) -> Vec<AuditRun> {
    read_runs(&runs_dir(dir, project_id))
        .into_iter()
        .take(limit)
        .map(|(_, r)| r)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{AuditRun, AuditSettings};

    fn tmp() -> PathBuf {
        // Jam macOS berpresisi mikrodetik: tanpa nomor urut, dua tes paralel
        // bisa mendapat folder yang sama lalu saling menghapus.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "tabular_audit_{}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn run(project: &str, i: usize) -> AuditRun {
        AuditRun {
            run_id: format!("run{i:03}"),
            project_id: project.into(),
            started_at: format!("2026-12-11T10:{:02}:{:02}Z", i / 60, i % 60),
            ..Default::default()
        }
    }

    #[test]
    fn store_round_trip_and_prune() {
        let dir = tmp();
        let mut settings = AuditSettings {
            project_id: "p1".into(),
            ..Default::default()
        };
        settings.accept("abc", "accepted on purpose", "t").unwrap();
        save_settings_in(&dir, &settings).unwrap();
        assert_eq!(load_settings_in(&dir, "p1"), settings);
        for i in 0..MAX_RUNS_PER_PROJECT + 3 {
            save_run_in(&dir, &run("p1", i)).unwrap();
        }
        let runs = load_runs_in(&dir, "p1", 1000);
        assert_eq!(runs.len(), MAX_RUNS_PER_PROJECT);
        assert_eq!(
            runs[0].run_id,
            format!("run{:03}", MAX_RUNS_PER_PROJECT + 2)
        );
        assert_eq!(load_runs_in(&dir, "p1", 2).len(), 2);
        assert!(load_runs_in(&dir, "other", 10).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_settings_fall_back_to_default() {
        let dir = tmp();
        std::fs::write(dir.join("p1.settings.json"), "{oops").unwrap();
        let s = load_settings_in(&dir, "p1");
        assert_eq!(s.project_id, "p1");
        assert!(s.use_ai);
        assert!(s.accepted.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_settings_default_to_ai_on() {
        let dir = tmp();
        assert!(load_settings_in(&dir, "nope").use_ai);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn project_id_cannot_escape_the_directory() {
        let dir = tmp();
        let inner = dir.join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        save_run_in(&inner, &run("../../x", 1)).unwrap();
        save_settings_in(
            &inner,
            &AuditSettings {
                project_id: "../../x".into(),
                ..Default::default()
            },
        )
        .unwrap();
        // Tidak ada file yang tertulis di luar `inner`.
        let outside: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(outside, ["inner"]);
        assert_eq!(load_runs_in(&inner, "../../x", 5).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
