//! Berbagi suite integration test dan Data Health checks project lewat sync
//! project (payload terenkripsi, lihat `sync_projects`).
//!
//! Keluar: nilai variabel rahasia dikosongkan, suite dengan rahasia literal
//! di sebuah langkah ditolak (tidak dibagikan sama sekali). Masuk: per id,
//! yang `updated_at`-nya lebih baru menang, tidak pernah menghapus item
//! lokal, dan nilai rahasia lokal dipertahankan.

use std::path::Path;

use chrono::{DateTime, Utc};

use crate::http_tests::{self, HttpTestSuite};

/// Suite yang tidak dibagikan, beserta alasannya (untuk peringatan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub suite: String,
    pub reason: &'static str,
}

/// Nama variabel yang nilainya tidak pernah dibagikan.
fn secret_name(name: &str) -> bool {
    http_tests::is_sensitive_var(name)
        || name.eq_ignore_ascii_case(crate::http_test_quick::LOGIN_PASSWORD_VAR)
}

/// Request menyimpan rahasia literal (bukan `{{var}}`): auth (termasuk
/// OAuth, AWS, NTLM), header kredensial, param/form bernama rahasia,
/// `user:pass@` di URL, atau field rahasia di body JSON. Memakai aturan
/// yang sama dengan import (`http_import::strip_request_secrets`) pada
/// salinan, supaya tidak ada daftar field kedua.
fn request_has_literal_secret(req: &crate::http_collection::SavedRequest) -> bool {
    crate::security_audit::api::has_literal_secret(req)
        || crate::http_import::strip_request_secrets(&mut req.clone()) > 0
        || json_body_has_literal_secret(&req.body_text)
}

/// Body JSON dengan nilai literal di kunci rahasia (`"password": "abc"`).
/// Rujukan `{{var}}`, string kosong dan `null` bukan rahasia.
fn json_body_has_literal_secret(body: &str) -> bool {
    fn walk(v: &serde_json::Value, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match v {
            serde_json::Value::Object(map) => map.iter().any(|(k, val)| {
                if http_tests::is_sensitive_var(k) {
                    match val {
                        serde_json::Value::String(s) => !s.trim().is_empty() && !s.contains("{{"),
                        serde_json::Value::Number(_) => true,
                        other => walk(other, depth + 1),
                    }
                } else {
                    walk(val, depth + 1)
                }
            }),
            serde_json::Value::Array(items) => items.iter().any(|i| walk(i, depth + 1)),
            _ => false,
        }
    }
    let body = body.trim();
    if body.is_empty() {
        return false;
    }
    serde_json::from_str::<serde_json::Value>(body).is_ok_and(|v| walk(&v, 0))
}

/// Salinan suite project ini yang aman dikirim ke tim.
pub fn shareable_suites(
    suites: &[HttpTestSuite],
    project_id: &str,
) -> (Vec<HttpTestSuite>, Vec<Refused>) {
    let mut shared = Vec::new();
    let mut refused = Vec::new();
    for suite in suites
        .iter()
        .filter(|s| s.project_id.as_deref() == Some(project_id))
    {
        if suite
            .steps
            .iter()
            .any(|step| request_has_literal_secret(&step.request))
        {
            refused.push(Refused {
                suite: suite.name.clone(),
                reason: "a step holds a literal secret",
            });
            continue;
        }
        if suite
            .data
            .as_ref()
            .is_some_and(|d| d.rows.iter().any(|row| row.keys().any(|k| secret_name(k))))
        {
            refused.push(Refused {
                suite: suite.name.clone(),
                reason: "the data set has a secret column",
            });
            continue;
        }
        let mut copy = suite.clone();
        for (name, value) in &mut copy.variables {
            if secret_name(name) {
                value.clear();
            }
        }
        // Path file data set hanya berlaku di mesin ini.
        if copy
            .data
            .as_ref()
            .is_some_and(|d| !d.file.trim().is_empty())
        {
            copy.data = None;
        }
        shared.push(copy);
    }
    (shared, refused)
}

/// Remote lebih baru dari lokal. Remote yang lebih dari sehari di depan
/// `now` (jam teman setim salah) dipotong ke `now`, supaya tidak mengunci
/// edit lokal selamanya. Remote yang tidak terbaca tidak pernah menang;
/// lokal yang tidak terbaca (file lama tanpa waktu) selalu kalah.
pub fn newer(remote: &str, local: &str, now: DateTime<Utc>) -> bool {
    let Ok(remote) = DateTime::parse_from_rfc3339(remote).map(|d| d.with_timezone(&Utc)) else {
        return false;
    };
    let remote = if remote > now + chrono::Duration::days(1) {
        now
    } else {
        remote
    };
    match DateTime::parse_from_rfc3339(local) {
        Ok(local) => remote > local.with_timezone(&Utc),
        Err(_) => true,
    }
}

/// Waktu yang disimpan untuk item hasil pull: `min(remote, now)`. Waktu
/// remote di masa depan (jam teman setim salah) tidak boleh tersimpan apa
/// adanya, karena edit lokal berikutnya (`touch()` = sekarang) akan terus
/// kalah darinya.
fn stored_updated_at(remote: &str, now: DateTime<Utc>) -> String {
    match DateTime::parse_from_rfc3339(remote) {
        Ok(t) if t.with_timezone(&Utc) > now => {
            now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        }
        _ => remote.to_string(),
    }
}

/// Terapkan suite hasil pull ke `dir`. Jumlah suite yang ditulis.
pub fn apply_pulled_suites(
    dir: &Path,
    project_id: &str,
    remote: &[HttpTestSuite],
    now: DateTime<Utc>,
) -> Result<usize, String> {
    if remote.is_empty() {
        return Ok(0);
    }
    let local = http_tests::load_suites_in(dir);
    let mut written = 0;
    for r in remote {
        let existing = local.iter().find(|l| l.id == r.id);
        let mut copy = r.clone();
        copy.project_id = Some(project_id.to_string());
        copy.updated_at = stored_updated_at(&r.updated_at, now);
        if let Some(l) = existing {
            // Id sama milik project lain: jangan disentuh.
            if l.project_id.as_deref().is_some_and(|p| p != project_id) {
                continue;
            }
            if !newer(&r.updated_at, &l.updated_at, now) {
                continue;
            }
            for (name, value) in &mut copy.variables {
                if secret_name(name)
                    && value.is_empty()
                    && let Some((_, mine)) = l.variables.iter().find(|(n, _)| n == name)
                {
                    value.clone_from(mine);
                }
            }
            if copy.data.is_none() {
                copy.data.clone_from(&l.data);
            }
        }
        http_tests::save_suite_in(dir, &copy)?;
        written += 1;
    }
    Ok(written)
}

// ─── Data Health checks ─────────────────────────────────────────────────────

/// Set check yang dibagikan: tanpa jadwal (pribadi). None bila kosong.
pub fn shareable_checks(
    mut set: crate::data_checks::DataCheckSet,
) -> Option<crate::data_checks::DataCheckSet> {
    if set.checks.is_empty() {
        return None;
    }
    set.schedule = None;
    Some(set)
}

/// Ganti set check lokal dengan set remote bila lebih baru; jadwal lokal
/// dipertahankan. `true` bila menulis.
pub fn apply_pulled_checks(
    dir: &Path,
    project_id: &str,
    remote: &crate::data_checks::DataCheckSet,
    now: DateTime<Utc>,
) -> Result<bool, String> {
    if remote.checks.is_empty() {
        return Ok(false);
    }
    let local = crate::data_checks::load_set_in(dir, project_id);
    if !newer(&remote.updated_at, &local.updated_at, now) {
        return Ok(false);
    }
    let mut copy = remote.clone();
    copy.project_id = project_id.to_string();
    copy.schedule = local.schedule;
    copy.updated_at = stored_updated_at(&remote.updated_at, now);
    crate::data_checks::save_set_in(dir, &copy)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::http_tests::HttpTestStep;
    use crate::models::structs::HttpAuthType;

    pub(crate) struct Tmp(std::path::PathBuf);
    impl Tmp {
        pub(crate) fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "tabular_sync_suites_{tag}_{}_{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    pub(crate) fn suite(id: &str, project: &str, updated_at: &str) -> HttpTestSuite {
        HttpTestSuite {
            id: id.into(),
            name: format!("Suite {id}"),
            project_id: Some(project.into()),
            updated_at: updated_at.into(),
            variables: vec![
                ("base_url".into(), "https://api.example.test".into()),
                ("api_token".into(), "abc".into()),
            ],
            steps: vec![HttpTestStep {
                id: "s1".into(),
                name: "List".into(),
                request: SavedRequest {
                    url: "{{base_url}}/items".into(),
                    ..Default::default()
                },
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    pub(crate) fn check_set(project: &str, updated_at: &str) -> crate::data_checks::DataCheckSet {
        let mut c = crate::data_checks::DataCheck::new("No orphan orders");
        c.id = "c1".into();
        c.sql = "SELECT id FROM orders WHERE customer_id IS NULL".into();
        crate::data_checks::DataCheckSet {
            project_id: project.into(),
            checks: vec![c],
            schedule: Some(crate::data_checks::CheckSchedule {
                enabled: true,
                daily_at: "07:00".into(),
                environment: Some("Staging".into()),
            }),
            updated_at: updated_at.into(),
        }
    }

    #[test]
    fn shared_checks_never_carry_schedule() {
        let shared = shareable_checks(check_set("p", "2026-12-18T00:00:00Z")).unwrap();
        assert!(shared.schedule.is_none());
        let json = serde_json::to_string(&shared).unwrap();
        assert!(!json.contains("daily_at") && !json.contains("schedule"));
        assert!(shareable_checks(crate::data_checks::DataCheckSet::default()).is_none());
    }

    #[test]
    fn pulled_checks_keep_local_schedule() {
        let dir = Tmp::new("checks");
        let mut local = check_set("local-p", "2026-12-17T00:00:00Z");
        local.schedule.as_mut().unwrap().daily_at = "05:30".into();
        crate::data_checks::save_set_in(dir.path(), &local).unwrap();
        let mut remote = shareable_checks(check_set("remote-p", "2026-12-18T00:00:00Z")).unwrap();
        remote.checks[0].name = "Renamed".into();
        let now = at("2026-12-18T01:00:00Z");
        assert!(apply_pulled_checks(dir.path(), "local-p", &remote, now).unwrap());
        let got = crate::data_checks::load_set_in(dir.path(), "local-p");
        assert_eq!(got.checks[0].name, "Renamed");
        assert_eq!(got.schedule.unwrap().daily_at, "05:30");
        assert_eq!(got.project_id, "local-p");
    }

    #[test]
    fn older_remote_checks_are_ignored() {
        let dir = Tmp::new("checks_old");
        let local = check_set("p", "2026-12-18T00:00:00Z");
        crate::data_checks::save_set_in(dir.path(), &local).unwrap();
        let mut remote = check_set("p", "2026-12-17T00:00:00Z");
        remote.checks[0].name = "Old".into();
        let now = at("2026-12-18T01:00:00Z");
        assert!(!apply_pulled_checks(dir.path(), "p", &remote, now).unwrap());
        assert_eq!(
            crate::data_checks::load_set_in(dir.path(), "p").checks[0].name,
            "No orphan orders"
        );
    }

    #[test]
    fn sensitive_values_are_emptied() {
        let mut s = suite("a", "p", "2026-12-18T00:00:00Z");
        s.variables
            .push(("login_password".into(), "hunter22".into()));
        let (shared, refused) = shareable_suites(&[s], "p");
        assert!(refused.is_empty());
        let vars = &shared[0].variables;
        assert!(vars.contains(&("base_url".into(), "https://api.example.test".into())));
        assert!(vars.contains(&("api_token".into(), String::new())));
        assert!(vars.contains(&("login_password".into(), String::new())));
        let json = serde_json::to_string(&shared).unwrap();
        assert!(!json.contains("hunter22") && !json.contains("\"abc\""));
    }

    #[test]
    fn literal_bearer_refuses_only_that_suite() {
        let ok = suite("a", "p", "2026-12-18T00:00:00Z");
        let mut bad = suite("b", "p", "2026-12-18T00:00:00Z");
        bad.steps[0].request.auth_type = HttpAuthType::BearerToken;
        bad.steps[0].request.bearer_token = "abc123".into();
        let (shared, refused) = shareable_suites(&[ok, bad], "p");
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].id, "a");
        assert_eq!(
            refused,
            [Refused {
                suite: "Suite b".into(),
                reason: "a step holds a literal secret",
            }]
        );
    }

    #[test]
    fn every_literal_secret_kind_refuses_the_suite() {
        type Edit = fn(&mut SavedRequest);
        let cases: [(&str, Edit); 9] = [
            ("oauth2 client secret", |r| {
                r.auth_type = HttpAuthType::OAuth2;
                r.auth.oauth2_client_secret = "cs-123".into();
            }),
            ("oauth2 access token", |r| {
                r.auth.oauth2_access_token = "at-123".into()
            }),
            ("aws secret", |r| r.auth.aws_secret_key = "aws-123".into()),
            ("ntlm password", |r| {
                r.auth_type = HttpAuthType::NtlmAuth;
                r.basic_pass = "pw-123".into();
            }),
            ("oauth1 token", |r| r.auth.oauth1_token = "o1-123".into()),
            ("form password", |r| {
                r.form_data.push(("password".into(), "pw-123".into(), true))
            }),
            ("query token", |r| {
                r.params.push(("token".into(), "tk-123".into(), true))
            }),
            ("user:pass in url", |r| {
                r.url = "https://me:pw-123@api.example.test/items".into()
            }),
            ("json body password", |r| {
                r.body_text = r#"{"user":"me","password":"pw-123"}"#.into()
            }),
        ];
        for (label, edit) in cases {
            let mut s = suite("a", "p", "2026-12-18T00:00:00Z");
            edit(&mut s.steps[0].request);
            let (shared, refused) = shareable_suites(&[s], "p");
            assert!(shared.is_empty(), "{label} was shared");
            assert_eq!(refused.len(), 1, "{label}");
        }
    }

    #[test]
    fn variable_references_are_not_literal_secrets() {
        let mut s = suite("a", "p", "2026-12-18T00:00:00Z");
        let r = &mut s.steps[0].request;
        r.auth.oauth2_client_secret = "{{client_secret}}".into();
        r.form_data
            .push(("password".into(), "{{login_password}}".into(), true));
        r.params.push(("token".into(), "{{token}}".into(), true));
        r.body_text = r#"{"password":"{{login_password}}","token":null,"name":"x"}"#.into();
        let (shared, refused) = shareable_suites(&[s], "p");
        assert!(refused.is_empty(), "{refused:?}");
        assert_eq!(shared.len(), 1);
    }

    #[test]
    fn future_remote_time_is_stored_as_now() {
        let now = at("2026-12-18T00:00:00Z");
        let dir = Tmp::new("future");
        let remote = suite("s1", "p", "2030-01-01T00:00:00Z");
        assert_eq!(
            apply_pulled_suites(dir.path(), "p", &[remote], now).unwrap(),
            1
        );
        let got = &http_tests::load_suites_in(dir.path())[0];
        assert_eq!(at(&got.updated_at), now);
        // Edit lokal sesudahnya menang lagi atas waktu remote yang sama.
        assert!(!newer("2026-12-18T00:00:00Z", "2026-12-18T00:00:01Z", now));

        let checks_dir = Tmp::new("future_checks");
        let remote = check_set("p", "2030-01-01T00:00:00Z");
        assert!(apply_pulled_checks(checks_dir.path(), "p", &remote, now).unwrap());
        let got = crate::data_checks::load_set_in(checks_dir.path(), "p");
        assert_eq!(at(&got.updated_at), now);
        // Waktu remote yang wajar tersimpan apa adanya.
        assert_eq!(
            stored_updated_at("2026-12-17T00:00:00Z", now),
            "2026-12-17T00:00:00Z"
        );
    }

    #[test]
    fn other_projects_are_not_shared() {
        let mine = suite("a", "p", "2026-12-18T00:00:00Z");
        let theirs = suite("b", "q", "2026-12-18T00:00:00Z");
        let mut loose = suite("c", "p", "2026-12-18T00:00:00Z");
        loose.project_id = None;
        let (shared, _) = shareable_suites(&[mine, theirs, loose], "p");
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].id, "a");
    }

    #[test]
    fn data_set_file_path_stays_local() {
        let mut s = suite("a", "p", "2026-12-18T00:00:00Z");
        s.data = Some(crate::http_test_data::DataSet {
            file: "/Users/me/rows.csv".into(),
            ..Default::default()
        });
        let (shared, _) = shareable_suites(&[s], "p");
        assert!(shared[0].data.is_none());
    }

    #[test]
    fn newer_clamps_future_remote() {
        let now = at("2026-12-18T00:00:00Z");
        assert!(!newer("2027-01-01T00:00:00Z", "2026-12-18T00:00:01Z", now));
        assert!(newer("2026-12-18T00:00:02Z", "2026-12-18T00:00:01Z", now));
        assert!(!newer("2026-12-18T00:00:01Z", "2026-12-18T00:00:01Z", now));
        assert!(!newer("garbage", "2026-12-18T00:00:01Z", now));
        assert!(newer("2026-12-17T00:00:00Z", "", now));
    }

    #[test]
    fn pull_keeps_local_secret_values_and_never_deletes() {
        let dir = Tmp::new("pull");
        let mut s1 = suite("s1", "local-p", "2026-12-17T00:00:00Z");
        s1.variables[1].1 = "mine".into();
        let s2 = suite("s2", "local-p", "2026-12-17T00:00:00Z");
        http_tests::save_suite_in(dir.path(), &s1).unwrap();
        http_tests::save_suite_in(dir.path(), &s2).unwrap();

        let mut remote = suite("s1", "remote-p", "2026-12-18T00:00:00Z");
        remote.variables[1].1.clear();
        remote.steps[0].name = "List changed".into();
        let now = at("2026-12-18T01:00:00Z");
        assert_eq!(
            apply_pulled_suites(dir.path(), "local-p", &[remote.clone()], now).unwrap(),
            1
        );

        let all = http_tests::load_suites_in(dir.path());
        assert_eq!(all.len(), 2);
        let got = all.iter().find(|s| s.id == "s1").unwrap();
        assert_eq!(got.steps[0].name, "List changed");
        assert_eq!(got.project_id.as_deref(), Some("local-p"));
        assert!(got.variables.contains(&("api_token".into(), "mine".into())));
        // Pull kedua dengan isi sama tidak menulis apa pun.
        assert_eq!(
            apply_pulled_suites(dir.path(), "local-p", &[remote], now).unwrap(),
            0
        );
    }
}
