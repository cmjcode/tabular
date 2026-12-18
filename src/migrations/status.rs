//! Status migrasi per koneksi: gabungan murni file di folder dengan baris
//! tabel riwayat. Tidak ada I/O.

use super::files::MigrationFile;
use super::history::AppliedRow;

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum MigrationState {
    Pending,
    Applied {
        at: String,
    },
    /// Gagal di tengah (engine tanpa DDL transaksional); sebagian mungkin tersimpan.
    Dirty,
    /// File up diubah setelah diterapkan.
    ChecksumMismatch {
        at: String,
    },
    /// Tercatat di database, tetapi filenya tidak ada (mis. di branch lain).
    MissingFile {
        at: String,
    },
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct MigrationStatus {
    pub version: u64,
    pub name: String,
    pub state: MigrationState,
    pub has_down: bool,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct StatusReport {
    pub rows: Vec<MigrationStatus>,
    /// Tabel riwayat ada di database.
    pub history_table: bool,
    /// Alasan apply dimatikan (baris dirty atau checksum berubah).
    pub blocking: Option<String>,
}

impl StatusReport {
    pub fn pending_count(&self) -> usize {
        self.rows
            .iter()
            .filter(|r| r.state == MigrationState::Pending)
            .count()
    }
}

/// Gabungkan file dengan baris riwayat. `applied = None` berarti tabel
/// riwayat belum ada: semua file pending.
pub fn merge(files: &[MigrationFile], applied: Option<&[AppliedRow]>) -> StatusReport {
    let rows_db = applied.unwrap_or(&[]);
    let max_applied = rows_db.iter().map(|r| r.version).max();
    let mut rows = Vec::new();
    for f in files {
        let (state, note) = match rows_db.iter().find(|r| r.version == f.version) {
            None if applied.is_none() => (
                MigrationState::Pending,
                Some("No migration history table".to_string()),
            ),
            None => (
                MigrationState::Pending,
                max_applied
                    .is_some_and(|m| f.version < m)
                    .then(|| "Older than the last applied migration".to_string()),
            ),
            Some(r) if r.dirty => (MigrationState::Dirty, None),
            Some(r) if r.checksum != f.checksum => (
                MigrationState::ChecksumMismatch {
                    at: r.applied_at.clone(),
                },
                None,
            ),
            Some(r) => (
                MigrationState::Applied {
                    at: r.applied_at.clone(),
                },
                None,
            ),
        };
        rows.push(MigrationStatus {
            version: f.version,
            name: f.name.clone(),
            state,
            has_down: f.down.is_some(),
            note,
        });
    }
    for r in rows_db {
        if files.iter().any(|f| f.version == r.version) {
            continue;
        }
        rows.push(MigrationStatus {
            version: r.version,
            name: r.name.clone(),
            state: if r.dirty {
                MigrationState::Dirty
            } else {
                MigrationState::MissingFile {
                    at: r.applied_at.clone(),
                }
            },
            has_down: false,
            note: None,
        });
    }
    rows.sort_by_key(|r| r.version);
    let blocking = rows
        .iter()
        .find(|r| r.state == MigrationState::Dirty)
        .map(|r| {
            format!(
                "Failed (partially applied): {:06} {}. Fix the database, then mark it resolved.",
                r.version, r.name
            )
        })
        .or_else(|| {
            rows.iter()
                .find(|r| matches!(r.state, MigrationState::ChecksumMismatch { .. }))
                .map(|r| {
                    format!(
                        "Changed after apply: {:06} {}. Accept the new checksum to continue.",
                        r.version, r.name
                    )
                })
        });
    StatusReport {
        rows,
        history_table: applied.is_some(),
        blocking,
    }
}

/// Versi pending sampai `target` (inklusif), urut versi.
pub fn pending_up_to(report: &StatusReport, target: Option<u64>) -> Vec<u64> {
    report
        .rows
        .iter()
        .filter(|r| r.state == MigrationState::Pending)
        .filter(|r| target.is_none_or(|t| r.version <= t))
        .map(|r| r.version)
        .collect()
}

/// `steps` migrasi terapan terbaru untuk di-rollback (terbaru dulu). `Err`
/// bila salah satunya tidak punya file down atau filenya hilang.
pub fn rollback_candidates(report: &StatusReport, steps: usize) -> Result<Vec<u64>, String> {
    let mut out = Vec::new();
    for r in report
        .rows
        .iter()
        .rev()
        .filter(|r| r.state != MigrationState::Pending)
        .take(steps)
    {
        match r.state {
            MigrationState::MissingFile { .. } => {
                return Err(format!(
                    "Migration {:06} {} is applied but its file is missing; cannot roll back past it",
                    r.version, r.name
                ));
            }
            MigrationState::Dirty => {
                return Err(format!(
                    "Migration {:06} {} failed (partially applied); resolve it first",
                    r.version, r.name
                ));
            }
            _ if !r.has_down => {
                return Err(format!(
                    "Migration {:06} {} has no down file",
                    r.version, r.name
                ));
            }
            _ => out.push(r.version),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn file(version: u64, name: &str, checksum: &str, down: bool) -> MigrationFile {
        MigrationFile {
            version,
            name: name.into(),
            up: PathBuf::from(format!("{version}_{name}.up.sql")),
            down: down.then(|| PathBuf::from(format!("{version}_{name}.down.sql"))),
            checksum: checksum.into(),
        }
    }

    fn applied(version: u64, name: &str, checksum: &str) -> AppliedRow {
        AppliedRow {
            version,
            name: name.into(),
            checksum: checksum.into(),
            applied_at: "2026-12-01 10:00".into(),
            dirty: false,
        }
    }

    fn states(r: &StatusReport) -> Vec<(u64, MigrationState)> {
        r.rows
            .iter()
            .map(|x| (x.version, x.state.clone()))
            .collect()
    }

    #[test]
    fn status_marks_applied_and_pending() {
        let files = [file(1, "a", "c1", true), file(2, "b", "c2", true)];
        let r = merge(&files, Some(&[applied(1, "a", "c1")]));
        assert!(r.history_table);
        assert_eq!(r.blocking, None);
        assert_eq!(
            states(&r),
            vec![
                (
                    1,
                    MigrationState::Applied {
                        at: "2026-12-01 10:00".into()
                    }
                ),
                (2, MigrationState::Pending)
            ]
        );
        assert_eq!(pending_up_to(&r, None), vec![2]);
        assert_eq!(r.pending_count(), 1);
    }

    #[test]
    fn status_flags_checksum_mismatch() {
        let files = [file(1, "a", "edited", true)];
        let r = merge(&files, Some(&[applied(1, "a", "c1")]));
        assert!(matches!(
            r.rows[0].state,
            MigrationState::ChecksumMismatch { .. }
        ));
        let b = r.blocking.expect("blocking");
        assert!(b.contains("Changed after apply"), "{b}");
    }

    #[test]
    fn status_reports_missing_file() {
        let files = [file(1, "a", "c1", true)];
        let r = merge(
            &files,
            Some(&[applied(1, "a", "c1"), applied(2, "b", "c2")]),
        );
        assert!(matches!(
            r.rows[1].state,
            MigrationState::MissingFile { .. }
        ));
        assert_eq!(r.rows[1].name, "b");
        assert!(!r.rows[1].has_down);
        // Rollback melewati file yang hilang ditolak.
        let e = rollback_candidates(&r, 1).expect_err("missing");
        assert!(e.contains('2'), "{e}");
    }

    #[test]
    fn dirty_row_blocks() {
        let files = [file(1, "a", "c1", true)];
        let mut row = applied(1, "a", "c1");
        row.dirty = true;
        let r = merge(&files, Some(&[row]));
        assert_eq!(r.rows[0].state, MigrationState::Dirty);
        let b = r.blocking.expect("blocking");
        assert!(b.contains("Failed (partially applied)"), "{b}");
    }

    #[test]
    fn no_table_means_all_pending() {
        let files = [file(1, "a", "c1", true), file(2, "b", "c2", false)];
        let r = merge(&files, None);
        assert!(!r.history_table);
        assert_eq!(r.blocking, None);
        assert_eq!(
            states(&r),
            vec![(1, MigrationState::Pending), (2, MigrationState::Pending)]
        );
        assert_eq!(pending_up_to(&r, Some(1)), vec![1]);
    }

    #[test]
    fn rollback_refuses_without_down_file() {
        let files = [file(1, "a", "c1", true), file(2, "b", "c2", false)];
        let r = merge(
            &files,
            Some(&[applied(1, "a", "c1"), applied(2, "b", "c2")]),
        );
        let e = rollback_candidates(&r, 1).expect_err("no down");
        assert!(e.contains("down"), "{e}");
        let files = [file(1, "a", "c1", true), file(2, "b", "c2", true)];
        let r = merge(
            &files,
            Some(&[applied(1, "a", "c1"), applied(2, "b", "c2")]),
        );
        assert_eq!(rollback_candidates(&r, 1).expect("ok"), vec![2]);
        assert_eq!(rollback_candidates(&r, 5).expect("ok"), vec![2, 1]);
        assert_eq!(rollback_candidates(&r, 0).expect("ok"), Vec::<u64>::new());
    }

    #[test]
    fn out_of_order_pending_gets_note() {
        let files = [
            file(1, "a", "c1", true),
            file(2, "late", "c2", true),
            file(3, "c", "c3", true),
        ];
        let r = merge(
            &files,
            Some(&[applied(1, "a", "c1"), applied(3, "c", "c3")]),
        );
        assert_eq!(r.rows[1].state, MigrationState::Pending);
        assert_eq!(
            r.rows[1].note.as_deref(),
            Some("Older than the last applied migration")
        );
        assert_eq!(r.rows[0].note, None);
        assert_eq!(pending_up_to(&r, None), vec![2]);
    }
}
