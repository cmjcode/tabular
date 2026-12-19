//! Scope "Active API" (ADR 0053): request yang dirancang untuk menemukan apa
//! yang tidak terlihat dari pemeriksaan pasif — BOLA dengan dua akun, mass
//! assignment lewat langkah suite, rate limit, dan probe injeksi deteksi.
//!
//! Aturan keras: hanya environment yang disetujui user (per environment,
//! gugur bila jenisnya berubah, dihapus/diganti nama, atau setelah 90 hari),
//! tidak pernah Production atau environment tanpa jenis, tanpa override.
//! [`allowed`] adalah satu-satunya gerbang; setiap pintu masuk memanggilnya.
//! Bukti tidak pernah memuat nilai dari respons.

use serde::{Deserialize, Serialize};

use super::db_checks::CheckInfo;
use super::model::AuditSettings;
use crate::connection_env::Environment;
use crate::project::Project;

/// Persetujuan uji aktif untuk satu environment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveConsent {
    pub environment: String,
    /// Jenis environment saat persetujuan (`Environment::key()`).
    pub kind: String,
    pub operator: String,
    /// RFC 3339.
    pub at: String,
}

/// Pengaturan uji aktif per project (disimpan di `AuditSettings`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ActiveSetup {
    #[serde(default)]
    pub consents: Vec<ActiveConsent>,
    /// Request login (id di koleksi project) untuk kedua akun.
    #[serde(default)]
    pub login_request_id: Option<String>,
    /// Langkah suite untuk mass assignment: (suite id, step id).
    #[serde(default)]
    pub mass_assignment: Vec<(String, String)>,
    /// Request GET untuk uji rate limit (id); None = request GET pertama yang lolos dengan auth.
    #[serde(default)]
    pub rate_limit_request_id: Option<String>,
}

/// Registry cek scope Active API (diisi per probe).
pub const ACTIVE_CHECKS: &[CheckInfo] = &[];

pub const CONSENT_DAYS: i64 = 90;
pub const ACTIVE_BUDGET: usize = 300;
pub const ACTIVE_RPS: u32 = 10;
pub const USER_B_VAR: &str = "login_user_b";
pub const PASSWORD_B_VAR: &str = "login_password_b";

/// Jenis environment yang dikenali, atau pesan gerbang bila tidak boleh.
fn env_kind(project: &Project, env_name: &str) -> Result<Environment, String> {
    let env = project
        .env(env_name)
        .ok_or_else(|| format!("environment '{env_name}' not found"))?;
    let kind = env.environment().ok_or_else(|| {
        format!(
            "set the kind of environment '{env_name}' (Development, Testing, Staging or Local) before running active tests"
        )
    })?;
    if kind == Environment::Production {
        return Err("active API tests never run on Production".into());
    }
    Ok(kind)
}

/// Satu-satunya gerbang. Err berisi alasan English.
pub fn allowed(
    project: &Project,
    env_name: &str,
    settings: &AuditSettings,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let kind = env_kind(project, env_name)?;
    let consent = settings
        .active
        .consents
        .iter()
        .find(|c| c.environment == env_name)
        .ok_or_else(|| {
            format!(
                "active tests are not allowed on '{env_name}'; allow them in Project > Security Audit"
            )
        })?;
    if consent.kind != kind.key() {
        return Err(format!(
            "the kind of '{env_name}' changed since active tests were allowed; allow them again"
        ));
    }
    let at = chrono::DateTime::parse_from_rfc3339(&consent.at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .map_err(|_| format!("the permission for '{env_name}' expired; allow it again"))?;
    if now - at > chrono::Duration::days(CONSENT_DAYS) || at > now + chrono::Duration::days(1) {
        return Err(format!(
            "the permission for '{env_name}' expired; allow it again"
        ));
    }
    Ok(())
}

/// Simpan persetujuan untuk `env_name` (menggantikan yang lama). Menolak
/// Production dan environment tanpa jenis.
pub fn give_consent(
    settings: &mut AuditSettings,
    project: &Project,
    env_name: &str,
    operator: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> Result<(), String> {
    let kind = env_kind(project, env_name)?;
    settings
        .active
        .consents
        .retain(|c| c.environment != env_name);
    settings.active.consents.push(ActiveConsent {
        environment: env_name.to_string(),
        kind: kind.key().to_string(),
        operator: operator.to_string(),
        at: now.to_rfc3339(),
    });
    Ok(())
}

/// Cabut persetujuan untuk `env_name`.
pub fn revoke_consent(settings: &mut AuditSettings, env_name: &str) {
    settings
        .active
        .consents
        .retain(|c| c.environment != env_name);
}

/// Persetujuan yang tersimpan untuk `env_name` (untuk ditampilkan).
pub fn consent_for<'a>(settings: &'a AuditSettings, env_name: &str) -> Option<&'a ActiveConsent> {
    settings
        .active
        .consents
        .iter()
        .find(|c| c.environment == env_name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::ProjectEnv;

    fn project(kind: Option<Environment>, name: &str) -> Project {
        Project {
            id: "p1".into(),
            name: "Shop".into(),
            environments: vec![ProjectEnv::new(name, kind)],
            ..Default::default()
        }
    }

    fn now() -> chrono::DateTime<chrono::Utc> {
        chrono::DateTime::parse_from_rfc3339("2026-12-19T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc)
    }

    #[test]
    fn gate_refuses_production_and_unknown_kinds() {
        let s = AuditSettings::default();
        let prod = project(Some(Environment::Production), "Live");
        assert_eq!(
            allowed(&prod, "Live", &s, now()).unwrap_err(),
            "active API tests never run on Production"
        );
        // Nama tanpa petunjuk dan jenis kosong: tidak dikenal.
        let unknown = project(None, "Blue");
        assert!(
            allowed(&unknown, "Blue", &s, now())
                .unwrap_err()
                .starts_with("set the kind of environment 'Blue'")
        );
        // "Prod EU" tanpa jenis ditebak Production dari namanya.
        let disguised = project(None, "Prod EU");
        let err = allowed(&disguised, "Prod EU", &s, now()).unwrap_err();
        assert!(
            err == "active API tests never run on Production" || err.starts_with("set the kind"),
            "{err}"
        );
        let staging = project(Some(Environment::Staging), "Staging");
        assert!(
            allowed(&staging, "Staging", &s, now())
                .unwrap_err()
                .contains("not allowed on 'Staging'")
        );
    }

    #[test]
    fn consent_void_when_kind_changes_or_unknown() {
        let mut s = AuditSettings::default();
        let staging = project(Some(Environment::Staging), "QA");
        give_consent(&mut s, &staging, "QA", "tester", now()).unwrap();
        assert_eq!(allowed(&staging, "QA", &s, now()), Ok(()));

        let to_prod = project(Some(Environment::Production), "QA");
        assert_eq!(
            allowed(&to_prod, "QA", &s, now()).unwrap_err(),
            "active API tests never run on Production"
        );
        let to_dev = project(Some(Environment::Development), "QA");
        assert!(
            allowed(&to_dev, "QA", &s, now())
                .unwrap_err()
                .contains("changed")
        );
        let to_unknown = project(None, "QA");
        assert!(allowed(&to_unknown, "QA", &s, now()).is_err());

        let later = now() + chrono::Duration::days(91);
        assert!(
            allowed(&staging, "QA", &s, later)
                .unwrap_err()
                .contains("expired")
        );

        let renamed = project(Some(Environment::Staging), "QA 2");
        assert_eq!(
            allowed(&renamed, "QA", &s, now()).unwrap_err(),
            "environment 'QA' not found"
        );

        revoke_consent(&mut s, "QA");
        assert!(allowed(&staging, "QA", &s, now()).is_err());
    }

    #[test]
    fn give_consent_refuses_production() {
        let mut s = AuditSettings::default();
        let prod = project(Some(Environment::Production), "Production");
        assert!(give_consent(&mut s, &prod, "Production", "t", now()).is_err());
        let unknown = project(None, "Blue");
        assert!(give_consent(&mut s, &unknown, "Blue", "t", now()).is_err());
        assert!(s.active.consents.is_empty());
    }
}
