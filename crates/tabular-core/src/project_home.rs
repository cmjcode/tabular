//! Ringkasan Project Home: suite dan run terakhir, audit keamanan terakhir,
//! data check yang gagal, endpoint tanpa test, dan aktivitas terbaru.
//!
//! Headless: `summarize` murni terhadap [`HomeInputs`]; `load_inputs` membaca
//! file dari disk dan harus dipanggil di luar thread UI (`spawn_blocking`).

use std::collections::HashSet;

use crate::data_checks::{self, CheckRun, CheckStatus};
use crate::http_collection::SavedRequest;
use crate::http_test_report::{self, endpoint_key};
use crate::http_tests::{self, HttpTestSuite, TestRun};
use crate::security_audit::model::{AuditRun, AuditSettings};
use crate::security_audit::store;

/// Jumlah maksimum baris aktivitas terbaru.
pub const ACTIVITY_CAP: usize = 10;

/// Data mentah yang sudah dimuat; `summarize` murni terhadap ini.
#[derive(Debug, Clone, Default)]
pub struct HomeInputs {
    /// Suite project beserta run terakhirnya.
    pub suites: Vec<(HttpTestSuite, Option<TestRun>)>,
    pub audit: Option<(AuditRun, AuditSettings)>,
    /// Jumlah check di `DataCheckSet` project.
    pub checks_defined: usize,
    pub checks: Option<CheckRun>,
    /// Request workspace HTTP project (katalog endpoint).
    pub catalog: Vec<SavedRequest>,
}

/// Tingkat status sebuah putusan, supaya UI memilih warna tanpa mencocokkan
/// teks putusan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeLevel {
    Good,
    Warn,
    Bad,
    #[default]
    Neutral,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub verdict: &'static str,
    pub level: HomeLevel,
    pub pass_rate: f64,
    pub finished_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SuiteRow {
    pub id: String,
    pub name: String,
    pub steps: usize,
    pub last: Option<RunRow>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditRow {
    pub verdict: &'static str,
    pub level: HomeLevel,
    pub open: usize,
    pub worst: Option<&'static str>,
    pub finished_at: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChecksRow {
    pub verdict: &'static str,
    pub level: HomeLevel,
    /// Nama check yang Failing/Error, Critical lebih dulu.
    pub failing: Vec<String>,
    pub finished_at: String,
}

/// Alat yang dibuka saat baris aktivitas diklik.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivityTarget {
    Suite(String),
    SecurityAudit,
    DataHealth,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ActivityRow {
    pub at: String,
    pub title: String,
    pub detail: String,
    pub target: ActivityTarget,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProjectHome {
    pub suites: Vec<SuiteRow>,
    pub audit: Option<AuditRow>,
    pub checks_defined: usize,
    pub checks: Option<ChecksRow>,
    pub catalog_size: usize,
    /// `METHOD /path` yang tidak dipanggil langkah mana pun, terurut.
    pub untested: Vec<String>,
    /// Terbaru lebih dulu, paling banyak [`ACTIVITY_CAP`].
    pub activity: Vec<ActivityRow>,
    /// Jumlah file migrasi project (`None` = belum dihitung).
    pub migration_files: Option<usize>,
    /// Folder migrasi tidak bisa dibaca (mis. dua file dengan versi sama).
    pub migration_error: Option<String>,
    /// Status migrasi per koneksi project yang sudah tersambung.
    pub migrations: Vec<MigrationLine>,
}

/// Isi kartu Migrations.
#[derive(Debug, Clone, PartialEq)]
pub enum MigrationCard {
    /// Folder tidak bisa dibaca; teks error ditampilkan apa adanya.
    Error(String),
    Empty,
    /// Ada file, tetapi belum ada koneksi project yang tersambung.
    NotConnected(usize),
    Lines(Vec<MigrationLine>),
}

impl ProjectHome {
    /// Bagian katalog endpoint yang dipanggil setidaknya satu langkah test,
    /// 0.0 sampai 1.0. `None` bila katalog kosong.
    pub fn coverage(&self) -> Option<f32> {
        if self.catalog_size == 0 {
            return None;
        }
        let tested = self.catalog_size.saturating_sub(self.untested.len());
        Some(tested as f32 / self.catalog_size as f32)
    }

    /// Isi kartu Migrations dari ringkasan.
    pub fn migration_card(&self) -> MigrationCard {
        if let Some(e) = &self.migration_error {
            return MigrationCard::Error(e.clone());
        }
        match self.migration_files {
            None | Some(0) => MigrationCard::Empty,
            Some(n) if self.migrations.is_empty() => MigrationCard::NotConnected(n),
            Some(_) => MigrationCard::Lines(self.migrations.clone()),
        }
    }
}

/// Satu baris kartu Migrations: migrasi tertunda di satu koneksi.
#[derive(Debug, Clone, PartialEq)]
pub struct MigrationLine {
    pub connection_id: i64,
    pub connection: String,
    pub pending: usize,
    /// Apply ditolak (migrasi gagal di tengah atau file berubah).
    pub blocked: bool,
}

impl MigrationLine {
    /// Teks baris kartu, mis. "2 pending migrations on shop-dev".
    pub fn text(&self) -> String {
        let mut out = format!(
            "{} pending migration{} on {}",
            self.pending,
            if self.pending == 1 { "" } else { "s" },
            self.connection
        );
        if self.blocked {
            out.push_str(" (blocked)");
        }
        out
    }
}

/// Endpoint katalog yang tidak dipanggil oleh langkah HTTP aktif dari suite
/// mana pun di project. Kunci sama dengan cakupan per suite
/// (`http_test_report::endpoint_key`), sehingga angkanya cocok.
pub fn untested_endpoints(suites: &[HttpTestSuite], catalog: &[SavedRequest]) -> Vec<String> {
    let tested: HashSet<String> = suites
        .iter()
        .flat_map(|s| s.steps.iter())
        .filter(|s| s.enabled && s.kind.is_http())
        .map(|s| endpoint_key(&s.request))
        .collect();
    let mut seen = HashSet::new();
    let mut out: Vec<String> = catalog
        .iter()
        .map(endpoint_key)
        .filter(|k| seen.insert(k.clone()) && !tested.contains(k))
        .collect();
    out.sort();
    out
}

fn run_row(run: &TestRun) -> RunRow {
    let stats = http_test_report::compute(run);
    let verdict = stats.verdict();
    RunRow {
        verdict: verdict.label(),
        level: match verdict {
            http_test_report::Verdict::Pass => HomeLevel::Good,
            http_test_report::Verdict::PassWithDeviations => HomeLevel::Warn,
            http_test_report::Verdict::Fail => HomeLevel::Bad,
            http_test_report::Verdict::Incomplete => HomeLevel::Neutral,
        },
        pass_rate: stats.tests.pass_rate(),
        finished_at: run.finished_at.clone(),
    }
}

fn audit_row(run: &AuditRun, settings: &AuditSettings) -> AuditRow {
    use crate::security_audit::model::Severity;
    AuditRow {
        verdict: run.verdict(settings),
        // Urutan cabang sama dengan `AuditRun::verdict`.
        level: match run.worst(settings) {
            None if run.incomplete() => HomeLevel::Neutral,
            None => HomeLevel::Good,
            Some(s) if s >= Severity::High => HomeLevel::Bad,
            Some(_) => HomeLevel::Warn,
        },
        open: run.open_findings(settings).len(),
        worst: run.worst(settings).map(|s| s.label()),
        finished_at: run.finished_at.clone(),
    }
}

fn checks_row(run: &CheckRun) -> ChecksRow {
    let rank = |sev| {
        data_checks::Severity::ALL
            .iter()
            .position(|s| *s == sev)
            .unwrap_or(usize::MAX)
    };
    let mut failing: Vec<_> = run
        .results
        .iter()
        .filter(|r| matches!(r.status, CheckStatus::Failing | CheckStatus::Error))
        .collect();
    failing.sort_by_key(|r| rank(r.severity));
    ChecksRow {
        verdict: run.verdict(),
        level: if run.critical_failed() {
            HomeLevel::Bad
        } else if failing.is_empty() {
            HomeLevel::Good
        } else {
            HomeLevel::Warn
        },
        failing: failing.into_iter().map(|r| r.name.clone()).collect(),
        finished_at: run.finished_at.clone(),
    }
}

/// Run terakhir tiap suite, audit, dan data check; terbaru lebih dulu.
/// Waktu yang tidak terbaca diurutkan paling akhir, tidak dibuang.
pub fn recent_activity(inputs: &HomeInputs) -> Vec<ActivityRow> {
    let mut rows = Vec::new();
    for (suite, run) in &inputs.suites {
        if let Some(run) = run {
            let r = run_row(run);
            rows.push(ActivityRow {
                at: run.finished_at.clone(),
                title: format!("Test run: {}", suite.name.trim()),
                detail: format!("{} · {:.0}% passed", r.verdict, r.pass_rate),
                target: ActivityTarget::Suite(suite.id.clone()),
            });
        }
    }
    if let Some((run, settings)) = &inputs.audit {
        let a = audit_row(run, settings);
        rows.push(ActivityRow {
            at: run.finished_at.clone(),
            title: "Security audit".into(),
            detail: format!("{} · {} open", a.verdict, a.open),
            target: ActivityTarget::SecurityAudit,
        });
    }
    if let Some(run) = &inputs.checks {
        let c = checks_row(run);
        rows.push(ActivityRow {
            at: run.finished_at.clone(),
            title: "Data health".into(),
            detail: format!("{} · {} failing", c.verdict, c.failing.len()),
            target: ActivityTarget::DataHealth,
        });
    }
    let parsed = |at: &str| chrono::DateTime::parse_from_rfc3339(at).ok();
    // Some(waktu) terbaru dulu; None (tak terbaca) di akhir.
    rows.sort_by_key(|r| std::cmp::Reverse(parsed(&r.at)));
    rows.truncate(ACTIVITY_CAP);
    rows
}

pub fn summarize(inputs: &HomeInputs) -> ProjectHome {
    let suites: Vec<HttpTestSuite> = inputs.suites.iter().map(|(s, _)| s.clone()).collect();
    let mut seen = HashSet::new();
    let catalog_size = inputs
        .catalog
        .iter()
        .filter(|r| seen.insert(endpoint_key(r)))
        .count();
    ProjectHome {
        suites: inputs
            .suites
            .iter()
            .map(|(s, run)| SuiteRow {
                id: s.id.clone(),
                name: s.name.clone(),
                steps: s.steps.len(),
                last: run.as_ref().map(run_row),
            })
            .collect(),
        audit: inputs.audit.as_ref().map(|(r, st)| audit_row(r, st)),
        checks_defined: inputs.checks_defined,
        checks: inputs.checks.as_ref().map(checks_row),
        catalog_size,
        untested: untested_endpoints(&suites, &inputs.catalog),
        activity: recent_activity(inputs),
        migration_files: None,
        migration_error: None,
        migrations: Vec::new(),
    }
}

/// Blocking: membaca file suite, run, audit, data check. Panggil dari
/// `spawn_blocking`, jangan dari thread UI.
pub fn load_inputs(project_id: &str, catalog: Vec<SavedRequest>) -> HomeInputs {
    let suites = http_tests::load_project_suites(project_id)
        .into_iter()
        .map(|s| {
            let last = http_tests::load_runs(&s.id, 1).into_iter().next();
            (s, last)
        })
        .collect();
    let dir = store::audit_dir();
    let audit = store::load_runs_in(&dir, project_id, 1)
        .into_iter()
        .next()
        .map(|run| (run, store::load_settings_in(&dir, project_id)));
    HomeInputs {
        suites,
        audit,
        checks_defined: data_checks::load_set(project_id).checks.len(),
        checks: data_checks::load_runs(project_id, 1).into_iter().next(),
        catalog,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data_checks::{CheckResult, Severity as CheckSeverity};
    use crate::http_test_db::StepKind;
    use crate::http_tests::HttpTestStep;
    use crate::security_audit::model::{Finding, FindingSource, Severity};

    fn req(method: &str, url: &str) -> SavedRequest {
        use crate::models::structs::HttpMethod;
        let method = match method {
            "POST" => HttpMethod::POST,
            _ => HttpMethod::GET,
        };
        SavedRequest {
            method,
            url: url.into(),
            ..Default::default()
        }
    }

    fn step(method: &str, url: &str, enabled: bool) -> HttpTestStep {
        HttpTestStep {
            id: format!("{method}{url}"),
            enabled,
            kind: StepKind::Http,
            request: req(method, url),
            ..Default::default()
        }
    }

    fn suite(id: &str, steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            id: id.into(),
            name: format!("Suite {id}"),
            steps,
            ..Default::default()
        }
    }

    fn run(finished_at: &str) -> TestRun {
        TestRun {
            finished_at: finished_at.into(),
            ..Default::default()
        }
    }

    #[test]
    fn untested_endpoints_union_all_suites() {
        let catalog = vec![req("GET", "/a"), req("POST", "/a"), req("GET", "/b")];
        let suites = vec![
            suite("1", vec![step("GET", "/a", true)]),
            suite(
                "2",
                vec![step("POST", "/a", true), step("GET", "/b", false)],
            ),
        ];
        assert_eq!(untested_endpoints(&suites, &catalog), vec!["GET /b"]);
    }

    #[test]
    fn untested_endpoints_ignore_base_url_variable() {
        let catalog = vec![req("GET", "/a")];
        let suites = vec![suite("1", vec![step("GET", "{{base_url_shop}}/a", true)])];
        assert!(untested_endpoints(&suites, &catalog).is_empty());
    }

    #[test]
    fn recent_activity_newest_first_and_capped() {
        let mut suites: Vec<(HttpTestSuite, Option<TestRun>)> = (0..11)
            .map(|i| {
                (
                    suite(&i.to_string(), Vec::new()),
                    Some(run(&format!("2026-12-{:02}T10:00:00Z", i + 1))),
                )
            })
            .collect();
        suites.push((suite("bad", Vec::new()), Some(run("garbage"))));
        let inputs = HomeInputs {
            suites,
            ..Default::default()
        };
        let rows = recent_activity(&inputs);
        assert_eq!(rows.len(), ACTIVITY_CAP);
        assert_eq!(rows[0].at, "2026-12-11T10:00:00Z");
        assert_eq!(rows[0].target, ActivityTarget::Suite("10".into()));
        assert!(rows.windows(2).all(|w| w[0].at >= w[1].at));

        // Dengan sedikit baris, waktu yang tidak terbaca berada paling akhir.
        let inputs = HomeInputs {
            suites: vec![
                (suite("bad", Vec::new()), Some(run("garbage"))),
                (suite("ok", Vec::new()), Some(run("2026-12-01T10:00:00Z"))),
            ],
            ..Default::default()
        };
        let rows = recent_activity(&inputs);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].at, "garbage");
    }

    #[test]
    fn summarize_reports_failing_checks_and_audit_verdict() {
        let result = |name: &str, severity, status| CheckResult {
            check_id: name.into(),
            name: name.into(),
            severity,
            status,
            connection: String::new(),
            row_count: Some(1),
            truncated: false,
            tolerance: 0,
            error: None,
            columns: Vec::new(),
            sample: Vec::new(),
            time_ms: 0,
            sql: String::new(),
            previous_rows: None,
        };
        let checks = CheckRun {
            finished_at: "2026-12-02T00:00:00Z".into(),
            results: vec![
                result("Healthy one", CheckSeverity::Info, CheckStatus::Healthy),
                result(
                    "Orphan orders",
                    CheckSeverity::Critical,
                    CheckStatus::Failing,
                ),
            ],
            ..Default::default()
        };
        let audit = AuditRun {
            finished_at: "2026-12-03T00:00:00Z".into(),
            findings: vec![Finding {
                check: "DB-ACC-001".into(),
                fingerprint: "f1".into(),
                severity: Severity::High,
                source: FindingSource::Rule,
                ..Default::default()
            }],
            ..Default::default()
        };
        let inputs = HomeInputs {
            audit: Some((audit, AuditSettings::default())),
            checks_defined: 2,
            checks: Some(checks),
            ..Default::default()
        };
        let home = summarize(&inputs);
        let c = home.checks.unwrap();
        assert_eq!(c.failing, vec!["Orphan orders".to_string()]);
        let a = home.audit.unwrap();
        assert_eq!(a.verdict, "At risk");
        assert_eq!(a.level, HomeLevel::Bad);
        assert_eq!(c.level, HomeLevel::Bad);
        assert_eq!(a.open, 1);
        assert_eq!(home.checks_defined, 2);
        assert_eq!(home.activity.len(), 2);
        assert_eq!(home.activity[0].target, ActivityTarget::SecurityAudit);
    }

    #[test]
    fn levels_follow_the_verdicts() {
        // Audit tanpa temuan: bersih.
        let clean = audit_row(&AuditRun::default(), &AuditSettings::default());
        assert_eq!(clean.verdict, "Clean");
        assert_eq!(clean.level, HomeLevel::Good);
        // Data check tanpa hasil gagal: sehat.
        let healthy = checks_row(&CheckRun::default());
        assert_eq!(healthy.verdict, "HEALTHY");
        assert_eq!(healthy.level, HomeLevel::Good);
        // Run test yang tidak selesai tidak diberi warna lulus atau gagal.
        let r = run_row(&run("2026-12-01T10:00:00Z"));
        let expected = match r.verdict {
            "PASS" => HomeLevel::Good,
            "PASS WITH DEVIATIONS" => HomeLevel::Warn,
            "FAIL" => HomeLevel::Bad,
            _ => HomeLevel::Neutral,
        };
        assert_eq!(r.level, expected);
    }

    #[test]
    fn coverage_is_tested_share_of_the_catalog() {
        let home = ProjectHome::default();
        assert_eq!(home.coverage(), None);
        let home = ProjectHome {
            catalog_size: 4,
            untested: vec!["GET /a".into()],
            ..Default::default()
        };
        assert_eq!(home.coverage(), Some(0.75));
        // Daftar tanpa test tidak pernah membuat cakupan negatif.
        let home = ProjectHome {
            catalog_size: 1,
            untested: vec!["GET /a".into(), "GET /b".into()],
            ..Default::default()
        };
        assert_eq!(home.coverage(), Some(0.0));
    }

    #[test]
    fn summarize_without_runs_is_empty_not_error() {
        let inputs = HomeInputs {
            suites: vec![(suite("1", vec![step("GET", "/a", true)]), None)],
            catalog: vec![req("GET", "/a")],
            ..Default::default()
        };
        let home = summarize(&inputs);
        assert_eq!(home.suites.len(), 1);
        assert_eq!(home.suites[0].last, None);
        assert_eq!(home.suites[0].steps, 1);
        assert!(home.audit.is_none());
        assert!(home.checks.is_none());
        assert_eq!(home.catalog_size, 1);
        assert!(home.untested.is_empty());
        assert!(home.activity.is_empty());
    }

    #[test]
    fn migration_card_shows_folder_errors() {
        let home = ProjectHome {
            migration_error: Some("Duplicate migration version 3: a and b".into()),
            ..Default::default()
        };
        assert_eq!(
            home.migration_card(),
            MigrationCard::Error("Duplicate migration version 3: a and b".into())
        );
        let home = ProjectHome {
            migration_files: Some(0),
            ..Default::default()
        };
        assert_eq!(home.migration_card(), MigrationCard::Empty);
        let home = ProjectHome {
            migration_files: Some(4),
            ..Default::default()
        };
        assert_eq!(home.migration_card(), MigrationCard::NotConnected(4));
    }
}
