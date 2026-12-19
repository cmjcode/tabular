//! Temuan "What to fix": hasil run diterjemahkan menjadi daftar hal yang harus
//! diperbaiki, masing-masing dengan pihak yang perlu bertindak (environment,
//! API, atau tes), saran satu kalimat, dan satu tindakan.
//!
//! Modul ini headless dan deterministik (tanpa AI). Dipakai tab Integration
//! Testing (`window_egui::integration_test_results`), laporan
//! ([`crate::http_test_report`]), CLI `tabular test run`, dan tool MCP
//! `get_test_run`.
//!
//! Langkah yang tidak terkirim (Blocked) tidak menjadi temuan sendiri; namanya
//! dicatat di bawah temuan penyebabnya, atau menjadi temuan "missing value"
//! bila penyebabnya variabel yang tidak disediakan siapa pun.

use std::collections::{HashMap, HashSet};

use serde::Serialize;

use crate::http_test_quick::{LOGIN_STEP_ID, is_login_request};
use crate::http_tests::{
    AssertOp, HttpTestStep, HttpTestSuite, StepOutcome, StepPhase, StepResult, TestRun,
    dependencies,
};

/// Siapa yang harus memperbaiki.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// Server, akun, atau variabel environment.
    Environment,
    /// Kode API (bug).
    Api,
    /// Definisi tes.
    Test,
    /// Belum jelas; perlu diperiksa.
    Unknown,
}

impl Owner {
    pub fn label(self) -> &'static str {
        match self {
            Owner::Environment => "Environment",
            Owner::Api => "API bug",
            Owner::Test => "Test",
            Owner::Unknown => "Check",
        }
    }

    fn rank(self) -> u8 {
        match self {
            Owner::Environment => 0,
            Owner::Api => 1,
            Owner::Test => 2,
            Owner::Unknown => 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    ServerUnreachable,
    NoResponse,
    SignInFailed,
    MissingValue,
    NotAuthorized,
    EndpointNotFound,
    RequestRejected,
    ServerError,
    DataMismatch,
    WrongAnswer,
    CleanupFailed,
    DataLeftBehind,
    NotSent,
    /// Respons melanggar kontrak OpenAPI suite.
    ContractBroken,
}

/// Tindakan yang ditawarkan untuk satu temuan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum FixAction {
    RunAgain,
    CheckSignIn,
    SetVariable(String),
    /// Perbaiki definisi tes dengan AI ("Validate & fix").
    FixTestWithAi,
    /// Usulan perbaikan kode API dengan AI.
    FixApiCode,
    OpenStep,
}

impl FixAction {
    /// Label tombol di UI.
    pub fn label(&self) -> String {
        match self {
            FixAction::RunAgain => "Run again".into(),
            FixAction::CheckSignIn => "Check sign-in".into(),
            FixAction::SetVariable(v) => format!("Set {v}"),
            FixAction::FixTestWithAi => "Fix the test with AI".into(),
            FixAction::FixApiCode => "Fix the API code with AI".into(),
            FixAction::OpenStep => "Open step".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub owner: Owner,
    /// Langkah penyebab (id). Kosong untuk temuan tingkat run.
    pub step_id: String,
    pub step_name: String,
    /// Satu kalimat: apa yang terjadi.
    pub title: String,
    /// Bukti: status, expected vs actual, potongan body (sudah disamarkan runner).
    pub detail: String,
    /// Satu kalimat: apa yang dilakukan.
    pub advice: String,
    pub action: FixAction,
    /// Nama langkah yang tidak dikirim karena temuan ini.
    pub blocked: Vec<String>,
}

/// Batas karakter potongan body di `detail`.
const BODY_CHARS: usize = 300;

/// Langkah mengharapkan jawaban sukses (bukan uji negatif seperti `equals 404`).
pub fn expects_success(step: &HttpTestStep) -> bool {
    let status: Vec<_> = step
        .assertions
        .iter()
        .filter(|a| a.target.trim().eq_ignore_ascii_case("status"))
        .collect();
    if status.is_empty() {
        return true;
    }
    status.iter().any(|a| {
        let v = a.value.trim();
        match a.op {
            AssertOp::Equals | AssertOp::Matches | AssertOp::Contains => v.starts_with('2'),
            AssertOp::LessThan => v.parse::<u16>().is_ok_and(|n| n > 200 && n <= 400),
            AssertOp::NotEquals => !v.starts_with('2'),
            _ => false,
        }
    })
}

/// Bukti singkat dari hasil langkah.
fn evidence(r: &StepResult) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !r.method.is_empty() || !r.url.is_empty() {
        let status = if r.status > 0 {
            format!(" -> HTTP {}", r.status)
        } else {
            String::new()
        };
        lines.push(format!("{} {}{status}", r.method, r.url));
    }
    if let Some(e) = &r.error {
        lines.push(e.clone());
    }
    for a in crate::http_tests::failed_checks(r) {
        lines.push(format!(
            "Expected {}, got {}",
            a.assertion.describe(),
            a.actual.as_deref().unwrap_or("(missing)")
        ));
    }
    if let Some(db) = &r.db
        && !db.sql.is_empty()
    {
        lines.push(format!(
            "SQL: {}",
            crate::repo_scan::truncate_chars(&db.sql, BODY_CHARS)
        ));
    }
    let body = r.body_preview.trim();
    if !body.is_empty() && r.status > 0 && !(200..300).contains(&r.status) {
        lines.push(format!(
            "Answer: {}",
            crate::repo_scan::truncate_chars(&body.replace('\n', " "), BODY_CHARS)
        ));
    }
    lines.join("\n")
}

/// Klasifikasi satu langkah yang gagal atau tanpa respons.
fn step_finding(r: &StepResult, step: Option<&HttpTestStep>) -> Finding {
    let name = r.name.as_str();
    let wants_ok = step.is_none_or(expects_success);
    let is_login = step.is_some_and(|s| {
        s.id == LOGIN_STEP_ID || (s.kind.is_http() && is_login_request(&s.request))
    });
    let st = r.status;
    let (kind, owner, title, advice, action) = if r.outcome() == StepOutcome::Error {
        (
            FindingKind::NoResponse,
            Owner::Environment,
            format!("{name}: no answer from the server"),
            "The server did not respond in time or refused the connection. Check that it is running, then run again.",
            FixAction::RunAgain,
        )
    } else if is_login {
        (
            FindingKind::SignInFailed,
            Owner::Environment,
            format!("{name}: sign-in failed (HTTP {st})"),
            "Check the user name and password, or pick another sign-in request.",
            FixAction::CheckSignIn,
        )
    } else if r.phase == StepPhase::Cleanup {
        (
            FindingKind::CleanupFailed,
            Owner::Test,
            format!("{name}: test data was not removed (HTTP {st})"),
            "The cleanup request does not work, so test data may stay on the server. Let AI fix the test, or remove the data by hand.",
            FixAction::FixTestWithAi,
        )
    } else if !r.kind.is_http() {
        (
            FindingKind::DataMismatch,
            Owner::Api,
            format!("{name}: the API answered, but the database holds different data"),
            "The API reports success but did not store what it should. This is likely a bug in the API.",
            FixAction::FixApiCode,
        )
    } else if st >= 500 {
        (
            FindingKind::ServerError,
            Owner::Api,
            format!("{name}: the server failed (HTTP {st})"),
            "This is a bug in the API. Let AI propose a code fix, or check the server log.",
            FixAction::FixApiCode,
        )
    } else if matches!(st, 401 | 403) && wants_ok {
        (
            FindingKind::NotAuthorized,
            Owner::Environment,
            format!("{name}: not allowed (HTTP {st})"),
            "The test account is not signed in or lacks permission for this endpoint. Check the sign-in and the account's role.",
            FixAction::CheckSignIn,
        )
    } else if matches!(st, 404 | 405) && wants_ok {
        (
            FindingKind::EndpointNotFound,
            Owner::Test,
            format!("{name}: endpoint not found (HTTP {st})"),
            "The URL or method does not exist on this server. Let AI fix the test from the API code.",
            FixAction::FixTestWithAi,
        )
    } else if matches!(st, 400 | 409 | 422) && wants_ok {
        (
            FindingKind::RequestRejected,
            Owner::Test,
            format!("{name}: the server rejected the request (HTTP {st})"),
            "The test sends data the API does not accept. Let AI fix the test from the server's answer.",
            FixAction::FixTestWithAi,
        )
    } else if r.assertions.iter().all(|a| a.passed) && r.contract.iter().any(|a| !a.passed) {
        (
            FindingKind::ContractBroken,
            Owner::Api,
            format!("{name}: the answer does not match the OpenAPI contract"),
            "Fix the API or update the OpenAPI document.",
            FixAction::FixApiCode,
        )
    } else {
        (
            FindingKind::WrongAnswer,
            Owner::Unknown,
            format!("{name}: the answer was not as expected"),
            "Either the test expects the wrong thing or the API answers wrongly. Compare the expected and actual values.",
            FixAction::FixTestWithAi,
        )
    };
    Finding {
        kind,
        owner,
        step_id: r.step_id.clone(),
        step_name: r.name.clone(),
        title,
        detail: evidence(r),
        advice: advice.to_string(),
        action,
        blocked: Vec::new(),
    }
}

fn missing_value(var: &str) -> Finding {
    Finding {
        kind: FindingKind::MissingValue,
        owner: Owner::Environment,
        step_id: String::new(),
        step_name: String::new(),
        title: format!("{{{{{var}}}}} has no value"),
        detail: format!(
            "No step provides {{{{{var}}}}} and the project environment does not define it."
        ),
        advice: "Set it in the project environment or in the suite variables, then run again."
            .into(),
        action: FixAction::SetVariable(var.to_string()),
        blocked: Vec::new(),
    }
}

fn data_left_behind(suite: &HttpTestSuite, run: &TestRun) -> Option<Finding> {
    let mut items: Vec<String> = run
        .residue
        .iter()
        .map(|r| format!("{} ({} {}): {}", r.step_name, r.method, r.url, r.reason))
        .collect();
    items.extend(
        run.db_checks
            .iter()
            .filter(|c| c.rows.is_some_and(|n| n > 0))
            .map(|c| {
                format!(
                    "{} row(s) in {}.{}",
                    c.rows.unwrap_or(0),
                    c.connection,
                    c.table
                )
            }),
    );
    if items.is_empty() {
        return None;
    }
    let first = run.residue.first();
    Some(Finding {
        kind: FindingKind::DataLeftBehind,
        owner: Owner::Test,
        step_id: first
            .and_then(|r| suite.steps.get(r.step_index))
            .map(|s| s.id.clone())
            .unwrap_or_default(),
        step_name: first.map(|r| r.step_name.clone()).unwrap_or_default(),
        title: format!("Test data may be left behind ({} item(s))", items.len()),
        detail: items.join("\n"),
        advice: "Add or fix a cleanup step for this data, or remove it by hand.".into(),
        action: FixAction::OpenStep,
        blocked: Vec::new(),
    })
}

/// Daftar hal yang harus diperbaiki dari satu run. Urutan: Environment, API,
/// Test, lalu Check; di dalam tiap kelompok menurut urutan eksekusi.
pub fn findings(suite: &HttpTestSuite, run: &TestRun) -> Vec<Finding> {
    if let Some(e) = &run.preflight_error {
        return vec![Finding {
            kind: FindingKind::ServerUnreachable,
            owner: Owner::Environment,
            step_id: String::new(),
            step_name: String::new(),
            title: "The server could not be reached; nothing was sent".into(),
            detail: e.clone(),
            advice:
                "Start the server or check the base URL in the project environment, then run again."
                    .into(),
            action: FixAction::RunAgain,
            blocked: Vec::new(),
        }];
    }
    let deps = dependencies(suite);
    let by_id: HashMap<&str, usize> = suite
        .steps
        .iter()
        .enumerate()
        .map(|(i, s)| (s.id.as_str(), i))
        .collect();
    // Semua variabel yang disediakan langkah mana pun di suite.
    let provided: HashSet<&str> = deps
        .iter()
        .flat_map(|d| d.provides.iter().map(String::as_str))
        .collect();

    let mut out: Vec<Finding> = Vec::new();
    // (iterasi, id langkah) → indeks temuan yang menjadi akar masalahnya.
    // Tiap baris data set punya akar sendiri.
    let mut root: HashMap<(Option<u32>, String), usize> = HashMap::new();
    let row_title = |title: String, r: &StepResult| match r.iteration {
        Some(n) => format!("{title} (row {n})"),
        None => title,
    };
    let mut missing: HashMap<String, usize> = HashMap::new();

    for r in &run.results {
        let step_idx = by_id.get(r.step_id.as_str()).copied();
        let step = step_idx.map(|i| &suite.steps[i]);
        match r.outcome() {
            StepOutcome::Passed | StepOutcome::Skipped => {}
            StepOutcome::Failed | StepOutcome::Error => {
                root.insert((r.iteration, r.step_id.clone()), out.len());
                let mut f = step_finding(r, step);
                f.title = row_title(f.title, r);
                out.push(f);
            }
            StepOutcome::Blocked => {
                // Run yang di-abort: cleanup sengaja tidak dijalankan user.
                if run.aborted && r.phase == StepPhase::Cleanup {
                    continue;
                }
                let parent = step_idx.and_then(|i| {
                    deps[i]
                        .depends_on
                        .iter()
                        .find_map(|&p| root.get(&(r.iteration, suite.steps[p].id.clone())).copied())
                });
                let orphan = r.unresolved.iter().find(|v| !provided.contains(v.as_str()));
                let target = match (parent, orphan) {
                    (Some(p), _) => Some(p),
                    (None, Some(var)) => Some(*missing.entry(var.clone()).or_insert_with(|| {
                        out.push(missing_value(var));
                        out.len() - 1
                    })),
                    (None, None) if !out.is_empty() => Some(0),
                    (None, None) => None,
                };
                match target {
                    Some(t) => {
                        out[t].blocked.push(r.name.clone());
                        root.insert((r.iteration, r.step_id.clone()), t);
                    }
                    None => {
                        root.insert((r.iteration, r.step_id.clone()), out.len());
                        out.push(Finding {
                            kind: FindingKind::NotSent,
                            owner: Owner::Unknown,
                            step_id: r.step_id.clone(),
                            step_name: r.name.clone(),
                            title: row_title(format!("{}: not sent", r.name), r),
                            detail: r.note.clone().unwrap_or_default(),
                            advice: "Open the step to see what it needs.".into(),
                            action: FixAction::OpenStep,
                            blocked: Vec::new(),
                        });
                    }
                }
            }
        }
    }
    out.extend(data_left_behind(suite, run));
    // Stabil: urutan eksekusi dipertahankan di dalam tiap kelompok.
    out.sort_by_key(|f| f.owner.rank());
    out
}

/// Id langkah yang punya temuan dengan tindakan `action` (untuk tombol gabungan).
pub fn step_ids_with(findings: &[Finding], action: &FixAction) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in findings {
        if f.action == *action && !f.step_id.is_empty() && !out.contains(&f.step_id) {
            out.push(f.step_id.clone());
        }
    }
    out
}

/// Teks polos untuk CLI.
pub fn to_text(findings: &[Finding]) -> String {
    if findings.is_empty() {
        return "What to fix: nothing. Every step passed.\n".into();
    }
    let mut o = format!("What to fix ({}):\n", findings.len());
    for (n, f) in findings.iter().enumerate() {
        o.push_str(&format!(
            "{:>3}. [{}] {}\n",
            n + 1,
            f.owner.label(),
            f.title
        ));
        o.push_str(&format!("     {}\n", f.advice));
        for line in f.detail.lines().filter(|l| !l.trim().is_empty()) {
            o.push_str(&format!("       {line}\n"));
        }
        if !f.blocked.is_empty() {
            o.push_str(&format!(
                "     Not sent because of this: {}\n",
                f.blocked.join(", ")
            ));
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_tests::{AssertResult, Assertion, Extract, Residue, StepKind};

    fn step(id: &str, name: &str, phase: StepPhase) -> HttpTestStep {
        HttpTestStep {
            id: id.into(),
            name: name.into(),
            phase,
            enabled: true,
            assertions: vec![Assertion {
                target: "status".into(),
                op: AssertOp::Equals,
                value: "201".into(),
            }],
            ..Default::default()
        }
    }

    fn result(s: &HttpTestStep, status: u16, pass: bool) -> StepResult {
        StepResult {
            step_id: s.id.clone(),
            name: s.name.clone(),
            phase: s.phase,
            kind: s.kind,
            method: "POST".into(),
            url: "http://h/x".into(),
            status,
            assertions: vec![AssertResult {
                assertion: s.assertions[0].clone(),
                passed: pass,
                actual: Some(status.to_string()),
            }],
            ..Default::default()
        }
    }

    fn blocked(s: &HttpTestStep, unresolved: &[&str]) -> StepResult {
        StepResult {
            step_id: s.id.clone(),
            name: s.name.clone(),
            phase: s.phase,
            blocked: true,
            unresolved: unresolved.iter().map(|v| v.to_string()).collect(),
            note: Some("Missing variable(s)".into()),
            ..Default::default()
        }
    }

    fn suite(steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            id: "x".into(),
            steps,
            ..Default::default()
        }
    }

    fn run(results: Vec<StepResult>) -> TestRun {
        TestRun {
            results,
            ..Default::default()
        }
    }

    #[test]
    fn findings_are_per_data_row() {
        let mut a = step("a", "Create", StepPhase::Test);
        a.request.url = "{{base}}/x".into();
        a.extract.push(Extract {
            var: "id".into(),
            from: "json:$.id".into(),
        });
        let mut b = step("b", "Read", StepPhase::Test);
        b.request.url = "{{base}}/x/{{id}}?t={{token}}".into();
        let steps = vec![a, b];
        let at = |mut r: StepResult, it: u32| {
            r.iteration = Some(it);
            r
        };
        let results = vec![
            at(result(&steps[0], 500, false), 1),
            at(blocked(&steps[1], &["id"]), 1),
            at(result(&steps[0], 201, true), 2),
            // Baris 2: Create lulus, Read terblokir karena variabel lain.
            at(blocked(&steps[1], &["token"]), 2),
        ];
        let f = findings(&suite(steps), &run(results));
        let server = f
            .iter()
            .find(|x| x.kind == FindingKind::ServerError)
            .expect("server error");
        assert!(server.title.contains("row 1"), "{}", server.title);
        assert_eq!(server.blocked.len(), 1, "{f:?}");
        assert!(
            f.iter().any(|x| x.kind == FindingKind::MissingValue),
            "row 2 is blocked by the missing token, not by row 1: {f:?}"
        );
    }

    #[test]
    fn contract_only_failures_have_a_cause() {
        let steps = vec![step("a", "Get user", StepPhase::Test)];
        let mut r = result(&steps[0], 201, true);
        r.contract_enforced = true;
        r.contract.push(AssertResult {
            assertion: Assertion {
                target: "contract:body".into(),
                op: AssertOp::MatchesSchema,
                value: String::new(),
            },
            passed: false,
            actual: Some("$.id: expected integer, got string".into()),
        });
        let f = findings(&suite(steps), &run(vec![r]));
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].kind, FindingKind::ContractBroken);
        assert_eq!(f[0].owner, Owner::Api);
        assert!(f[0].advice.contains("OpenAPI document"), "{}", f[0].advice);
        assert!(
            f[0].detail.contains("$.id: expected integer"),
            "{}",
            f[0].detail
        );
    }

    #[test]
    fn classifies_by_status_and_orders_by_owner() {
        let s = |id: &str| step(id, id, StepPhase::Test);
        let steps = vec![s("a"), s("b"), s("c"), s("d"), s("e"), s("f")];
        let mut err = result(&steps[5], 0, true);
        err.error = Some("connection refused".into());
        let results = vec![
            result(&steps[0], 500, false),
            result(&steps[1], 422, false),
            result(&steps[2], 404, false),
            result(&steps[3], 401, false),
            result(&steps[4], 200, false),
            err,
        ];
        let f = findings(&suite(steps), &run(results));
        let kinds: Vec<FindingKind> = f.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [
                FindingKind::NotAuthorized,
                FindingKind::NoResponse,
                FindingKind::ServerError,
                FindingKind::RequestRejected,
                FindingKind::EndpointNotFound,
                FindingKind::WrongAnswer,
            ]
        );
        assert_eq!(f[2].action, FixAction::FixApiCode);
        assert!(f[2].detail.contains("Expected status equals 201, got 500"));
    }

    #[test]
    fn negative_tests_are_not_called_rejections() {
        let mut s = step("n", "Unknown id", StepPhase::Test);
        s.assertions[0].value = "404".into();
        let r = result(&s, 422, false);
        assert!(!expects_success(&s));
        let f = findings(&suite(vec![s]), &run(vec![r]));
        assert_eq!(f[0].kind, FindingKind::WrongAnswer);
    }

    #[test]
    fn login_cleanup_and_db_steps() {
        let login = step(LOGIN_STEP_ID, "Sign in", StepPhase::Setup);
        let clean = step("c", "Delete", StepPhase::Cleanup);
        let mut db = step("d", "Balance", StepPhase::Test);
        db.kind = StepKind::DbQuery;
        let f = findings(
            &suite(vec![login.clone(), db.clone(), clean.clone()]),
            &run(vec![
                result(&login, 401, false),
                result(&db, 0, false),
                result(&clean, 500, false),
            ]),
        );
        let kinds: Vec<FindingKind> = f.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            [
                FindingKind::SignInFailed,
                FindingKind::DataMismatch,
                FindingKind::CleanupFailed,
            ]
        );
    }

    #[test]
    fn blocked_steps_go_under_their_cause() {
        let mut create = step("s1", "Create PO", StepPhase::Test);
        create.extract = vec![Extract {
            var: "po_id".into(),
            from: "json:$.id".into(),
        }];
        let mut approve = step("s2", "Approve PO", StepPhase::Test);
        approve.request.url = "http://h/po/{{po_id}}/approve".into();
        let mut receive = step("s3", "Receive PO", StepPhase::Test);
        receive.request.url = "http://h/po/{{po_id}}/receive".into();
        let mut report = step("s4", "Report", StepPhase::Test);
        report.request.url = "{{report_url}}/x".into();
        let steps = vec![
            create.clone(),
            approve.clone(),
            receive.clone(),
            report.clone(),
        ];
        let f = findings(
            &suite(steps),
            &run(vec![
                result(&create, 500, false),
                blocked(&approve, &["po_id"]),
                blocked(&receive, &["po_id"]),
                blocked(&report, &["report_url"]),
            ]),
        );
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].kind, FindingKind::MissingValue);
        assert_eq!(f[0].action, FixAction::SetVariable("report_url".into()));
        assert_eq!(f[0].blocked, ["Report"]);
        assert_eq!(f[1].kind, FindingKind::ServerError);
        assert_eq!(f[1].blocked, ["Approve PO", "Receive PO"]);
    }

    #[test]
    fn preflight_and_residue() {
        let s = step("s1", "Create", StepPhase::Test);
        let mut r = run(vec![]);
        r.preflight_error = Some("connection refused".into());
        let f = findings(&suite(vec![s.clone()]), &r);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, FindingKind::ServerUnreachable);

        let mut r = run(vec![result(&s, 201, true)]);
        r.residue = vec![Residue {
            step_index: 0,
            step_name: "Create".into(),
            method: "POST".into(),
            url: "http://h/x".into(),
            ids: vec![],
            reason: "no cleanup step".into(),
            iteration: None,
        }];
        let f = findings(&suite(vec![s]), &r);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].kind, FindingKind::DataLeftBehind);
        assert_eq!(f[0].step_id, "s1");
    }

    #[test]
    fn all_passed_means_no_findings() {
        let s = step("s1", "Create", StepPhase::Test);
        let f = findings(&suite(vec![s.clone()]), &run(vec![result(&s, 201, true)]));
        assert!(f.is_empty());
        assert!(to_text(&f).contains("nothing"));
    }

    #[test]
    fn step_ids_with_dedups() {
        let s = step("s1", "A", StepPhase::Test);
        let f = findings(&suite(vec![s.clone()]), &run(vec![result(&s, 500, false)]));
        assert_eq!(step_ids_with(&f, &FixAction::FixApiCode), ["s1"]);
        assert!(step_ids_with(&f, &FixAction::RunAgain).is_empty());
    }
}
