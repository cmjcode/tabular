//! Sync Project — manifest project (environment tanpa nilai secret, peta
//! koneksi per environment, dan memory agent) ke server.
//!
//! Payload dienkripsi AES-256-GCM oleh `sync::vault_crypto` sebelum dikirim,
//! memakai AccountKey (project pribadi) atau Team key bila project dibagikan
//! (`resource_type = "project"`, `folder_path` = nama project). Server hanya
//! menyimpan ciphertext. Nilai variabel rahasia tidak pernah ikut: anggota
//! tim mengisinya sendiri di mesin masing-masing.
//!
//! Aturan merge sederhana: id sama → yang `updated_at`-nya lebih baru menang;
//! id baru → ditambahkan; nama bentrok dengan project lokal lain → dilewati.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc;

use log::{info, warn};
use serde::{Deserialize, Serialize};

use super::api_client::{ApiClient, RemoteSharedFolder, UpdateProjectReq, UpsertProjectReq};
use super::vault_crypto::{self, SymKey};
use super::vault_sync;
use crate::business_flows::{self, BusinessFlowSet};
use crate::project::{self, Project};
use crate::project_memory::{self, MemoryEntry};

/// Isi payload terenkripsi.
#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub struct SharedProject {
    pub project: Project,
    #[serde(default)]
    pub memory: Vec<MemoryEntry>,
    /// Business flows project (alur bisnis hasil usulan AI dari repository).
    /// Tidak ada bila project belum punya alur, jadi payload lama tak berubah.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_flows: Option<BusinessFlowSet>,
    /// Suite integration test project, tanpa nilai variabel rahasia
    /// (`sync_suites::shareable_suites`). Kosong = tidak ditulis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub test_suites: Vec<crate::http_tests::HttpTestSuite>,
    /// Data Health checks project, tanpa jadwal (jadwal tetap pribadi).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_checks: Option<crate::data_checks::DataCheckSet>,
    /// Penerimaan risiko Security Audit dan run terbaru; tanpa pengaturan
    /// pribadi (AI, setup, jadwal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit: Option<super::sync_audit::SharedAudit>,
}

/// Project hasil pull yang sudah didekripsi, siap di-merge di thread UI.
#[derive(Clone, Debug)]
pub struct PulledProject {
    pub shared: SharedProject,
    pub remote_id: String,
    pub owner_id: String,
    pub access: String,
}

/// Payload bersama untuk satu project lokal.
pub fn build_shared(app_dir: &std::path::Path, project: &Project) -> SharedProject {
    SharedProject {
        project: project.shared_copy(),
        memory: project_memory::list(app_dir, &project.id),
        business_flows: {
            let mut set = business_flows::load_set_in(&app_dir.join("business_flows"), &project.id);
            // Path lokal (`file:/...`) tidak dibagikan; hanya disimpan di mesin ini.
            if set
                .repo_key
                .as_deref()
                .is_some_and(|k| k.starts_with("file:"))
            {
                set.repo_key = None;
            }
            (!set.flows.is_empty()).then_some(set)
        },
        test_suites: shared_suites(app_dir, project),
        data_checks: super::sync_suites::shareable_checks(crate::data_checks::load_set_in(
            &app_dir.join(crate::data_checks::CHECKS_DIR_NAME),
            &project.id,
        )),
        audit: {
            let dir = app_dir.join(crate::security_audit::store::AUDIT_DIR_NAME);
            super::sync_audit::shareable_audit(
                &crate::security_audit::store::load_settings_in(&dir, &project.id),
                crate::security_audit::store::load_runs_in(&dir, &project.id, 1)
                    .into_iter()
                    .next(),
            )
        },
    }
}

/// Suite project yang aman dibagikan; suite yang ditolak dilaporkan ke user.
fn shared_suites(
    app_dir: &std::path::Path,
    project: &Project,
) -> Vec<crate::http_tests::HttpTestSuite> {
    let all = crate::http_tests::load_suites_in(&app_dir.join(crate::http_tests::SUITES_DIR_NAME));
    let (shared, refused) = super::sync_suites::shareable_suites(&all, &project.id);
    for r in refused {
        warn!("[SYNC] suite {:?} not shared: {}", r.suite, r.reason);
        crate::persist_notice::report(
            &format!("sync_suites:{}:{}", project.id, r.suite),
            crate::persist_notice::Level::Warning,
            format!(
                "Suite \"{}\" was not shared: {}. Move the secret into a variable.",
                r.suite, r.reason
            ),
        );
    }
    shared
}

/// K17: set remote menggantikan set lokal hanya bila lebih baru dan tidak kosong.
pub fn should_replace_flows(local: &BusinessFlowSet, remote: &BusinessFlowSet) -> bool {
    remote.updated_at > local.updated_at && !remote.flows.is_empty()
}

/// Terapkan business flows hasil pull ke store lokal (independen dari
/// `merge_action` project). Disimpan dengan `project_id` lokal. `true` bila menulis.
pub fn apply_pulled_flows(
    dir: &std::path::Path,
    project_id: &str,
    remote: Option<&BusinessFlowSet>,
) -> Result<bool, String> {
    let Some(remote) = remote else {
        return Ok(false);
    };
    let local = business_flows::load_set_in(dir, project_id);
    if !should_replace_flows(&local, remote) {
        return Ok(false);
    }
    let mut copy = remote.clone();
    copy.project_id = project_id.to_string();
    // Remote tanpa repo_key (path lokal tidak dibagikan): pertahankan milik lokal.
    if copy.repo_key.is_none() {
        copy.repo_key = local.repo_key.clone();
    }
    business_flows::save_set_in(dir, &copy)?;
    Ok(true)
}

/// Bagian payload tim selain project dan flows, untuk pesan ke user.
pub const EXTRA_SUITES: &str = "suites";
pub const EXTRA_CHECKS: &str = "data checks";
pub const EXTRA_AUDIT: &str = "audit";

/// Terapkan suite, data checks dan audit hasil pull ke store di bawah
/// `app_dir`. Per bagian: jumlah item yang ditulis, atau pesan gagal.
/// Tidak pernah menghapus item lokal.
pub fn apply_pulled_extras(
    app_dir: &std::path::Path,
    project_id: &str,
    shared: &SharedProject,
    now: chrono::DateTime<chrono::Utc>,
) -> Vec<(&'static str, Result<usize, String>)> {
    let mut out = Vec::new();
    if !shared.test_suites.is_empty() {
        out.push((
            EXTRA_SUITES,
            super::sync_suites::apply_pulled_suites(
                &app_dir.join(crate::http_tests::SUITES_DIR_NAME),
                project_id,
                &shared.test_suites,
                now,
            ),
        ));
    }
    if let Some(checks) = &shared.data_checks {
        out.push((
            EXTRA_CHECKS,
            super::sync_suites::apply_pulled_checks(
                &app_dir.join(crate::data_checks::CHECKS_DIR_NAME),
                project_id,
                checks,
                now,
            )
            .map(usize::from),
        ));
    }
    if let Some(audit) = &shared.audit {
        out.push((
            EXTRA_AUDIT,
            super::sync_audit::apply_pulled_audit(
                &app_dir.join(crate::security_audit::store::AUDIT_DIR_NAME),
                project_id,
                audit,
            )
            .map(usize::from),
        ));
    }
    out
}

/// Checksum isi plaintext (tanpa timestamp memory yang berubah tiap tulis).
pub fn checksum(shared: &SharedProject) -> String {
    let mut s = shared.clone();
    s.project.updated_at = 0;
    for m in &mut s.memory {
        m.updated.clear();
    }
    let json = serde_json::to_string(&s).unwrap_or_default();
    format!("{:x}", md5::compute(json.as_bytes()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeAction {
    Insert,
    Replace,
    Skip,
}

/// Tentukan apa yang dilakukan pada project remote terhadap daftar lokal.
pub fn merge_action(local: &[Project], remote: &Project) -> MergeAction {
    if let Some(l) = local.iter().find(|p| p.id == remote.id) {
        return if remote.updated_at > l.updated_at {
            MergeAction::Replace
        } else {
            MergeAction::Skip
        };
    }
    if local
        .iter()
        .any(|p| p.name.eq_ignore_ascii_case(&remote.name))
    {
        return MergeAction::Skip;
    }
    MergeAction::Insert
}

/// Push semua project lokal yang bisa ditulis. Project milik sendiri di-upsert
/// berdasarkan nama; project milik orang lain dengan akses `editor` di-update
/// lewat id remote.
pub fn push_projects_to_server(
    app_dir: PathBuf,
    account_key: SymKey,
    team_keys: HashMap<String, SymKey>,
    shared_folders: Vec<RemoteSharedFolder>,
    token: String,
    server_url: String,
    result_tx: mpsc::Sender<Result<usize, String>>,
) {
    super::spawn_async(async move {
        let client = ApiClient::new(&server_url);
        let locals = project::load_all(&app_dir);
        if locals.is_empty() {
            let _ = result_tx.send(Ok(0));
            return;
        }
        let remote = match client.list_projects(&token).await {
            Ok(r) => r,
            Err(e) => {
                let _ = result_tx.send(Err(e.to_string()));
                return;
            }
        };

        let mut pushed = 0usize;
        for p in locals {
            if p.is_read_only() {
                continue;
            }
            let shared = build_shared(&app_dir, &p);
            let cs = checksum(&shared);
            let existing = match &p.remote_id {
                Some(id) => remote.iter().find(|r| &r.id == id),
                None => remote
                    .iter()
                    .find(|r| r.name == p.name && r.access.as_deref().is_none_or(|a| a == "owner")),
            };
            if existing.is_some_and(|r| r.client_checksum.as_deref() == Some(&cs)) {
                continue;
            }
            let Some(key) = vault_sync::resolve_key_for_folder(
                &account_key,
                &team_keys,
                &shared_folders,
                "project",
                &p.name,
            ) else {
                continue; // Team key belum terbuka — dicoba lagi tick berikutnya
            };
            let json = match serde_json::to_string(&shared) {
                Ok(j) => j,
                Err(e) => {
                    warn!("[sync_projects] Cannot serialize '{}': {}", p.name, e);
                    continue;
                }
            };
            let payload = match vault_crypto::encrypt_str(key, &json) {
                Ok(c) => c,
                Err(e) => {
                    warn!("[sync_projects] Failed to encrypt '{}': {}", p.name, e);
                    continue;
                }
            };
            let result = if p.owner_id.is_some() {
                let Some(id) = &p.remote_id else { continue };
                let req = UpdateProjectReq {
                    payload: Some(payload),
                    client_checksum: Some(cs),
                    crypto_version: Some(1),
                };
                client.update_project(&token, id, &req).await.map(|_| ())
            } else {
                let req = UpsertProjectReq {
                    name: p.name.clone(),
                    payload,
                    client_checksum: Some(cs),
                    crypto_version: 1,
                };
                client.upsert_project(&token, &req).await.map(|_| ())
            };
            match result {
                Ok(()) => pushed += 1,
                Err(e) => warn!("[sync_projects] Failed to push '{}': {}", p.name, e),
            }
        }
        info!("[sync_projects] Pushed {} project(s)", pushed);
        let _ = result_tx.send(Ok(pushed));
    });
}

/// Tarik dan dekripsi semua project yang terlihat (milik sendiri dan yang
/// dibagikan). Merge dilakukan di thread UI karena perlu membuat folder.
pub fn pull_projects_from_server(
    account_key: SymKey,
    team_keys: HashMap<String, SymKey>,
    shared_folders: Vec<RemoteSharedFolder>,
    token: String,
    server_url: String,
    result_tx: mpsc::Sender<Result<Vec<PulledProject>, String>>,
) {
    super::spawn_async(async move {
        let client = ApiClient::new(&server_url);
        let remote = match client.list_projects(&token).await {
            Ok(r) => r,
            Err(e) => {
                let _ = result_tx.send(Err(e.to_string()));
                return;
            }
        };
        let mut out = Vec::new();
        for r in remote {
            let Some(key) = vault_sync::resolve_key_for_folder(
                &account_key,
                &team_keys,
                &shared_folders,
                "project",
                &r.name,
            ) else {
                info!(
                    "[sync_projects] Skipping '{}': Team key not unlocked yet",
                    r.name
                );
                continue;
            };
            let json = match vault_crypto::decrypt_str(key, &r.payload) {
                Ok(j) => j,
                Err(e) => {
                    warn!("[sync_projects] Failed to decrypt '{}': {}", r.name, e);
                    continue;
                }
            };
            match serde_json::from_str::<SharedProject>(&json) {
                Ok(shared) => out.push(PulledProject {
                    shared,
                    remote_id: r.id,
                    owner_id: r.user_id,
                    access: r.access.unwrap_or_else(|| "owner".to_string()),
                }),
                Err(e) => warn!("[sync_projects] Invalid payload for '{}': {}", r.name, e),
            }
        }
        let _ = result_tx.send(Ok(out));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_rules() {
        let mut local = Project::new("Shop");
        local.updated_at = 100;
        let locals = vec![local.clone()];

        let mut newer = local.clone();
        newer.updated_at = 200;
        assert_eq!(merge_action(&locals, &newer), MergeAction::Replace);

        let mut older = local.clone();
        older.updated_at = 50;
        assert_eq!(merge_action(&locals, &older), MergeAction::Skip);

        let other_same_name = Project::new("shop");
        assert_eq!(merge_action(&locals, &other_same_name), MergeAction::Skip);

        assert_eq!(
            merge_action(&locals, &Project::new("Billing")),
            MergeAction::Insert
        );
    }

    #[test]
    fn checksum_ignores_timestamps_and_local_fields() {
        let mut p = Project::new("Shop");
        p.environments[0].variables.push(crate::project::EnvVar {
            key: "TOKEN".into(),
            value: "should-not-leak".into(),
            secret: true,
            pending_secret: Some("also-not".into()),
        });
        p.shared_team_id = Some("team".into());
        let a = SharedProject {
            project: p.shared_copy(),
            memory: vec![],
            business_flows: None,
            ..Default::default()
        };
        let mut b = a.clone();
        b.project.updated_at += 99;
        assert_eq!(checksum(&a), checksum(&b));
        let json = serde_json::to_string(&a).unwrap();
        assert!(!json.contains("should-not-leak") && !json.contains("also-not"));
        assert!(!json.contains("shared_team_id"));
    }

    fn flow_set(project_id: &str, updated_at: i64, n: usize) -> BusinessFlowSet {
        BusinessFlowSet {
            project_id: project_id.into(),
            updated_at,
            flows: (0..n)
                .map(|i| business_flows::BusinessFlow {
                    id: format!("f{i}"),
                    title: format!("Flow {i}"),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    struct Tmp(std::path::PathBuf);
    impl Tmp {
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    fn tmp() -> Tmp {
        // Jam macOS berpresisi mikrodetik: tanpa nomor urut, dua tes paralel
        // bisa mendapat folder yang sama lalu saling menghapus.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "tabular_sp_{}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    #[test]
    fn build_shared_includes_flows() {
        let app = tmp();
        let set = flow_set("p1", 100, 2);
        business_flows::save_set_in(&app.path().join("business_flows"), &set).unwrap();
        let mut p = Project::new("Shop");
        p.id = "p1".into();
        let shared = build_shared(app.path(), &p);
        assert_eq!(shared.business_flows.unwrap().flows, set.flows);
    }

    #[test]
    fn build_shared_drops_local_repo_key() {
        let app = tmp();
        let dir = app.path().join("business_flows");
        let mut set = flow_set("p1", 100, 1);
        set.repo_key = Some("file:/Users/me/code/shop".into());
        business_flows::save_set_in(&dir, &set).unwrap();
        let mut p = Project::new("Shop");
        p.id = "p1".into();
        let shared = build_shared(app.path(), &p);
        assert_eq!(shared.business_flows.unwrap().repo_key, None);
        // Lokal tetap menyimpan path-nya.
        assert_eq!(
            business_flows::load_set_in(&dir, "p1").repo_key.as_deref(),
            Some("file:/Users/me/code/shop")
        );

        set.repo_key = Some("github.com/acme/shop".into());
        business_flows::save_set_in(&dir, &set).unwrap();
        let shared = build_shared(app.path(), &p);
        assert_eq!(
            shared.business_flows.unwrap().repo_key.as_deref(),
            Some("github.com/acme/shop")
        );
    }

    #[test]
    fn pulled_flows_without_repo_key_keep_local_key() {
        let app = tmp();
        let dir = app.path().join("business_flows");
        let mut local = flow_set("p1", 1, 1);
        local.repo_key = Some("file:/Users/me/code/shop".into());
        business_flows::save_set_in(&dir, &local).unwrap();
        let mut remote = flow_set("p1", 5, 2);
        remote.repo_key = None;
        assert!(apply_pulled_flows(&dir, "p1", Some(&remote)).unwrap());
        assert_eq!(
            business_flows::load_set_in(&dir, "p1").repo_key.as_deref(),
            Some("file:/Users/me/code/shop")
        );
    }

    #[test]
    fn build_shared_without_flows_is_none() {
        let app = tmp();
        let mut p = Project::new("Shop");
        p.id = "p1".into();
        let shared = build_shared(app.path(), &p);
        assert!(shared.business_flows.is_none());
        assert!(
            !serde_json::to_string(&shared)
                .unwrap()
                .contains("business_flows")
        );
    }

    #[test]
    fn checksum_changes_when_flows_change() {
        let p = Project::new("Shop");
        let a = SharedProject {
            project: p.shared_copy(),
            memory: vec![],
            business_flows: Some(flow_set("p1", 1, 1)),
            ..Default::default()
        };
        let mut b = a.clone();
        b.business_flows = Some(flow_set("p1", 1, 2));
        assert_ne!(checksum(&a), checksum(&b));
    }

    #[test]
    fn old_payload_without_flows_parses() {
        let p = Project::new("Shop");
        let json = serde_json::json!({ "project": p.shared_copy() }).to_string();
        let parsed: SharedProject = serde_json::from_str(&json).unwrap();
        assert!(parsed.business_flows.is_none());
    }

    #[test]
    fn should_replace_only_when_newer() {
        let local = flow_set("p1", 100, 1);
        assert!(should_replace_flows(&local, &flow_set("p1", 200, 1)));
        assert!(!should_replace_flows(&flow_set("p1", 200, 1), &local));
        assert!(!should_replace_flows(&local, &flow_set("p1", 100, 1)));
        assert!(!should_replace_flows(&local, &flow_set("p1", 200, 0)));
    }

    #[test]
    fn pull_newer_flows_replace_even_when_project_skipped() {
        let dir = tmp();
        business_flows::save_set_in(dir.path(), &flow_set("p1", 100, 1)).unwrap();
        let remote = flow_set("p1", 200, 3);
        assert_eq!(
            apply_pulled_flows(dir.path(), "p1", Some(&remote)),
            Ok(true)
        );
        assert_eq!(business_flows::load_set_in(dir.path(), "p1"), remote);
        // Lebih lama atau tanpa payload: tidak menulis.
        assert_eq!(
            apply_pulled_flows(dir.path(), "p1", Some(&flow_set("p1", 150, 1))),
            Ok(false)
        );
        assert_eq!(apply_pulled_flows(dir.path(), "p1", None), Ok(false));
    }

    #[test]
    fn pulled_flows_keep_local_project_id() {
        let dir = tmp();
        let remote = flow_set("other", 200, 1);
        assert_eq!(
            apply_pulled_flows(dir.path(), "p1", Some(&remote)),
            Ok(true)
        );
        let loaded = business_flows::load_set_in(dir.path(), "p1");
        assert_eq!(loaded.project_id, "p1");
        assert_eq!(loaded.flows, remote.flows);
        assert!(!dir.path().join("other.json").exists());
    }

    #[test]
    fn apply_extras_writes_all_three_into_temp_dir() {
        let app = tmp();
        let suite = crate::http_tests::HttpTestSuite {
            id: "suite1".into(),
            name: "Checkout".into(),
            project_id: Some("remote-p".into()),
            updated_at: "2026-12-18T00:00:00Z".into(),
            ..Default::default()
        };
        let mut check = crate::data_checks::DataCheck::new("No orphan orders");
        check.id = "c1".into();
        check.sql = "SELECT id FROM orders WHERE customer_id IS NULL".into();
        let checks = crate::data_checks::DataCheckSet {
            project_id: "remote-p".into(),
            checks: vec![check],
            updated_at: "2026-12-18T00:00:00Z".into(),
            ..Default::default()
        };
        let audit = super::super::sync_audit::SharedAudit {
            accepted: vec![crate::security_audit::model::Accepted {
                fingerprint: "fp1".into(),
                reason: "accepted on purpose".into(),
                at: "2026-12-18T00:00:00Z".into(),
            }],
            unaccepted: vec![],
            latest_run: None,
        };
        let shared = SharedProject {
            project: Project::new("Shop"),
            test_suites: vec![suite],
            data_checks: Some(checks),
            audit: Some(audit),
            ..Default::default()
        };
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-18T01:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let first = apply_pulled_extras(app.path(), "local-p", &shared, now);
        assert_eq!(
            first,
            vec![
                (EXTRA_SUITES, Ok(1)),
                (EXTRA_CHECKS, Ok(1)),
                (EXTRA_AUDIT, Ok(1)),
            ]
        );
        assert!(app.path().join("http_tests").join("suite1.json").exists());
        assert!(app.path().join("data_checks").join("local-p.json").exists());
        assert!(
            app.path()
                .join("security_audit")
                .join("local-p.settings.json")
                .exists()
        );
        let second = apply_pulled_extras(app.path(), "local-p", &shared, now);
        assert!(second.iter().all(|(_, r)| r == &Ok(0)));
    }
}
