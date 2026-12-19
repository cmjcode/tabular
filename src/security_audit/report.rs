//! Laporan Security Audit: satu [`ReportDoc`] yang dirender ke Markdown,
//! HTML, JSON (dan PDF di `pdf.rs`) supaya isi setiap format sama.

use std::collections::HashSet;
use std::fmt::Write as _;

use serde::Serialize;

use super::api::API_CHECKS;
use super::code::CODE_CHECKS;
use super::db_checks::{CheckInfo, DB_CHECKS};
use super::model::{
    AiStatus, AuditRun, AuditSettings, Finding, FindingSource, Scope, Severity, diff,
};

pub const TITLE: &str = "Security Audit Report";
pub const CONFIDENTIAL: &str = "Confidential: contains details of security weaknesses";

pub const H_SUMMARY: &str = "1. Executive summary";
pub const H_SCOPE: &str = "2. Scope and method";
pub const H_OVERVIEW: &str = "3. Findings overview";
pub const H_DETAILS: &str = "4. Detailed findings";
pub const H_AI: &str = "5. AI suggestions (verify before acting)";
pub const H_ACCEPTED: &str = "6. Accepted risks";
pub const H_FIXED: &str = "7. Fixed since the previous audit";
pub const H_NOT_CHECKED: &str = "8. Not checked";
pub const H_APPENDIX_A: &str = "Appendix A. Checks performed";
pub const H_APPENDIX_B: &str = "Appendix B. Severity scale";

pub const NONE: &str = "None.";
pub const OVERVIEW_COLUMNS: [&str; 6] = ["ID", "Severity", "Check", "Finding", "Target", "Status"];

const METHOD_DB: &str =
    "Database checks read catalog views with read-only statements; no table data is read.";
const METHOD_API: &str = "API checks send only the GET and HEAD requests saved in the project, once with and once without credentials, and inspect status, headers and JSON key names.";
const METHOD_CODE: &str =
    "Source code checks read the files of the repository on this computer with fixed patterns.";
/// Kalimat metode untuk scope Active API (ADR 0053).
const METHOD_ACTIVE: &str = "Active API tests ran on an environment the operator allowed (never Production): crafted requests with two test accounts (object access), extra fields on one chosen write step inside its test suite, short request bursts (rate limits) and detection-only payloads in query parameters. Only status codes, header names, JSON key names and counts were kept.";
/// Kalimat metode untuk pencarian kerentanan dependensi (`{mode}` = online/offline).
const METHOD_DEPS: &str = "Dependencies were checked against the OSV database ({mode}); only package names and versions were sent.";
const METHOD_AI: &str = "An AI assistant reviewed the findings and proposed further ones; it received names and settings, and read source code from a private copy of the last commit. Its proposals are listed separately and do not affect the verdict.";

pub const LIMITATIONS: [&str; 4] = [
    "This is an automated configuration and code review, not a penetration test.",
    "Checks marked \"Not checked\" could not run; their absence from the findings does not mean the area is safe.",
    "Sensitive data is recognised by column and field names, not by reading values.",
    "The report makes no statement of compliance with any standard.",
];

pub const SEVERITY_SCALE: [&str; 5] = [
    "Critical: exploitable now with direct loss of data or access.",
    "High: likely to lead to unauthorised access or data exposure.",
    "Medium: weakens a protection; fix in the normal release cycle.",
    "Low: hardening.",
    "Info: for awareness and inventory.",
];

/// Isi laporan yang sudah tersusun; semua format dirender dari sini supaya isinya sama.
#[derive(Debug, Clone, Serialize)]
pub struct ReportDoc {
    pub title: String,
    pub project: String,
    pub environment: String,
    pub date: String,
    pub run_id: String,
    pub operator: String,
    pub verdict: String,
    /// Temuan aturan terbuka: critical, high, medium, low, info.
    pub counts: [usize; 5],
    pub by_scope: Vec<(String, usize)>,
    pub new_count: usize,
    pub fixed_count: usize,
    pub has_previous: bool,
    pub summary: Vec<String>,
    pub top_risks: Vec<String>,
    pub scope_items: Vec<(String, Vec<String>)>,
    pub method: Vec<String>,
    pub limitations: Vec<String>,
    pub ai_lines: Vec<String>,
    pub findings: Vec<ReportFinding>,
    pub suggestions: Vec<ReportFinding>,
    /// Temuan, alasan, tanggal.
    pub accepted: Vec<(ReportFinding, String, String)>,
    pub fixed: Vec<String>,
    /// check, target, alasan.
    pub not_checked: Vec<(String, String, String)>,
    /// id cek, judul, referensi.
    pub catalogue: Vec<(String, String, String)>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReportFinding {
    pub id: String,
    pub severity: Severity,
    pub scope: String,
    pub category: String,
    pub check: String,
    pub title: String,
    pub target: String,
    /// "New" | "Open" | "Accepted"
    pub status: String,
    pub evidence: String,
    pub advice: String,
    pub reference: String,
    pub ai_verdict: Option<String>,
    pub ai_note: Option<String>,
    pub ai_fix: Option<String>,
    pub ai_severity: Option<String>,
}

const SCOPES: [Scope; 4] = [Scope::Database, Scope::Api, Scope::Code, Scope::ActiveApi];

fn scope_rank(s: Scope) -> usize {
    SCOPES.iter().position(|x| *x == s).unwrap_or(SCOPES.len())
}

fn severity_index(s: Severity) -> usize {
    Severity::ALL.iter().position(|x| *x == s).unwrap_or(4)
}

/// Urutan laporan: severity turun, lalu scope, check, target.
fn report_order(a: &Finding, b: &Finding) -> std::cmp::Ordering {
    b.severity
        .cmp(&a.severity)
        .then_with(|| scope_rank(a.scope).cmp(&scope_rank(b.scope)))
        .then_with(|| a.check.cmp(&b.check))
        .then_with(|| a.target.cmp(&b.target))
}

fn long_date(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|d| d.format("%-d %B %Y").to_string())
        .unwrap_or_else(|_| rfc3339.to_string())
}

fn report_finding(f: &Finding, id: String, status: &str) -> ReportFinding {
    ReportFinding {
        id,
        severity: f.severity,
        scope: f.scope.label().to_string(),
        category: f.category.label().to_string(),
        check: f.check.clone(),
        title: f.title.clone(),
        target: f.target.clone(),
        status: status.to_string(),
        evidence: f.evidence.clone(),
        advice: f.advice.clone(),
        reference: f.reference.clone(),
        ai_verdict: f.ai.as_ref().map(|a| a.verdict.label().to_string()),
        ai_note: f
            .ai
            .as_ref()
            .map(|a| a.note.clone())
            .filter(|s| !s.is_empty()),
        ai_fix: f
            .ai
            .as_ref()
            .map(|a| a.fix.clone())
            .filter(|s| !s.is_empty()),
        ai_severity: f
            .ai
            .as_ref()
            .and_then(|a| a.severity)
            .map(|s| s.label().to_string()),
    }
}

/// "a", "a and b", "a, b and c".
fn join_and(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn ai_line(what: &str, status: &AiStatus) -> String {
    match status {
        AiStatus::NotRequested => format!("{what}: not requested."),
        AiStatus::Used { backend } => format!("{what}: done by {backend}."),
        AiStatus::Failed { reason } => format!("{what}: did not complete ({reason})."),
    }
}

pub fn build(run: &AuditRun, settings: &AuditSettings, previous: Option<&AuditRun>) -> ReportDoc {
    let ran = |s: Scope| run.scopes.contains(&s);
    let environment = run
        .environment
        .clone()
        .unwrap_or_else(|| "All environments".to_string());
    let date = long_date(&run.started_at);
    let changes = diff(previous, run);
    let new_set: HashSet<&String> = changes.new.iter().collect();

    let mut rule: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Rule)
        .collect();
    rule.sort_by(|a, b| report_order(a, b));
    let mut findings = Vec::new();
    let mut accepted = Vec::new();
    let mut counts = [0usize; 5];
    let mut by_scope_counts = [0usize; SCOPES.len()];
    for f in rule {
        if let Some(entry) = settings.accepted_entry(&f.fingerprint) {
            let id = format!("A-{:03}", accepted.len() + 1);
            accepted.push((
                report_finding(f, id, "Accepted"),
                entry.reason.clone(),
                entry.day().to_string(),
            ));
            continue;
        }
        let status = if previous.is_some() && new_set.contains(&f.fingerprint) {
            "New"
        } else {
            "Open"
        };
        counts[severity_index(f.severity)] += 1;
        if let Some(i) = SCOPES.iter().position(|s| *s == f.scope) {
            by_scope_counts[i] += 1;
        }
        let id = format!("F-{:03}", findings.len() + 1);
        findings.push(report_finding(f, id, status));
    }

    let mut ai: Vec<&Finding> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Ai)
        .collect();
    ai.sort_by(|a, b| report_order(a, b));
    let suggestions: Vec<ReportFinding> = ai
        .iter()
        .enumerate()
        .map(|(i, f)| report_finding(f, format!("S-{:03}", i + 1), "Open"))
        .collect();

    let verdict = run.verdict(settings).to_string();
    let open: usize = counts.iter().sum();

    let mut covered = Vec::new();
    if ran(Scope::Database) {
        covered.push(format!("{} database connection(s)", run.counts.connections));
    }
    if ran(Scope::Api) {
        covered.push(format!("{} API request(s)", run.counts.requests));
    }
    if ran(Scope::Code) {
        covered.push(format!(
            "{} source repository(ies)",
            run.counts.repositories
        ));
    }
    let project = run.project_name.clone();
    let mut first = format!("This audit of {project} ({environment}) on {date}");
    if !covered.is_empty() {
        let _ = write!(first, " covered {}", join_and(&covered));
    }
    first.push('.');
    let summary = vec![
        first,
        format!(
            "It found {open} open finding(s): {} critical, {} high, {} medium, {} low and {} informational.",
            counts[0], counts[1], counts[2], counts[3], counts[4]
        ),
        match verdict.as_str() {
            "At risk" => "Findings rated High or Critical need action before the next release.",
            "Attention" => {
                "No High or Critical finding is open; the remaining findings should be planned."
            }
            "Incomplete" => {
                "Some areas could not be checked (see Not checked); this result does not show that they are safe."
            }
            _ => "No open finding remains.",
        }
        .to_string(),
    ];

    let top_risks = findings
        .iter()
        .take(5)
        .map(|f| {
            format!(
                "{} {}: {} ({})",
                f.id,
                f.severity.label(),
                f.title,
                f.target
            )
        })
        .collect();

    let by_scope = SCOPES
        .iter()
        .enumerate()
        .filter(|(_, s)| ran(**s))
        .map(|(i, s)| (s.label().to_string(), by_scope_counts[i]))
        .collect();

    let mut scope_items = Vec::new();
    for (scope, prefix) in [
        (Scope::Database, "db: "),
        (Scope::Api, "api: "),
        (Scope::Code, "code: "),
        (Scope::ActiveApi, "active: "),
    ] {
        if ran(scope) {
            let items = run
                .targets
                .iter()
                .filter_map(|t| t.strip_prefix(prefix).map(str::to_string))
                .collect();
            scope_items.push((scope.label().to_string(), items));
        }
    }

    let mut method = Vec::new();
    if ran(Scope::Database) {
        method.push(METHOD_DB.to_string());
    }
    if ran(Scope::Api) {
        method.push(METHOD_API.to_string());
    }
    if ran(Scope::Code) {
        method.push(METHOD_CODE.to_string());
    }
    if ran(Scope::ActiveApi) {
        method.push(METHOD_ACTIVE.to_string());
    }
    if let Some(mode) = &run.osv_mode {
        method.push(METHOD_DEPS.replace("{mode}", mode));
    }
    let ai_ran = |s: &AiStatus| !matches!(s, AiStatus::NotRequested);
    if ai_ran(&run.ai) || ai_ran(&run.ai_code) {
        method.push(METHOD_AI.to_string());
    }

    let mut ai_lines = Vec::new();
    if ran(Scope::Database) || ran(Scope::Api) {
        ai_lines.push(ai_line("AI review of database and API findings", &run.ai));
    }
    if ran(Scope::Code) {
        ai_lines.push(ai_line("AI review of source code", &run.ai_code));
        if ai_ran(&run.ai_code) {
            ai_lines.extend(run.code_basis.iter().map(|b| b.describe()));
        }
    }

    let fixed = previous
        .map(|p| {
            let gone: HashSet<&String> = changes.fixed.iter().collect();
            let mut seen = HashSet::new();
            p.findings
                .iter()
                .filter(|f| f.source == FindingSource::Rule && gone.contains(&f.fingerprint))
                .filter(|f| seen.insert(f.fingerprint.clone()))
                .map(|f| format!("{} {}", f.check, f.target))
                .collect()
        })
        .unwrap_or_default();

    let mut catalogue = Vec::new();
    for (scope, list) in [
        (Scope::Database, DB_CHECKS),
        (Scope::Api, API_CHECKS),
        (Scope::Code, CODE_CHECKS),
        (Scope::ActiveApi, super::active::ACTIVE_CHECKS),
    ] {
        if ran(scope) {
            catalogue.extend(list.iter().map(|c: &CheckInfo| {
                (
                    c.id.to_string(),
                    c.title.to_string(),
                    c.reference.to_string(),
                )
            }));
        }
    }

    ReportDoc {
        title: TITLE.to_string(),
        project,
        environment,
        date,
        run_id: run.run_id.clone(),
        operator: run.operator.clone(),
        verdict,
        counts,
        by_scope,
        new_count: findings.iter().filter(|f| f.status == "New").count(),
        fixed_count: changes.fixed.len(),
        has_previous: previous.is_some(),
        summary,
        top_risks,
        scope_items,
        method,
        limitations: LIMITATIONS.iter().map(|s| s.to_string()).collect(),
        ai_lines,
        findings,
        suggestions,
        accepted,
        fixed,
        not_checked: run
            .skipped
            .iter()
            .map(|s| (s.check.clone(), s.target.clone(), s.reason.clone()))
            .collect(),
        catalogue,
    }
}

/// Baris "n new and n fixed ..." atau "First audit of this project".
pub fn diff_line(doc: &ReportDoc) -> String {
    if doc.has_previous {
        format!(
            "{} new and {} fixed since the previous audit",
            doc.new_count, doc.fixed_count
        )
    } else {
        "First audit of this project".to_string()
    }
}

pub fn cover_lines(doc: &ReportDoc) -> Vec<String> {
    vec![
        format!("Project: {}", doc.project),
        format!("Environment: {}", doc.environment),
        format!("Date: {}", doc.date),
        format!("Run {}", doc.run_id),
        format!("Prepared by {} with Tabular", doc.operator),
        CONFIDENTIAL.to_string(),
    ]
}

// ─── Markdown ───────────────────────────────────────────────────────────────

/// Teks satu baris untuk Markdown: tanpa pemisah baris, tanpa tag HTML aktif.
fn md(s: &str) -> String {
    let flat: String = s
        .split(['\n', '\r'])
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    flat.replace('<', "\\<").replace('>', "\\>")
}

fn md_cell(s: &str) -> String {
    md(s).replace('|', "\\|")
}

fn md_table(out: &mut String, head: &[&str], rows: &[Vec<String>]) {
    let _ = writeln!(out, "| {} |", head.join(" | "));
    let _ = writeln!(
        out,
        "|{}|",
        head.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    );
    for r in rows {
        let cells: Vec<String> = r.iter().map(|c| md_cell(c)).collect();
        let _ = writeln!(out, "| {} |", cells.join(" | "));
    }
    out.push('\n');
}

fn md_finding(out: &mut String, f: &ReportFinding) {
    let _ = writeln!(out, "### {} {}\n", f.id, md(&f.title));
    let _ = writeln!(out, "- **Check:** {}", md(&f.check));
    let _ = writeln!(out, "- **Severity:** {}", f.severity.label());
    let _ = writeln!(out, "- **Category:** {}", md(&f.category));
    let _ = writeln!(out, "- **Target:** {}", md(&f.target));
    let _ = writeln!(out, "- **Evidence:** {}", md(&f.evidence));
    let _ = writeln!(out, "- **Recommendation:** {}", md(&f.advice));
    let _ = writeln!(out, "- **Reference:** {}", md(&f.reference));
    if let Some(v) = &f.ai_verdict {
        let _ = writeln!(
            out,
            "- **AI review ({}):** {}",
            md(v),
            md(f.ai_note.as_deref().unwrap_or(""))
        );
        if let Some(fix) = &f.ai_fix {
            let _ = writeln!(out, "- **Suggested fix:** {}", md(fix));
        }
        if let Some(s) = &f.ai_severity {
            let _ = writeln!(out, "- **AI proposed severity:** {}", md(s));
        }
    }
    out.push('\n');
}

fn md_list(out: &mut String, items: &[String]) {
    if items.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
        return;
    }
    for i in items {
        let _ = writeln!(out, "- {}", md(i));
    }
    out.push('\n');
}

pub fn to_markdown(doc: &ReportDoc) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", doc.title);
    for l in cover_lines(doc) {
        let _ = writeln!(out, "{}  ", md(&l));
    }
    out.push('\n');

    let _ = writeln!(out, "## {H_SUMMARY}\n");
    let _ = writeln!(out, "**Verdict: {}**\n", doc.verdict);
    for p in &doc.summary {
        let _ = writeln!(out, "{}\n", md(p));
    }
    let sev_rows: Vec<Vec<String>> = Severity::ALL
        .iter()
        .zip(doc.counts)
        .map(|(s, n)| vec![s.label().to_string(), n.to_string()])
        .collect();
    md_table(&mut out, &["Severity", "Open findings"], &sev_rows);
    let scope_rows: Vec<Vec<String>> = doc
        .by_scope
        .iter()
        .map(|(s, n)| vec![s.clone(), n.to_string()])
        .collect();
    if !scope_rows.is_empty() {
        md_table(&mut out, &["Scope", "Open findings"], &scope_rows);
    }
    let _ = writeln!(out, "{}\n", diff_line(doc));
    let _ = writeln!(out, "**Top risks**\n");
    md_list(&mut out, &doc.top_risks);

    let _ = writeln!(out, "## {H_SCOPE}\n");
    if doc.scope_items.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    }
    for (scope, items) in &doc.scope_items {
        let _ = writeln!(out, "**{scope}**\n");
        md_list(&mut out, items);
    }
    let _ = writeln!(out, "**Method**\n");
    md_list(&mut out, &doc.method);
    if !doc.ai_lines.is_empty() {
        md_list(&mut out, &doc.ai_lines);
    }
    let _ = writeln!(out, "**Limitations**\n");
    md_list(&mut out, &doc.limitations);

    let _ = writeln!(out, "## {H_OVERVIEW}\n");
    if doc.findings.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    } else {
        let rows: Vec<Vec<String>> = doc.findings.iter().map(overview_row).collect();
        md_table(&mut out, &OVERVIEW_COLUMNS, &rows);
    }

    let _ = writeln!(out, "## {H_DETAILS}\n");
    if doc.findings.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    }
    for f in &doc.findings {
        md_finding(&mut out, f);
    }

    let _ = writeln!(out, "## {H_AI}\n");
    if doc.suggestions.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    }
    for f in &doc.suggestions {
        md_finding(&mut out, f);
    }

    let _ = writeln!(out, "## {H_ACCEPTED}\n");
    if doc.accepted.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    } else {
        let rows: Vec<Vec<String>> = doc.accepted.iter().map(accepted_row).collect();
        md_table(&mut out, &["Finding", "Reason", "Date"], &rows);
    }

    let _ = writeln!(out, "## {H_FIXED}\n");
    md_list(&mut out, &doc.fixed);

    let _ = writeln!(out, "## {H_NOT_CHECKED}\n");
    if doc.not_checked.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    } else {
        let rows: Vec<Vec<String>> = doc
            .not_checked
            .iter()
            .map(|(c, t, r)| vec![c.clone(), t.clone(), r.clone()])
            .collect();
        md_table(&mut out, &["Check", "Target", "Reason"], &rows);
    }

    let _ = writeln!(out, "## {H_APPENDIX_A}\n");
    if doc.catalogue.is_empty() {
        let _ = writeln!(out, "{NONE}\n");
    } else {
        let rows: Vec<Vec<String>> = doc
            .catalogue
            .iter()
            .map(|(i, t, r)| vec![i.clone(), t.clone(), r.clone()])
            .collect();
        md_table(&mut out, &["Check", "Title", "Reference"], &rows);
    }

    let _ = writeln!(out, "## {H_APPENDIX_B}\n");
    let scale: Vec<String> = SEVERITY_SCALE.iter().map(|s| s.to_string()).collect();
    md_list(&mut out, &scale);
    out
}

pub fn overview_row(f: &ReportFinding) -> Vec<String> {
    vec![
        f.id.clone(),
        f.severity.label().to_string(),
        f.check.clone(),
        f.title.clone(),
        f.target.clone(),
        f.status.clone(),
    ]
}

pub fn accepted_row(a: &(ReportFinding, String, String)) -> Vec<String> {
    let (f, reason, at) = a;
    vec![
        format!("{} {} ({})", f.check, f.title, f.target),
        reason.clone(),
        at.clone(),
    ]
}

// ─── HTML ───────────────────────────────────────────────────────────────────

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

const CSS: &str = r#"
body{font-family:Helvetica,Arial,sans-serif;color:#1d1d1f;max-width:960px;margin:2rem auto;padding:0 1.5rem;line-height:1.45;font-size:14px}
h1{font-size:28px;margin:0 0 .5rem}h2{font-size:20px;border-bottom:2px solid #d0d4da;padding-bottom:.25rem;margin-top:2.2rem}h3{font-size:16px;margin:.2rem 0 .6rem}
.cover{border-left:6px solid #2f4a6d;padding:1rem 1.25rem;background:#f4f6f9;margin-bottom:2rem}.cover p{margin:.15rem 0}.confidential{color:#8a1c1c;font-weight:bold;margin-top:.6rem!important}
table{border-collapse:collapse;width:100%;margin:.6rem 0 1rem}th,td{border:1px solid #d0d4da;padding:.35rem .5rem;text-align:left;vertical-align:top}th{background:#eef1f5}
.verdict{font-size:18px;font-weight:bold}.finding{border:1px solid #d0d4da;border-radius:6px;padding:.8rem 1rem;margin:.8rem 0;page-break-inside: avoid;break-inside:avoid}
.finding dl{display:grid;grid-template-columns:11rem 1fr;gap:.25rem .75rem;margin:0}.finding dt{font-weight:bold;color:#4a5260}.finding dd{margin:0;word-break:break-word}
.sev{display:inline-block;padding:.05rem .45rem;border-radius:4px;color:#fff;font-size:12px;font-weight:bold}
.sev-critical{background:#8a1c1c}.sev-high{background:#c2410c}.sev-medium{background:#b7791f}.sev-low{background:#2f6f4f}.sev-info{background:#4a5260}
.ai{background:#f6f3fb;border-left:4px solid #6b4fa0;padding:.4rem .7rem;margin-top:.6rem}
@media print{body{margin:0;max-width:none;font-size:11pt}h2{page-break-after:avoid}tr{page-break-inside: avoid}.cover{page-break-after:always}}
"#;

fn h(s: &str) -> String {
    escape_html(s)
}

fn sev_badge(s: Severity) -> String {
    format!(
        "<span class=\"sev sev-{}\">{}</span>",
        s.label().to_ascii_lowercase(),
        s.label()
    )
}

fn html_table(out: &mut String, head: &[&str], rows: &[Vec<String>]) {
    out.push_str("<table><thead><tr>");
    for c in head {
        let _ = write!(out, "<th>{}</th>", h(c));
    }
    out.push_str("</tr></thead><tbody>");
    for r in rows {
        out.push_str("<tr>");
        for c in r {
            let _ = write!(out, "<td>{}</td>", h(c));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>\n");
}

fn html_list(out: &mut String, items: &[String]) {
    if items.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
        return;
    }
    out.push_str("<ul>");
    for i in items {
        let _ = write!(out, "<li>{}</li>", h(i));
    }
    out.push_str("</ul>\n");
}

fn html_finding(out: &mut String, f: &ReportFinding) {
    let _ = write!(
        out,
        "<div class=\"finding\"><h3>{} {}</h3><dl>",
        h(&f.id),
        h(&f.title)
    );
    let row = |out: &mut String, k: &str, v: String| {
        let _ = write!(out, "<dt>{}</dt><dd>{}</dd>", h(k), v);
    };
    row(out, "Check", h(&f.check));
    row(out, "Severity", sev_badge(f.severity));
    row(out, "Category", h(&f.category));
    row(out, "Target", h(&f.target));
    row(out, "Evidence", h(&f.evidence));
    row(out, "Recommendation", h(&f.advice));
    row(out, "Reference", h(&f.reference));
    out.push_str("</dl>");
    if let Some(v) = &f.ai_verdict {
        let _ = write!(
            out,
            "<div class=\"ai\"><p><strong>AI review ({})</strong>: {}</p>",
            h(v),
            h(f.ai_note.as_deref().unwrap_or(""))
        );
        if let Some(fix) = &f.ai_fix {
            let _ = write!(out, "<p><strong>Suggested fix</strong>: {}</p>", h(fix));
        }
        if let Some(s) = &f.ai_severity {
            let _ = write!(
                out,
                "<p><strong>AI proposed severity</strong>: {}</p>",
                h(s)
            );
        }
        out.push_str("</div>");
    }
    out.push_str("</div>\n");
}

pub fn to_html(doc: &ReportDoc) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>{} - {}</title><style>{CSS}</style></head><body>\n",
        h(&doc.title),
        h(&doc.project)
    );
    let _ = write!(out, "<section class=\"cover\"><h1>{}</h1>", h(&doc.title));
    for l in cover_lines(doc) {
        let class = if l == CONFIDENTIAL {
            " class=\"confidential\""
        } else {
            ""
        };
        let _ = write!(out, "<p{class}>{}</p>", h(&l));
    }
    out.push_str("</section>\n");

    let _ = writeln!(out, "<h2>{H_SUMMARY}</h2>");
    let _ = writeln!(out, "<p class=\"verdict\">Verdict: {}</p>", h(&doc.verdict));
    for p in &doc.summary {
        let _ = writeln!(out, "<p>{}</p>", h(p));
    }
    let sev_rows: Vec<Vec<String>> = Severity::ALL
        .iter()
        .zip(doc.counts)
        .map(|(s, n)| vec![s.label().to_string(), n.to_string()])
        .collect();
    html_table(&mut out, &["Severity", "Open findings"], &sev_rows);
    let scope_rows: Vec<Vec<String>> = doc
        .by_scope
        .iter()
        .map(|(s, n)| vec![s.clone(), n.to_string()])
        .collect();
    if !scope_rows.is_empty() {
        html_table(&mut out, &["Scope", "Open findings"], &scope_rows);
    }
    let _ = writeln!(out, "<p>{}</p>", h(&diff_line(doc)));
    out.push_str("<h3>Top risks</h3>");
    html_list(&mut out, &doc.top_risks);

    let _ = writeln!(out, "<h2>{H_SCOPE}</h2>");
    if doc.scope_items.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    }
    for (scope, items) in &doc.scope_items {
        let _ = write!(out, "<h3>{}</h3>", h(scope));
        html_list(&mut out, items);
    }
    out.push_str("<h3>Method</h3>");
    html_list(&mut out, &doc.method);
    if !doc.ai_lines.is_empty() {
        html_list(&mut out, &doc.ai_lines);
    }
    out.push_str("<h3>Limitations</h3>");
    html_list(&mut out, &doc.limitations);

    let _ = writeln!(out, "<h2>{H_OVERVIEW}</h2>");
    if doc.findings.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    } else {
        let rows: Vec<Vec<String>> = doc.findings.iter().map(overview_row).collect();
        html_table(&mut out, &OVERVIEW_COLUMNS, &rows);
    }

    let _ = writeln!(out, "<h2>{H_DETAILS}</h2>");
    if doc.findings.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    }
    for f in &doc.findings {
        html_finding(&mut out, f);
    }

    let _ = writeln!(out, "<h2>{}</h2>", h(H_AI));
    if doc.suggestions.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    }
    for f in &doc.suggestions {
        html_finding(&mut out, f);
    }

    let _ = writeln!(out, "<h2>{H_ACCEPTED}</h2>");
    if doc.accepted.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    } else {
        let rows: Vec<Vec<String>> = doc.accepted.iter().map(accepted_row).collect();
        html_table(&mut out, &["Finding", "Reason", "Date"], &rows);
    }

    let _ = writeln!(out, "<h2>{H_FIXED}</h2>");
    html_list(&mut out, &doc.fixed);

    let _ = writeln!(out, "<h2>{H_NOT_CHECKED}</h2>");
    if doc.not_checked.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    } else {
        let rows: Vec<Vec<String>> = doc
            .not_checked
            .iter()
            .map(|(c, t, r)| vec![c.clone(), t.clone(), r.clone()])
            .collect();
        html_table(&mut out, &["Check", "Target", "Reason"], &rows);
    }

    let _ = writeln!(out, "<h2>{H_APPENDIX_A}</h2>");
    if doc.catalogue.is_empty() {
        let _ = writeln!(out, "<p>{NONE}</p>");
    } else {
        let rows: Vec<Vec<String>> = doc
            .catalogue
            .iter()
            .map(|(i, t, r)| vec![i.clone(), t.clone(), r.clone()])
            .collect();
        html_table(&mut out, &["Check", "Title", "Reference"], &rows);
    }

    let _ = writeln!(out, "<h2>{H_APPENDIX_B}</h2>");
    let scale: Vec<String> = SEVERITY_SCALE.iter().map(|s| s.to_string()).collect();
    html_list(&mut out, &scale);
    out.push_str("</body></html>\n");
    out
}

// ─── JSON ───────────────────────────────────────────────────────────────────

pub fn to_json(doc: &ReportDoc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_else(|e| format!("{{\"error\":\"{e}\"}}"))
}

/// Isi berkas menurut ekstensi path: .pdf, .md, .json, selain itu HTML.
/// Satu pintu untuk semua format: `.sarif` → SARIF, selain itu
/// `render_for_path(build(..))`.
pub fn render_report_file(
    path: &str,
    run: &AuditRun,
    settings: &AuditSettings,
    previous: Option<&AuditRun>,
) -> Vec<u8> {
    let is_sarif = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("sarif"));
    if is_sarif {
        return super::sarif::to_sarif(run, settings).into_bytes();
    }
    render_for_path(path, &build(run, settings, previous))
}

pub fn render_for_path(path: &str, doc: &ReportDoc) -> Vec<u8> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => super::pdf::render(doc),
        "md" | "markdown" => to_markdown(doc).into_bytes(),
        "json" => to_json(doc).into_bytes(),
        _ => to_html(doc).into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::{
        AiNote, AiVerdict, Category, Finding, FindingSource, Scope, Severity, fingerprint,
    };

    fn finding(check: &str, scope: Scope, sev: Severity, target: &str) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fingerprint(check, target),
            scope,
            category: Category::Access,
            severity: sev,
            title: format!("{check} title"),
            target: target.into(),
            evidence: "evidence".into(),
            advice: "advice".into(),
            reference: "OWASP".into(),
            source: FindingSource::Rule,
            ai: None,
        }
    }

    fn base_run() -> AuditRun {
        AuditRun {
            run_id: "20261210T090000-0001".into(),
            project_id: "p1".into(),
            project_name: "Shop".into(),
            environment: Some("Staging".into()),
            started_at: "2026-12-10T09:00:00Z".into(),
            finished_at: "2026-12-10T09:01:00Z".into(),
            operator: "tester".into(),
            ..Default::default()
        }
    }

    fn mixed() -> (AuditRun, AuditSettings, AuditRun) {
        let mut run = base_run();
        run.scopes = vec![Scope::Database, Scope::Api, Scope::Code];
        run.targets = vec![
            "db: main".into(),
            "api: https://api.test".into(),
            "code: shop @ abc123def456".into(),
        ];
        run.findings = vec![
            finding(
                "API-HDR-001",
                Scope::Api,
                Severity::Medium,
                "https://api.test",
            ),
            finding(
                "DB-ACC-004",
                Scope::Database,
                Severity::Critical,
                "main / old@localhost",
            ),
            finding(
                "CODE-INJ-001",
                Scope::Code,
                Severity::High,
                "shop / src/a.py:3",
            ),
            Finding {
                source: FindingSource::Ai,
                check: "AI".into(),
                ..finding("AI", Scope::Database, Severity::High, "main")
            },
            finding("DB-CFG-001", Scope::Database, Severity::Low, "main"),
        ];
        let mut settings = AuditSettings::default();
        settings
            .accept(
                &run.findings[4].fingerprint,
                "accepted for the demo box",
                "2026-12-09",
            )
            .unwrap();
        let mut previous = base_run();
        previous.findings = vec![
            finding(
                "DB-ACC-004",
                Scope::Database,
                Severity::Critical,
                "main / old@localhost",
            ),
            finding(
                "API-HDR-001",
                Scope::Api,
                Severity::Medium,
                "https://api.test",
            ),
            finding(
                "DB-ACC-001",
                Scope::Database,
                Severity::High,
                "main / root@%",
            ),
        ];
        (run, settings, previous)
    }

    #[test]
    fn doc_numbers_and_orders_findings() {
        let (run, settings, previous) = mixed();
        let doc = build(&run, &settings, Some(&previous));
        let ids: Vec<&str> = doc.findings.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["F-001", "F-002", "F-003"]);
        let sev: Vec<Severity> = doc.findings.iter().map(|f| f.severity).collect();
        assert_eq!(sev, [Severity::Critical, Severity::High, Severity::Medium]);
        assert_eq!(doc.findings[1].status, "New");
        assert_eq!(doc.findings[0].status, "Open");
        assert_eq!(doc.suggestions[0].id, "S-001");
        assert_eq!(doc.accepted.len(), 1);
        assert_eq!(doc.accepted[0].1, "accepted for the demo box");
        assert_eq!(doc.counts, [1, 1, 1, 0, 0]);
        assert_eq!(doc.verdict, "At risk");
        assert!(
            doc.top_risks[0].starts_with("F-001 Critical:"),
            "{:?}",
            doc.top_risks
        );
        assert_eq!(doc.fixed, ["DB-ACC-001 main / root@%"]);
        assert!(doc.has_previous);
        assert_eq!((doc.new_count, doc.fixed_count), (1, 1));
        assert_eq!(doc.date, "10 December 2026");
        assert_eq!(
            doc.scope_items[2],
            (
                "Source code".to_string(),
                vec!["shop @ abc123def456".to_string()]
            )
        );
    }

    #[test]
    fn summary_sentences() {
        let mut run = base_run();
        run.scopes = vec![Scope::Database, Scope::Api];
        run.counts.connections = 2;
        run.counts.requests = 14;
        let doc = build(&run, &AuditSettings::default(), None);
        assert_eq!(
            doc.summary[0],
            "This audit of Shop (Staging) on 10 December 2026 covered 2 database connection(s) and 14 API request(s)."
        );
        assert_eq!(
            doc.summary[1],
            "It found 0 open finding(s): 0 critical, 0 high, 0 medium, 0 low and 0 informational."
        );
        assert_eq!(doc.summary[2], "No open finding remains.");
        run.environment = None;
        let doc = build(&run, &AuditSettings::default(), None);
        assert_eq!(doc.environment, "All environments");
    }

    #[test]
    fn method_lists_only_what_ran() {
        let mut run = base_run();
        run.scopes = vec![Scope::Code];
        let doc = build(&run, &AuditSettings::default(), None);
        assert_eq!(
            doc.method,
            [
                "Source code checks read the files of the repository on this computer with fixed patterns."
            ]
        );
        run.ai_code = AiStatus::Used {
            backend: "Claude Code".into(),
        };
        let doc = build(&run, &AuditSettings::default(), None);
        assert_eq!(doc.method.len(), 2);
        assert!(
            doc.catalogue
                .iter()
                .all(|(id, _, _)| id.starts_with("CODE-"))
        );
        assert!(!doc.catalogue.is_empty());
    }

    #[test]
    fn first_audit_has_no_diff_line() {
        let (run, settings, _) = mixed();
        let doc = build(&run, &settings, None);
        assert!(!doc.has_previous);
        assert!(doc.findings.iter().all(|f| f.status == "Open"));
        let md = to_markdown(&doc);
        assert!(md.contains("First audit of this project"));
        assert!(!md.contains("fixed since the previous audit\n"));
        assert!(!md.contains(" new and "));
    }

    const HEADINGS: [&str; 11] = [
        "Security Audit Report",
        "1. Executive summary",
        "2. Scope and method",
        "3. Findings overview",
        "4. Detailed findings",
        "5. AI suggestions (verify before acting)",
        "6. Accepted risks",
        "7. Fixed since the previous audit",
        "8. Not checked",
        "Appendix A. Checks performed",
        "Appendix B. Severity scale",
    ];

    fn assert_in_order(text: &str, items: &[&str]) {
        let mut at = 0;
        for h in items {
            let pos = text[at..]
                .find(h)
                .unwrap_or_else(|| panic!("missing or out of order: {h}"));
            at += pos + h.len();
        }
    }

    #[test]
    fn every_format_has_every_section_and_finding() {
        let (mut run, settings, previous) = mixed();
        run.findings.retain(|f| f.source == FindingSource::Rule);
        let doc = build(&run, &settings, Some(&previous));
        for text in [to_markdown(&doc), to_html(&doc)] {
            assert_in_order(&text, &HEADINGS);
            for f in &doc.findings {
                assert!(text.contains(&f.id) && text.contains(&f.check), "{}", f.id);
                assert!(text.contains(&escape_html(&f.target)) || text.contains(&f.target));
            }
            let ai = text.find("5. AI suggestions").unwrap();
            let next = text.find("6. Accepted risks").unwrap();
            assert!(text[ai..next].contains("None."));
        }
        let json: serde_json::Value = serde_json::from_str(&to_json(&doc)).unwrap();
        assert_eq!(
            json["findings"].as_array().unwrap().len(),
            doc.findings.len()
        );
    }

    #[test]
    fn html_is_escaped_and_self_contained() {
        let mut run = base_run();
        run.scopes = vec![Scope::Api];
        let mut f = finding("API-EXP-001", Scope::Api, Severity::High, "GET /a?x=<b>");
        f.evidence = "<script>alert(1)</script>".into();
        f.ai = Some(AiNote {
            verdict: AiVerdict::Confirmed,
            note: "<img src=x onerror=1>".into(),
            fix: "fix".into(),
            severity: None,
        });
        run.findings = vec![f];
        let html = to_html(&build(&run, &AuditSettings::default(), None));
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("<img"));
        assert!(html.contains("GET /a?x=&lt;b&gt;"));
        for attr in ["src=\"http", "href=\"http", "src='http", "href='http"] {
            assert!(!html.contains(attr), "{attr}");
        }
        assert!(html.contains("@media print"));
        assert!(html.contains("page-break-inside: avoid"));
    }

    #[test]
    fn markdown_tables_survive_pipes_and_newlines() {
        let mut run = base_run();
        run.scopes = vec![Scope::Api];
        let mut f = finding("API-EXP-001", Scope::Api, Severity::High, "GET /x");
        f.title = "a | b".into();
        f.evidence = "line1\nline2".into();
        run.findings = vec![f];
        let md = to_markdown(&build(&run, &AuditSettings::default(), None));
        let row = md
            .lines()
            .find(|l| l.starts_with("| F-001"))
            .expect("overview row");
        let unescaped = row
            .char_indices()
            .filter(|(i, c)| *c == '|' && (*i == 0 || row.as_bytes()[i - 1] != b'\\'))
            .count();
        assert_eq!(unescaped, 7, "{row}");
        assert!(md.contains("line1 line2"));
    }

    #[test]
    fn report_holds_no_secrets() {
        use crate::http_collection::SavedRequest;
        use crate::models::structs::{HttpAuthType, HttpClientResponse, HttpMethod};
        use crate::security_audit::code::{CodeFacts, RepoTarget, scan_text};
        use crate::security_audit::run::{AuditDeps, AuditRequest, run_audit};
        use std::sync::atomic::AtomicBool;

        let req = AuditRequest {
            project: crate::project::Project {
                id: "p1".into(),
                name: "Shop".into(),
                ..Default::default()
            },
            scopes: vec![Scope::Api, Scope::Code],
            repos: vec![RepoTarget {
                label: "shop".into(),
                root: "/nonexistent".into(),
            }],
            ..Default::default()
        };
        let requests = |_: &crate::project::Project| {
            vec![SavedRequest {
                id: "r1".into(),
                name: "orders".into(),
                method: HttpMethod::GET,
                url: "https://api.test/orders".into(),
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "tok-9f8e7d".into(),
                ..Default::default()
            }]
        };
        let send = |_| HttpClientResponse {
            status: 200,
            status_text: String::new(),
            body: r#"{"password":"hunter2"}"#.into(),
            headers: vec![
                ("content-type".into(), "application/json".into()),
                ("set-cookie".into(), "sid=abc123; Path=/".into()),
            ],
            time_ms: 1,
            size_bytes: 0,
            error: None,
            ..Default::default()
        };
        let code = |t: &RepoTarget, _: &AtomicBool| {
            (
                CodeFacts {
                    repo: t.label.clone(),
                    tracked: Some(vec![]),
                    files: vec![("config.py".into(), 1)],
                    ..Default::default()
                },
                scan_text("config.py", "DB_PASSWORD = \"s3cret-Pa55w0rd\""),
            )
        };
        let deps = AuditDeps {
            db_facts: &|_, _| Ok(vec![]),
            requests: &requests,
            send: &send,
            code: &code,
            ai: None,
            ai_code: None,
            changed_since: &|_, _, _| None,
            osv: None,
            history: None,
            tls: None,
            active: None,
        };
        let run = run_audit(&req, &deps, &mut |_| {}, &AtomicBool::new(false));
        assert!(run.findings.iter().any(|f| f.check.starts_with("CODE-SEC")));
        let doc = build(&run, &AuditSettings::default(), None);
        for text in [to_markdown(&doc), to_html(&doc), to_json(&doc)] {
            for secret in ["tok-9f8e7d", "abc123", "hunter2", "s3cret-Pa55w0rd"] {
                assert!(!text.contains(secret), "{secret}");
            }
        }
    }

    #[test]
    fn incomplete_run_says_so() {
        let mut run = base_run();
        run.scopes = vec![Scope::Database];
        run.skipped = vec![crate::security_audit::model::Skipped {
            check: "facts:connect".into(),
            target: "main".into(),
            reason: "connection refused".into(),
        }];
        let doc = build(&run, &AuditSettings::default(), None);
        assert_eq!(doc.verdict, "Incomplete");
        assert_eq!(
            doc.summary[2],
            "Some areas could not be checked (see Not checked); this result does not show that they are safe."
        );
    }
}
