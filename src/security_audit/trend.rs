//! Tren temuan audit antar run: jumlah temuan aturan yang terbuka per
//! severity, plus temuan baru dan yang diperbaiki terhadap run sebelumnya.
//! Murni: dihitung dari `AuditRun` yang sudah tersimpan.

use std::collections::HashSet;

use super::model::{AuditRun, AuditSettings, Severity, diff};

/// Jumlah run terbaru yang dimuat untuk tren.
pub const TREND_RUNS: usize = 50;

/// Urutan kolom `TrendPoint::by_severity`.
pub const TREND_ORDER: [Severity; 5] = [
    Severity::Critical,
    Severity::High,
    Severity::Medium,
    Severity::Low,
    Severity::Info,
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrendPoint {
    /// `started_at` run (RFC 3339).
    pub at: String,
    pub run_id: String,
    /// Temuan aturan terbuka per severity, urutan `TREND_ORDER`.
    pub by_severity: [usize; 5],
    /// Temuan aturan baru terhadap run sebelumnya di seri ini.
    pub new: usize,
    /// Temuan yang hilang dan areanya benar-benar dicek ulang.
    pub fixed: usize,
    pub incomplete: bool,
    pub scheduled: bool,
}

impl TrendPoint {
    pub fn open(&self) -> usize {
        self.by_severity.iter().sum()
    }
}

/// Seri tren, run terlama dulu. Hanya temuan aturan yang belum diterima
/// yang dihitung (saran AI berubah tiap run, sama dengan `diff`).
pub fn series(runs_newest_first: &[AuditRun], settings: &AuditSettings) -> Vec<TrendPoint> {
    let runs: Vec<&AuditRun> = runs_newest_first.iter().rev().collect();
    runs.iter()
        .enumerate()
        .map(|(i, run)| {
            let mut by_severity = [0usize; 5];
            let mut seen = HashSet::new();
            for f in run.open_findings(settings) {
                if !seen.insert(f.fingerprint.as_str()) {
                    continue;
                }
                let idx = TREND_ORDER
                    .iter()
                    .position(|s| *s == f.severity)
                    .unwrap_or(TREND_ORDER.len() - 1);
                by_severity[idx] += 1;
            }
            let previous = i.checked_sub(1).map(|p| runs[p]);
            let changes = diff(previous, run);
            TrendPoint {
                at: run.started_at.clone(),
                run_id: run.run_id.clone(),
                by_severity,
                new: changes.new.len(),
                fixed: changes.fixed.len(),
                incomplete: run.incomplete(),
                scheduled: run.scheduled,
            }
        })
        .collect()
}

/// Jumlah (baru, diperbaiki) dalam `days` hari terakhir. Titik pertama seri
/// tidak dihitung: tanpa run sebelumnya semua temuannya tampak "baru".
pub fn recent_changes(
    points: &[TrendPoint],
    now: chrono::DateTime<chrono::Utc>,
    days: i64,
) -> (usize, usize) {
    let since = now - chrono::Duration::days(days);
    points
        .iter()
        .skip(1)
        .filter(|p| {
            chrono::DateTime::parse_from_rfc3339(&p.at)
                .is_ok_and(|at| at.with_timezone(&chrono::Utc) >= since)
        })
        .fold((0, 0), |(n, f), p| (n + p.new, f + p.fixed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{
        Category, Finding, FindingSource, Scope, Skipped, fingerprint,
    };

    fn finding(check: &str, severity: Severity, source: FindingSource) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fingerprint(check, "main / t"),
            scope: Scope::Database,
            category: Category::Access,
            severity,
            title: "t".into(),
            target: "main / t".into(),
            source,
            ..Default::default()
        }
    }

    fn run(id: &str, at: &str, findings: Vec<Finding>) -> AuditRun {
        AuditRun {
            run_id: id.into(),
            project_id: "p".into(),
            started_at: at.into(),
            scopes: vec![Scope::Database],
            targets: vec!["db: main".into()],
            findings,
            ..Default::default()
        }
    }

    fn two_runs() -> Vec<AuditRun> {
        let high = finding("DB-ACC-001", Severity::High, FindingSource::Rule);
        let ai = finding("AI", Severity::High, FindingSource::Ai);
        let critical = finding("DB-ACC-004", Severity::Critical, FindingSource::Rule);
        let a = run("a", "2026-12-17T06:00:00Z", vec![high.clone(), ai]);
        let b = run("b", "2026-12-18T06:00:00Z", vec![high, critical]);
        vec![b, a]
    }

    #[test]
    fn series_is_oldest_first_and_counts_open_rule_findings() {
        let points = series(&two_runs(), &AuditSettings::default());
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].run_id, "a");
        assert_eq!(points[0].by_severity, [0, 1, 0, 0, 0]);
        assert_eq!(points[1].by_severity, [1, 1, 0, 0, 0]);
        assert_eq!(points[1].new, 1);
        assert_eq!(points[1].fixed, 0);
        assert_eq!(points[1].open(), 2);
    }

    #[test]
    fn accepted_findings_drop_out_of_every_point() {
        let mut settings = AuditSettings::default();
        settings
            .accept(
                &fingerprint("DB-ACC-001", "main / t"),
                "accepted on purpose",
                "t",
            )
            .unwrap();
        let points = series(&two_runs(), &settings);
        assert!(points.iter().all(|p| p.by_severity[1] == 0));
        assert_eq!(points[1].by_severity[0], 1);
    }

    #[test]
    fn incomplete_runs_are_flagged_not_dropped() {
        let mut runs = two_runs();
        runs[0].skipped.push(Skipped {
            check: "facts:connect".into(),
            target: "main".into(),
            reason: "connection refused".into(),
        });
        runs[0].scheduled = true;
        let points = series(&runs, &AuditSettings::default());
        assert_eq!(points.len(), 2);
        assert!(points[1].incomplete && points[1].scheduled);
        assert!(!points[0].incomplete && !points[0].scheduled);
    }

    #[test]
    fn recent_changes_skip_the_first_point_and_old_runs() {
        let points = series(&two_runs(), &AuditSettings::default());
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-19T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(recent_changes(&points, now, 30), (1, 0));
        let later = now + chrono::Duration::days(60);
        assert_eq!(recent_changes(&points, later, 30), (0, 0));
    }
}
