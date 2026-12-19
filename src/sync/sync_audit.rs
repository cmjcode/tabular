//! Berbagi hasil Security Audit project dengan tim lewat sync project:
//! penerimaan risiko (dengan alasan), jejak Reopen, dan run terbaru.
//!
//! Yang tidak pernah ikut: `use_ai`, setup terakhir, jadwal, dan persetujuan
//! uji aktif. Run tersimpan tidak memuat rahasia, nilai baris, atau body
//! respons (ADR 0015); `operator` memang ikut supaya tim tahu siapa yang
//! menjalankannya.

use std::cmp::Ordering;
use std::path::Path;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

use crate::security_audit::model::{Accepted, AuditRun, AuditSettings, Tombstone};
use crate::security_audit::store;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SharedAudit {
    #[serde(default)]
    pub accepted: Vec<Accepted>,
    #[serde(default)]
    pub unaccepted: Vec<Tombstone>,
    #[serde(default)]
    pub latest_run: Option<AuditRun>,
}

/// Payload audit project; None bila belum ada yang bisa dibagikan.
pub fn shareable_audit(settings: &AuditSettings, latest: Option<AuditRun>) -> Option<SharedAudit> {
    if settings.accepted.is_empty() && settings.unaccepted.is_empty() && latest.is_none() {
        return None;
    }
    Some(SharedAudit {
        accepted: settings.accepted.clone(),
        unaccepted: settings.unaccepted.clone(),
        latest_run: latest,
    })
}

/// Waktu kejadian: RFC 3339, atau tanggal saja (data lama) pada 00:00 UTC.
fn event_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s.trim())
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d")
                .ok()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .map(|d| d.and_utc())
        })
}

/// Urutan waktu dua kejadian; yang tidak terbaca dianggap paling lama.
fn cmp_time(a: &str, b: &str) -> Ordering {
    match (event_time(a), event_time(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => a.cmp(b),
    }
}

/// Gabungkan penerimaan lokal dan remote. Per fingerprint kejadian terbaru
/// menang (terima vs Reopen); waktu sama -> terima menang. Dua penerimaan
/// dengan waktu sama dipilih menurut alasan, agar semua mesin sepakat.
pub fn merge_accepted(local: &AuditSettings, remote: &SharedAudit) -> AuditSettings {
    let accepts = || local.accepted.iter().chain(&remote.accepted);
    let tombs = || local.unaccepted.iter().chain(&remote.unaccepted);
    // Urutan kemunculan (lokal sebelum remote), tanpa duplikat.
    let mut order: Vec<&str> = Vec::new();
    for fp in accepts()
        .map(|a| a.fingerprint.as_str())
        .chain(tombs().map(|t| t.fingerprint.as_str()))
    {
        if !order.contains(&fp) {
            order.push(fp);
        }
    }
    let mut out = local.clone();
    out.accepted.clear();
    out.unaccepted.clear();
    for fp in order {
        let accept = accepts()
            .filter(|a| a.fingerprint == fp)
            .max_by(|a, b| cmp_time(&a.at, &b.at).then_with(|| a.reason.cmp(&b.reason)));
        let tomb = tombs()
            .filter(|t| t.fingerprint == fp)
            .max_by(|a, b| cmp_time(&a.at, &b.at));
        match (accept, tomb) {
            (Some(a), Some(t)) if cmp_time(&t.at, &a.at) == Ordering::Greater => {
                out.unaccepted.push(t.clone())
            }
            (Some(a), _) => out.accepted.push(a.clone()),
            (None, Some(t)) => out.unaccepted.push(t.clone()),
            (None, None) => {}
        }
    }
    out
}

/// Terapkan audit hasil pull. `true` bila ada yang ditulis.
pub fn apply_pulled_audit(
    dir: &Path,
    project_id: &str,
    remote: &SharedAudit,
) -> Result<bool, String> {
    let local = store::load_settings_in(dir, project_id);
    let mut merged = merge_accepted(&local, remote);
    merged.project_id = project_id.to_string();
    let mut wrote = false;
    if merged != local {
        store::save_settings_in(dir, &merged)?;
        wrote = true;
    }
    if let Some(run) = &remote.latest_run {
        let known = store::load_runs_in(dir, project_id, store::MAX_RUNS_PER_PROJECT)
            .iter()
            .any(|r| r.run_id == run.run_id);
        if !known && !run.run_id.trim().is_empty() {
            let mut copy = run.clone();
            copy.project_id = project_id.to_string();
            store::save_run_in(dir, &copy)?;
            wrote = true;
        }
    }
    Ok(wrote)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "tabular_sync_audit_{tag}_{}_{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    const T1: &str = "2026-12-17T10:00:00.000Z";
    const T2: &str = "2026-12-18T10:00:00.000Z";

    fn settings() -> AuditSettings {
        AuditSettings {
            project_id: "p".into(),
            ..Default::default()
        }
    }

    fn accepted(reason: &str, at: &str) -> Accepted {
        Accepted {
            fingerprint: "fp1".into(),
            reason: reason.into(),
            at: at.into(),
        }
    }

    fn shared(accepted: Vec<Accepted>, unaccepted: Vec<Tombstone>) -> SharedAudit {
        SharedAudit {
            accepted,
            unaccepted,
            latest_run: None,
        }
    }

    #[test]
    fn payload_never_holds_personal_settings() {
        let mut s = settings();
        s.use_ai = false;
        s.setup = Some(Default::default());
        s.schedule = Some(crate::data_checks::CheckSchedule {
            enabled: true,
            daily_at: "06:00".into(),
            environment: Some("QA".into()),
        });
        s.accept("fp1", "accepted on purpose", T1).unwrap();
        let json = serde_json::to_string(&shareable_audit(&s, None)).unwrap();
        for word in ["use_ai", "setup", "schedule", "daily_at", "consent", "QA"] {
            assert!(!json.contains(word), "{word} leaked: {json}");
        }
        assert!(json.contains("accepted on purpose"));
        assert!(shareable_audit(&settings(), None).is_none());
    }

    #[test]
    fn newest_accept_reason_wins() {
        let mut local = settings();
        local.accepted.push(accepted("reason a, older", T1));
        let remote = shared(vec![accepted("reason b, newer", T2)], vec![]);
        let merged = merge_accepted(&local, &remote);
        assert_eq!(merged.accepted.len(), 1);
        assert_eq!(merged.accepted[0].reason, "reason b, newer");
        // Arah sebaliknya memberi hasil yang sama.
        let mut other = settings();
        other.accepted.push(accepted("reason b, newer", T2));
        let back = merge_accepted(
            &other,
            &shared(vec![accepted("reason a, older", T1)], vec![]),
        );
        assert_eq!(back.accepted, merged.accepted);
    }

    #[test]
    fn older_accept_does_not_undo_newer_unaccept() {
        let mut local = settings();
        local.accepted.push(accepted("accepted on purpose", T1));
        local.unaccept_at("fp1", T2);
        assert!(!local.is_accepted("fp1"));
        let remote = shared(vec![accepted("accepted on purpose", T1)], vec![]);
        let merged = merge_accepted(&local, &remote);
        assert!(!merged.is_accepted("fp1"));
        assert_eq!(merged.unaccepted.len(), 1);
        // Penerimaan yang lebih baru dari Reopen menang; waktu sama -> terima.
        let later = shared(vec![accepted("accepted again", T2)], vec![]);
        assert!(merge_accepted(&local, &later).is_accepted("fp1"));
    }

    #[test]
    fn old_date_only_accepts_still_compare() {
        let mut local = settings();
        local
            .accepted
            .push(accepted("accepted long ago", "2026-12-10"));
        let remote = shared(
            vec![],
            vec![Tombstone {
                fingerprint: "fp1".into(),
                at: T1.into(),
            }],
        );
        assert!(!merge_accepted(&local, &remote).is_accepted("fp1"));
    }

    #[test]
    fn remote_run_saved_once() {
        let dir = Tmp::new("run");
        let run = AuditRun {
            run_id: "20261218T060000-0001".into(),
            project_id: "remote-p".into(),
            started_at: T2.into(),
            operator: "teammate".into(),
            ..Default::default()
        };
        let remote = SharedAudit {
            accepted: vec![accepted("accepted on purpose", T1)],
            unaccepted: vec![],
            latest_run: Some(run),
        };
        assert!(apply_pulled_audit(&dir.0, "local-p", &remote).unwrap());
        assert!(!apply_pulled_audit(&dir.0, "local-p", &remote).unwrap());
        let runs = store::load_runs_in(&dir.0, "local-p", 10);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].project_id, "local-p");
        assert!(store::load_settings_in(&dir.0, "local-p").is_accepted("fp1"));
    }
}
