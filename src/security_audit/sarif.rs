//! Laporan SARIF 2.1.0 untuk code scanning (GitHub, GitLab, Azure DevOps).
//! Hanya temuan aturan; saran AI tidak ikut. Temuan yang diterima diberi
//! `suppressions`. Bukti yang dipakai adalah bukti tersimpan yang sudah
//! diredaksi, jadi tidak ada rahasia yang masuk ke file ini.

use serde_json::{Value, json};

use super::api::API_CHECKS;
use super::code::{CODE_CHECKS, finding_file};
use super::db_checks::{CheckInfo, DB_CHECKS};
use super::model::{AuditRun, AuditSettings, Finding, FindingSource, Scope, Severity};

const SCHEMA: &str = "https://json.schemastore.org/sarif-2.1.0.json";
const INFO_URI: &str = "https://github.com/tabular-id/tabular/blob/main/docs/SECURITY_AUDIT.md";

fn level(s: Severity) -> &'static str {
    match s {
        Severity::Critical | Severity::High => "error",
        Severity::Medium => "warning",
        Severity::Low | Severity::Info => "note",
    }
}

fn registry(scope: Scope) -> &'static [CheckInfo] {
    match scope {
        Scope::Database => DB_CHECKS,
        Scope::Api => API_CHECKS,
        Scope::Code => CODE_CHECKS,
        Scope::ActiveApi => super::active::ACTIVE_CHECKS,
    }
}

fn rule(info: &CheckInfo, scope: Scope) -> Value {
    json!({
        "id": info.id,
        "name": info.title,
        "shortDescription": {"text": info.title},
        "help": {"text": format!("{} Reference: {}", info.advice, info.reference)},
        "properties": {"tags": [info.category.label(), scope.label()]},
    })
}

/// Nomor baris dari target kode `repo / file:12`.
fn start_line(target: &str) -> Option<u64> {
    let rest = target.split_once(" / ")?.1;
    let rest = rest.split(" # ").next().unwrap_or(rest);
    let (_, n) = rest.rsplit_once(':')?;
    n.parse().ok().filter(|n| *n > 0)
}

fn location(f: &Finding) -> Value {
    if f.scope == Scope::Code
        && let Some(file) = finding_file(&f.target)
    {
        let mut phys = json!({
            "artifactLocation": {"uri": file.replace('\\', "/")},
        });
        if let Some(line) = start_line(&f.target) {
            phys["region"] = json!({"startLine": line});
        }
        return json!({"physicalLocation": phys});
    }
    json!({"logicalLocations": [{"name": f.target}]})
}

/// SARIF 2.1.0: hanya temuan aturan; temuan yang diterima diberi `suppressions`.
pub fn to_sarif(run: &AuditRun, settings: &AuditSettings) -> String {
    let mut rules = Vec::new();
    let mut ids: Vec<&str> = Vec::new();
    for scope in &run.scopes {
        for info in registry(*scope) {
            if !ids.contains(&info.id) {
                ids.push(info.id);
                rules.push(rule(info, *scope));
            }
        }
    }
    let results: Vec<Value> = run
        .findings
        .iter()
        .filter(|f| f.source == FindingSource::Rule && ids.contains(&f.check.as_str()))
        .map(|f| {
            let mut r = json!({
                "ruleId": f.check,
                "level": level(f.severity),
                "message": {"text": format!("{}: {}", f.title, f.evidence)},
                "locations": [location(f)],
                "partialFingerprints": {"tabularFingerprint/v1": f.fingerprint},
                "properties": {"severity": f.severity.label()},
            });
            if let Some(a) = settings.accepted_entry(&f.fingerprint) {
                r["suppressions"] = json!([{"kind": "external", "justification": a.reason}]);
            }
            r
        })
        .collect();
    let doc = json!({
        "$schema": SCHEMA,
        "version": "2.1.0",
        "runs": [{
            "tool": {"driver": {
                "name": "Tabular Security Audit",
                "version": env!("CARGO_PKG_VERSION"),
                "informationUri": INFO_URI,
                "rules": rules,
            }},
            "results": results,
            "automationDetails": {"id": format!("tabular-audit/{}/{}", run.project_id, run.run_id)},
        }],
    });
    serde_json::to_string_pretty(&doc).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security_audit::model::Category;

    fn finding(check: &str, scope: Scope, target: &str, evidence: &str, fp: &str) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fp.into(),
            scope,
            category: Category::Secrets,
            severity: Severity::High,
            title: "Secret written in the source code".into(),
            target: target.into(),
            evidence: evidence.into(),
            advice: String::new(),
            reference: String::new(),
            source: FindingSource::Rule,
            ai: None,
        }
    }

    #[test]
    fn sarif_is_valid_shape_and_suppresses_accepted() {
        let evidence = "literal secret in `password`: password = \"«redacted»\"";
        let mut ai = finding("AI", Scope::Code, "shop", "an AI idea", "fp-ai");
        ai.source = FindingSource::Ai;
        let run = AuditRun {
            run_id: "r1".into(),
            project_id: "p1".into(),
            scopes: vec![Scope::Code, Scope::Database],
            findings: vec![
                finding(
                    "CODE-SEC-001",
                    Scope::Code,
                    "shop / src/db.js:12",
                    evidence,
                    "fp-1",
                ),
                finding(
                    "DB-ACC-004",
                    Scope::Database,
                    "main / old@localhost",
                    "empty password",
                    "fp-2",
                ),
                ai,
            ],
            ..Default::default()
        };
        let mut settings = AuditSettings::default();
        settings
            .accept("fp-2", "legacy box, isolated", "t")
            .unwrap();
        let v: Value = serde_json::from_str(&to_sarif(&run, &settings)).unwrap();
        assert_eq!(v["version"], "2.1.0");
        let r = &v["runs"][0];
        let rule_ids: Vec<&str> = r["tool"]["driver"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["id"].as_str().unwrap())
            .collect();
        let results = r["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        for res in results {
            assert!(rule_ids.contains(&res["ruleId"].as_str().unwrap()));
        }
        let code = &results[0];
        let phys = &code["locations"][0]["physicalLocation"];
        assert_eq!(phys["artifactLocation"]["uri"], "src/db.js");
        assert_eq!(phys["region"]["startLine"], 12);
        assert_eq!(code["level"], "error");
        let text = code["message"]["text"].as_str().unwrap();
        assert_eq!(
            text,
            format!("Secret written in the source code: {evidence}")
        );
        assert!(code.get("suppressions").is_none());
        let db = &results[1];
        assert_eq!(
            db["locations"][0]["logicalLocations"][0]["name"],
            "main / old@localhost"
        );
        assert_eq!(db["suppressions"][0]["kind"], "external");
        assert_eq!(
            db["suppressions"][0]["justification"],
            "legacy box, isolated"
        );
        assert!(!serde_json::to_string(&v).unwrap().contains("an AI idea"));
        assert_eq!(r["automationDetails"]["id"], "tabular-audit/p1/r1");
    }
}
