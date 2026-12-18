//! Penerapan skrip ke database tujuan yang selalu lewat
//! `connection_safety::assess`. Headless; UI hanya memanggil [`preflight`]
//! untuk dialog konfirmasi dan [`apply_statements`] di job latar.

use serde::{Deserialize, Serialize};

use super::script::is_drop_statement;
use crate::connection_safety::{SafetyMode, Verdict, assess};
use crate::data_transfer::catalog::Endpoint;
use crate::models::enums::DatabaseType;

/// Hasil pemeriksaan sebelum menjalankan skrip.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preflight {
    /// Alasan penolakan (mode Read-only); tidak ada yang boleh dijalankan.
    pub blocked: Option<String>,
    /// Konfirmasi yang dibutuhkan, `(judul, alasan)`, unik per judul.
    pub confirmations: Vec<(String, String)>,
    pub statement_count: usize,
    pub has_drops: bool,
}

impl Preflight {
    /// Setiap apply skrip skema dikonfirmasi (narrowing tipe dan rebuild
    /// tidak selalu terlihat sebagai drop); drop menambah type-to-confirm.
    pub fn needs_confirmation(&self) -> bool {
        self.statement_count > 0 || !self.confirmations.is_empty() || self.has_drops
    }
}

/// Nilai setiap statement dengan mode Safety koneksi tujuan.
pub fn preflight(db: &DatabaseType, statements: &[String], mode: SafetyMode) -> Preflight {
    let mut out = Preflight::default();
    for st in statements.iter().filter(|s| !is_comment_only(s)) {
        out.statement_count += 1;
        out.has_drops |= is_drop_statement(st);
        match assess(db, st, mode) {
            Verdict::Allow => {}
            Verdict::Confirm { title, reason } => {
                if !out.confirmations.iter().any(|(t, _)| t == &title) {
                    out.confirmations.push((title, reason));
                }
            }
            Verdict::Block { reason } => {
                if out.blocked.is_none() {
                    out.blocked = Some(reason);
                }
            }
        }
    }
    out
}

fn is_comment_only(sql: &str) -> bool {
    sql.lines()
        .map(str::trim)
        .all(|l| l.is_empty() || l.starts_with("--"))
}

/// Periksa ulang sebelum menjalankan: `Err` bila diblokir, atau bila butuh
/// konfirmasi yang belum diberikan. Dipakai job apply mana pun agar bug UI
/// tidak bisa melewati pemeriksaan.
pub fn check(
    db: &DatabaseType,
    statements: &[String],
    mode: SafetyMode,
    confirmed: bool,
) -> Result<Preflight, String> {
    let pf = preflight(db, statements, mode);
    if let Some(reason) = &pf.blocked {
        return Err(reason.clone());
    }
    if pf.needs_confirmation() && !confirmed {
        return Err(format!(
            "{} statements need your confirmation before they run",
            pf.statement_count
        ));
    }
    Ok(pf)
}

/// Hasil penerapan skrip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplyReport {
    /// Statement yang tersimpan di database.
    pub applied: usize,
    /// `(indeks, sql, error)` statement yang gagal.
    pub failed: Option<(usize, String, String)>,
    /// Dijalankan dalam satu transaksi (gagal = tidak ada yang tersimpan).
    pub atomic: bool,
}

impl ApplyReport {
    /// Ringkasan satu kalimat untuk toast/status.
    pub fn summary(&self) -> String {
        match &self.failed {
            None => format!("Applied {} statements", self.applied),
            Some((i, _, e)) if self.atomic => format!(
                "Statement {} failed, nothing was applied (rolled back): {e}",
                i + 1
            ),
            Some((i, _, e)) => format!(
                "Statement {} failed after {} statements were applied (MySQL DDL cannot be rolled back): {e}",
                i + 1,
                self.applied
            ),
        }
    }
}

/// Statement yang harus dikirim lewat protokol teks. MySQL menolak
/// `CREATE/DROP PROCEDURE|FUNCTION|TRIGGER` (dan statement lain) di protokol
/// prepared statement (error 1295), jadi seluruh skrip MySQL dikirim sebagai teks.
pub(crate) fn uses_text_protocol(db: &DatabaseType, sql: &str) -> bool {
    matches!(db, DatabaseType::MySQL) && !sql.trim().is_empty()
}

/// DDL ikut transaksi (PostgreSQL, SQLite, MsSQL); MySQL melakukan commit
/// implisit pada setiap DDL.
pub fn transactional_ddl(db: &DatabaseType) -> bool {
    matches!(
        db,
        DatabaseType::PostgreSQL | DatabaseType::SQLite | DatabaseType::MsSQL
    )
}

/// Jalankan `statements` di `ep` (sudah tersambung). Memanggil [`check`]
/// sendiri. Engine transaksional: satu transaksi, gagal = tidak ada yang
/// tersimpan. MySQL: satu per satu, berhenti di error pertama dan melaporkan
/// berapa yang sudah tersimpan. Kegagalan statement dikembalikan sebagai
/// `Ok(report)` dengan `failed` terisi, bukan sukses.
pub async fn apply_statements(
    ep: &Endpoint,
    statements: &[String],
    mode: SafetyMode,
    confirmed: bool,
) -> Result<ApplyReport, String> {
    let db = ep.db_type().clone();
    check(&db, statements, mode, confirmed)?;
    let runnable: Vec<String> = statements
        .iter()
        .filter(|s| !is_comment_only(s))
        .cloned()
        .collect();
    if transactional_ddl(&db) {
        // Indeks statement yang gagal = jumlah statement yang sudah diambil
        // execute_atomic dari iterator saat error terjadi.
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let c = counter.clone();
        let iter = runnable.clone().into_iter().inspect(move |_: &String| {
            c.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        });
        match ep.execute_atomic(iter).await {
            Ok(n) => Ok(ApplyReport {
                applied: n,
                failed: None,
                atomic: true,
            }),
            Err(e) => {
                let started = counter.load(std::sync::atomic::Ordering::Relaxed);
                let idx = started
                    .saturating_sub(1)
                    .min(runnable.len().saturating_sub(1));
                Ok(ApplyReport {
                    applied: 0,
                    failed: Some((idx, runnable.get(idx).cloned().unwrap_or_default(), e)),
                    atomic: true,
                })
            }
        }
    } else {
        let mut applied = 0;
        for (i, st) in runnable.iter().enumerate() {
            let result = if uses_text_protocol(&db, st) {
                ep.execute_text(st).await
            } else {
                ep.execute(std::slice::from_ref(st)).await
            };
            if let Err(e) = result {
                return Ok(ApplyReport {
                    applied,
                    failed: Some((i, st.clone(), e)),
                    atomic: false,
                });
            }
            applied += 1;
        }
        Ok(ApplyReport {
            applied,
            failed: None,
            atomic: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    async fn index_count(ep: &Endpoint) -> usize {
        ep.query("SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = 'ix_a'")
            .await
            .expect("count")
            .first_value()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    fn stmts(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[tokio::test]
    async fn apply_blocks_on_read_only() {
        let ep = sqlite_endpoint("CREATE TABLE t (a INT);").await;
        let r = apply_statements(
            &ep,
            &stmts(&["CREATE INDEX ix_a ON t (a)"]),
            SafetyMode::ReadOnly,
            true,
        )
        .await;
        assert!(r.is_err(), "{r:?}");
        assert_eq!(index_count(&ep).await, 0);
    }

    #[tokio::test]
    async fn apply_requires_confirmation_in_confirm_writes() {
        let ep = sqlite_endpoint("CREATE TABLE t (a INT);").await;
        let s = stmts(&["CREATE INDEX ix_a ON t (a)", "CREATE TABLE u (b INT)"]);
        let r = apply_statements(&ep, &s, SafetyMode::ConfirmWrites, false).await;
        assert!(r.is_err(), "{r:?}");
        assert_eq!(index_count(&ep).await, 0);
        let pf = preflight(&DatabaseType::SQLite, &s, SafetyMode::ConfirmWrites);
        assert_eq!(
            pf.confirmations.len(),
            1,
            "asks once: {:?}",
            pf.confirmations
        );
        assert_eq!(pf.statement_count, 2);
        let r = apply_statements(&ep, &s, SafetyMode::ConfirmWrites, true)
            .await
            .expect("apply");
        assert_eq!(r.applied, 2);
        assert_eq!(r.failed, None);
        assert_eq!(index_count(&ep).await, 1);
    }

    #[tokio::test]
    async fn apply_reports_failing_statement_on_sqlite_and_rolls_back() {
        let ep = sqlite_endpoint("CREATE TABLE t (a INT);").await;
        let s = stmts(&[
            "CREATE INDEX ix_a ON t (a)",
            "CREATE INDEX ix_b ON missing (b)",
        ]);
        let r = apply_statements(&ep, &s, SafetyMode::Standard, true)
            .await
            .expect("report");
        assert!(r.atomic);
        assert_eq!(r.applied, 0);
        let (i, sql, _) = r.failed.clone().expect("failed");
        assert_eq!(i, 1);
        assert!(sql.contains("missing"));
        assert_eq!(index_count(&ep).await, 0, "first statement rolled back");
        assert!(r.summary().contains("nothing was applied"));
    }

    #[test]
    fn preflight_flags_drops() {
        let s = stmts(&[
            "CREATE INDEX ix ON t (a)",
            "ALTER TABLE t DROP COLUMN b",
            "-- manual: rebuild table t",
        ]);
        let pf = preflight(&DatabaseType::PostgreSQL, &s, SafetyMode::Standard);
        assert!(pf.has_drops);
        assert_eq!(pf.statement_count, 2);
        assert!(pf.blocked.is_none());
        assert!(pf.needs_confirmation());
        let pf = preflight(&DatabaseType::PostgreSQL, &s[..1], SafetyMode::Standard);
        assert!(!pf.has_drops);
    }

    #[test]
    fn mysql_apply_uses_text_protocol() {
        let my = DatabaseType::MySQL;
        for sql in [
            "CREATE PROCEDURE `p`() BEGIN SELECT 1; END",
            "DROP TRIGGER IF EXISTS `trg`",
            "ALTER TABLE `t` ADD COLUMN `a` int",
        ] {
            assert!(uses_text_protocol(&my, sql), "{sql}");
        }
        assert!(!uses_text_protocol(
            &DatabaseType::PostgreSQL,
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'"
        ));
    }

    #[tokio::test]
    async fn every_apply_needs_confirmation() {
        // Mempersempit tipe tidak terdeteksi sebagai drop, tetap harus dikonfirmasi.
        let s = stmts(&["ALTER TABLE t ALTER COLUMN c TYPE smallint"]);
        let pf = preflight(&DatabaseType::PostgreSQL, &s, SafetyMode::Standard);
        assert!(!pf.has_drops);
        assert!(pf.needs_confirmation());
        let ep = sqlite_endpoint("CREATE TABLE t (a INT);").await;
        let r = apply_statements(
            &ep,
            &stmts(&["CREATE INDEX ix_a ON t (a)"]),
            SafetyMode::Standard,
            false,
        )
        .await;
        assert!(r.is_err(), "{r:?}");
        assert_eq!(index_count(&ep).await, 0);
    }

    #[test]
    fn mysql_ddl_is_not_transactional() {
        assert!(!transactional_ddl(&DatabaseType::MySQL));
        assert!(transactional_ddl(&DatabaseType::PostgreSQL));
    }
}
