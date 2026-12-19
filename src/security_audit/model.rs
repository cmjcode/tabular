//! Model temuan, run audit, fingerprint, diff antar-run dan pengaturan project.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Tingkat keparahan temuan, terurut dari paling ringan.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Info,
    Low,
    Medium,
    High,
    Critical,
}

impl Severity {
    pub const ALL: [Severity; 5] = [
        Severity::Critical,
        Severity::High,
        Severity::Medium,
        Severity::Low,
        Severity::Info,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "Info",
            Severity::Low => "Low",
            Severity::Medium => "Medium",
            Severity::High => "High",
            Severity::Critical => "Critical",
        }
    }

    /// Baca nama severity tanpa memedulikan huruf besar/kecil.
    pub fn parse(s: &str) -> Option<Severity> {
        match s.trim().to_ascii_lowercase().as_str() {
            "info" | "informational" => Some(Severity::Info),
            "low" => Some(Severity::Low),
            "medium" => Some(Severity::Medium),
            "high" => Some(Severity::High),
            "critical" => Some(Severity::Critical),
            _ => None,
        }
    }
}

/// Bagian project yang diaudit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    #[default]
    Database,
    Api,
    Code,
    /// Uji API aktif (ADR 0053): hanya environment yang disetujui, tidak pernah Production.
    ActiveApi,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Database => "Databases",
            Scope::Api => "REST API",
            Scope::Code => "Source code",
            Scope::ActiveApi => "Active API",
        }
    }

    pub fn parse(s: &str) -> Option<Scope> {
        match s.trim().to_ascii_lowercase().as_str() {
            "db" | "database" | "databases" => Some(Scope::Database),
            "api" | "rest" | "rest_api" => Some(Scope::Api),
            "code" | "source" | "source_code" => Some(Scope::Code),
            "active" | "active_api" => Some(Scope::ActiveApi),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Transport,
    #[default]
    Access,
    Configuration,
    SensitiveData,
    Governance,
    Authentication,
    Exposure,
    Secrets,
    Injection,
    Cryptography,
    /// Dependensi dengan kerentanan yang diketahui (OSV).
    Dependencies,
}

impl Category {
    pub fn label(self) -> &'static str {
        match self {
            Category::Transport => "Transport",
            Category::Access => "Access",
            Category::Configuration => "Configuration",
            Category::SensitiveData => "Sensitive data",
            Category::Governance => "Governance",
            Category::Authentication => "Authentication",
            Category::Exposure => "Exposure",
            Category::Secrets => "Secrets",
            Category::Injection => "Injection",
            Category::Cryptography => "Cryptography",
            Category::Dependencies => "Vulnerable dependencies",
        }
    }

    /// Baca kategori dari balasan AI (`snake_case`).
    pub fn parse(s: &str) -> Option<Category> {
        serde_json::from_value(serde_json::Value::String(s.trim().to_ascii_lowercase())).ok()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum FindingSource {
    #[default]
    Rule,
    Ai,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiVerdict {
    Confirmed,
    LikelyFalsePositive,
    NeedsReview,
}

impl AiVerdict {
    pub fn label(self) -> &'static str {
        match self {
            AiVerdict::Confirmed => "confirmed",
            AiVerdict::LikelyFalsePositive => "likely false positive",
            AiVerdict::NeedsReview => "needs review",
        }
    }

    pub fn parse(s: &str) -> Option<AiVerdict> {
        serde_json::from_value(serde_json::Value::String(s.trim().to_ascii_lowercase())).ok()
    }
}

/// Catatan AI atas satu temuan aturan. Severity di sini hanya usulan.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiNote {
    pub verdict: AiVerdict,
    pub note: String,
    pub fix: String,
    pub severity: Option<Severity>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Finding {
    /// "DB-ACC-001", "API-AUT-001", atau "AI" untuk saran AI.
    pub check: String,
    pub fingerprint: String,
    pub scope: Scope,
    pub category: Category,
    pub severity: Severity,
    pub title: String,
    pub target: String,
    /// Fakta yang memicu, tanpa rahasia.
    pub evidence: String,
    pub advice: String,
    pub reference: String,
    pub source: FindingSource,
    #[serde(default)]
    pub ai: Option<AiNote>,
}

/// Cek yang tidak bisa dijalankan, beserta alasannya.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Skipped {
    pub check: String,
    pub target: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiStatus {
    #[default]
    NotRequested,
    Used {
        backend: String,
    },
    Failed {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RunCounts {
    pub connections: usize,
    pub requests: usize,
    pub repositories: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct AuditRun {
    pub run_id: String,
    pub project_id: String,
    pub project_name: String,
    pub environment: Option<String>,
    pub started_at: String,
    pub finished_at: String,
    pub operator: String,
    pub scopes: Vec<Scope>,
    pub targets: Vec<String>,
    pub findings: Vec<Finding>,
    pub skipped: Vec<Skipped>,
    /// Giliran AI atas fakta database dan API.
    #[serde(default)]
    pub ai: AiStatus,
    /// Giliran AI yang membaca kode.
    #[serde(default)]
    pub ai_code: AiStatus,
    #[serde(default)]
    pub counts: RunCounts,
    /// Per repository: commit yang diaudit dan seberapa banyak yang dibaca AI.
    #[serde(default)]
    pub code_basis: Vec<CodeBasis>,
    /// Sumber OSV yang dipakai ("online"/"offline"); None = tidak dicek.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub osv_mode: Option<String>,
    /// Run dimulai oleh jadwal harian (aturan saja, tanpa AI).
    #[serde(default)]
    pub scheduled: bool,
}

/// Urutan tampilan temuan: severity turun, lalu check, lalu target.
pub fn finding_order(a: &Finding, b: &Finding) -> std::cmp::Ordering {
    b.severity
        .cmp(&a.severity)
        .then_with(|| a.check.cmp(&b.check))
        .then_with(|| a.target.cmp(&b.target))
}

/// Alasan `Skipped` saat run dibatalkan (lihat `run.rs`).
pub const CANCELLED_REASON: &str = "the audit was cancelled";

impl AuditRun {
    /// Ada area yang gagal dicek (koneksi gagal, fakta database tidak terbaca, dibatalkan).
    pub fn incomplete(&self) -> bool {
        self.skipped.iter().any(|s| {
            s.check == "facts:connect"
                || (s.check == "facts" && s.target == "databases")
                || s.reason == CANCELLED_REASON
                || (s.check == "CODE-DEP-001" && s.reason.starts_with(super::osv::OSV_UNREACHABLE))
                || (s.check == "active" && s.reason.starts_with(super::active::RESIDUE_REASON))
        })
    }

    /// Apakah area temuan `prev` (koneksi, API, repository) benar-benar dicek
    /// ulang di run ini; kalau tidak, hilangnya temuan bukan bukti perbaikan.
    fn rechecked(&self, prev: &Finding) -> bool {
        if !self.scopes.contains(&prev.scope)
            || self.skipped.iter().any(|s| s.reason == CANCELLED_REASON)
        {
            return false;
        }
        let area = prev.target.split(" / ").next().unwrap_or("").trim();
        let skipped_here = |check: &str| {
            self.skipped
                .iter()
                .any(|s| s.target == area && (s.check == check || s.check.starts_with("facts")))
        };
        match prev.scope {
            Scope::Database => {
                self.targets.iter().any(|t| t == &format!("db: {area}"))
                    && !skipped_here(&prev.check)
                    && !self
                        .skipped
                        .iter()
                        .any(|s| s.check == "facts" && s.target == "databases")
            }
            Scope::Api => !self.skipped.iter().any(|s| {
                s.check == "probe" && (s.target == "all requests" || s.target == prev.target)
            }),
            Scope::Code => self
                .targets
                .iter()
                .any(|t| t.starts_with(&format!("code: {area} "))),
            Scope::ActiveApi => !self.skipped.iter().any(|s| {
                (s.check == "active" && s.target == "all")
                    || (s.check == "probe"
                        && (s.target == "all requests" || s.target == prev.target))
            }),
        }
    }

    /// Temuan aturan yang belum diterima, terurut severity turun lalu check lalu target.
    pub fn open_findings<'a>(&'a self, settings: &AuditSettings) -> Vec<&'a Finding> {
        let mut out: Vec<&Finding> = self
            .findings
            .iter()
            .filter(|f| f.source == FindingSource::Rule && !settings.is_accepted(&f.fingerprint))
            .collect();
        out.sort_by(|a, b| finding_order(a, b));
        out
    }

    /// Severity tertinggi dari temuan aturan yang terbuka.
    pub fn worst(&self, settings: &AuditSettings) -> Option<Severity> {
        self.open_findings(settings)
            .iter()
            .map(|f| f.severity)
            .max()
    }

    pub fn verdict(&self, settings: &AuditSettings) -> &'static str {
        match self.worst(settings) {
            None if self.incomplete() => "Incomplete",
            None => "Clean",
            Some(s) if s >= Severity::High => "At risk",
            Some(_) => "Attention",
        }
    }
}

/// 16 hex pertama dari sha256(check + "\n" + target huruf kecil).
pub fn fingerprint(check: &str, target: &str) -> String {
    let mut h = Sha256::new();
    h.update(check.as_bytes());
    h.update(b"\n");
    h.update(target.trim().to_lowercase().as_bytes());
    let digest = h.finalize();
    hex::encode(&digest[..8])
}

/// Perbandingan dua run menurut fingerprint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct RunDiff {
    pub new: Vec<String>,
    pub fixed: Vec<String>,
    pub remaining: Vec<String>,
    /// Temuan run sebelumnya yang areanya tidak dicek ulang kali ini.
    #[serde(default)]
    pub unverified: Vec<String>,
}

/// Hanya temuan aturan yang dibandingkan; saran AI bisa berubah tiap run.
pub fn diff(previous: Option<&AuditRun>, current: &AuditRun) -> RunDiff {
    let rule_fps = |run: &AuditRun| -> Vec<String> {
        let mut seen = HashSet::new();
        run.findings
            .iter()
            .filter(|f| f.source == FindingSource::Rule)
            .filter(|f| seen.insert(f.fingerprint.clone()))
            .map(|f| f.fingerprint.clone())
            .collect()
    };
    let cur = rule_fps(current);
    let Some(prev_run) = previous else {
        return RunDiff {
            new: cur,
            ..Default::default()
        };
    };
    let prev = rule_fps(prev_run);
    let prev_set: HashSet<&String> = prev.iter().collect();
    let cur_set: HashSet<&String> = cur.iter().collect();
    let gone: Vec<String> = prev
        .iter()
        .filter(|f| !cur_set.contains(f))
        .cloned()
        .collect();
    let checked_again = |fp: &String| {
        prev_run
            .findings
            .iter()
            .find(|f| &f.fingerprint == fp)
            .is_some_and(|f| current.rechecked(f))
    };
    RunDiff {
        new: cur
            .iter()
            .filter(|f| !prev_set.contains(f))
            .cloned()
            .collect(),
        fixed: gone.iter().filter(|f| checked_again(f)).cloned().collect(),
        remaining: cur
            .iter()
            .filter(|f| prev_set.contains(f))
            .cloned()
            .collect(),
        unverified: gone.iter().filter(|f| !checked_again(f)).cloned().collect(),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Accepted {
    pub fingerprint: String,
    pub reason: String,
    /// RFC 3339 (data lama: tanggal `YYYY-MM-DD`).
    pub at: String,
}

impl Accepted {
    /// Tanggal penerimaan untuk tampilan (`YYYY-MM-DD`).
    pub fn day(&self) -> &str {
        self.at.get(..10).unwrap_or(&self.at)
    }
}

/// Jejak "Reopen" sebuah penerimaan risiko, supaya pull penerimaan lama dari
/// tim tidak menghidupkannya lagi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tombstone {
    pub fingerprint: String,
    /// RFC 3339.
    pub at: String,
}

fn yes() -> bool {
    true
}

/// Pengaturan audit per project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditSettings {
    pub project_id: String,
    #[serde(default)]
    pub accepted: Vec<Accepted>,
    #[serde(default = "yes")]
    pub use_ai: bool,
    /// Pilihan terakhir di jendela audit, dipulihkan saat dibuka lagi.
    #[serde(default)]
    pub setup: Option<AuditSetup>,
    /// Persetujuan dan target uji API aktif (ADR 0053).
    #[serde(default)]
    pub active: super::active::ActiveSetup,
    /// Jadwal audit harian (aturan sama dengan jadwal Data Health). Hanya
    /// aturan, tanpa AI; tidak pernah dikirim ke tim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schedule: Option<crate::data_checks::CheckSchedule>,
    /// Penerimaan yang dibuka lagi (Reopen); ikut sync tim.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unaccepted: Vec<Tombstone>,
}

/// Setup audit yang disimpan per project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditSetup {
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default = "yes")]
    pub databases: bool,
    #[serde(default = "yes")]
    pub api: bool,
    #[serde(default = "yes")]
    pub code: bool,
    /// AI hanya membaca kode yang berubah sejak tinjauan AI terakhir.
    #[serde(default = "yes")]
    pub changed_code_only: bool,
    /// Tanyakan kerentanan dependensi ke OSV.dev (opt-in; hanya nama dan versi paket).
    #[serde(default)]
    pub osv_online: bool,
    /// Pindai riwayat git untuk rahasia yang sudah dihapus (CODE-SEC-003).
    #[serde(default = "yes")]
    pub scan_history: bool,
}

impl Default for AuditSetup {
    fn default() -> Self {
        Self {
            environment: None,
            databases: true,
            api: true,
            code: true,
            changed_code_only: true,
            osv_online: false,
            scan_history: true,
        }
    }
}

/// Dasar giliran AI kode untuk satu repository dalam satu run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct CodeBasis {
    pub repo: String,
    /// HEAD pendek yang dipindai; None bila bukan repo git.
    #[serde(default)]
    pub commit: Option<String>,
    /// Commit tinjauan AI sebelumnya bila hanya perubahan yang dibaca;
    /// None = AI membaca seluruh repository (atau tidak membaca sama sekali).
    #[serde(default)]
    pub since: Option<String>,
    /// Jumlah file yang berubah sejak `since`.
    #[serde(default)]
    pub changed_files: usize,
    /// Tinjauan AI untuk repository ini lengkap sampai `commit` (dipakai
    /// sebagai dasar run berikutnya).
    #[serde(default)]
    pub ai_reviewed: bool,
}

impl CodeBasis {
    /// Kalimat untuk UI dan laporan.
    pub fn describe(&self) -> String {
        match (&self.since, self.ai_reviewed) {
            (Some(since), true) if self.changed_files == 0 => format!(
                "{}: no change since {since}, the previous AI review was kept",
                self.repo
            ),
            (Some(since), true) => format!(
                "{}: AI read {} file(s) changed since {since}",
                self.repo, self.changed_files
            ),
            (None, true) => format!("{}: AI read the whole repository", self.repo),
            _ => format!("{}: no AI review", self.repo),
        }
    }
}

impl Default for AuditSettings {
    fn default() -> Self {
        Self {
            project_id: String::new(),
            accepted: Vec::new(),
            use_ai: true,
            setup: None,
            active: Default::default(),
            schedule: None,
            unaccepted: Vec::new(),
        }
    }
}

/// Apakah audit terjadwal jatuh tempo; aturannya sama persis dengan
/// `data_checks::schedule_due` (satu run per hari, run yang terlewat tidak
/// diulang per hari).
pub fn audit_due(
    settings: &AuditSettings,
    now: chrono::NaiveDateTime,
    last_started: Option<chrono::NaiveDateTime>,
) -> bool {
    settings
        .schedule
        .as_ref()
        .is_some_and(|s| crate::data_checks::schedule_due(s, now, last_started))
}

/// Setup untuk run terjadwal: setup terakhir (atau default), dengan
/// environment dari jadwal bila jadwal menyebutkannya.
pub fn scheduled_request_setup(settings: &AuditSettings) -> AuditSetup {
    let mut setup = settings.setup.clone().unwrap_or_default();
    if let Some(env) = settings
        .schedule
        .as_ref()
        .and_then(|s| s.environment.clone())
    {
        setup.environment = Some(env);
    }
    setup
}

impl AuditSettings {
    pub fn is_accepted(&self, fingerprint: &str) -> bool {
        self.accepted.iter().any(|a| a.fingerprint == fingerprint)
    }

    pub fn accepted_entry(&self, fingerprint: &str) -> Option<&Accepted> {
        self.accepted.iter().find(|a| a.fingerprint == fingerprint)
    }

    pub fn accept(&mut self, fingerprint: &str, reason: &str, at: &str) -> Result<(), String> {
        let reason = reason.trim();
        if reason.chars().count() < 10 {
            return Err("give a reason of at least 10 characters".into());
        }
        self.accepted.retain(|a| a.fingerprint != fingerprint);
        self.unaccepted.retain(|t| t.fingerprint != fingerprint);
        self.accepted.push(Accepted {
            fingerprint: fingerprint.to_string(),
            reason: reason.to_string(),
            at: at.to_string(),
        });
        Ok(())
    }

    /// Buka lagi penerimaan risiko; jejaknya disimpan untuk sync tim.
    pub fn unaccept(&mut self, fingerprint: &str) {
        let at = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        self.unaccept_at(fingerprint, &at);
    }

    pub fn unaccept_at(&mut self, fingerprint: &str, at: &str) {
        let was_accepted = self.is_accepted(fingerprint);
        self.accepted.retain(|a| a.fingerprint != fingerprint);
        if was_accepted {
            self.unaccepted.retain(|t| t.fingerprint != fingerprint);
            self.unaccepted.push(Tombstone {
                fingerprint: fingerprint.to_string(),
                at: at.to_string(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finding(check: &str, target: &str, severity: Severity, source: FindingSource) -> Finding {
        Finding {
            check: check.into(),
            fingerprint: fingerprint(check, target),
            scope: Scope::Database,
            category: Category::Access,
            severity,
            title: "t".into(),
            target: target.into(),
            evidence: String::new(),
            advice: String::new(),
            reference: String::new(),
            source,
            ai: None,
        }
    }

    fn run_with(findings: Vec<Finding>) -> AuditRun {
        AuditRun {
            run_id: "r1".into(),
            project_id: "p1".into(),
            findings,
            ..Default::default()
        }
    }

    #[test]
    fn fingerprint_is_stable_and_case_insensitive_on_target() {
        assert_eq!(
            fingerprint("DB-GOV-001", "Main / public.Orders"),
            fingerprint("DB-GOV-001", "main / public.orders")
        );
        assert_ne!(
            fingerprint("DB-GOV-001", "main / a"),
            fingerprint("DB-GOV-002", "main / a")
        );
        assert_eq!(fingerprint("x", "y").len(), 16);
    }

    #[test]
    fn verdict_ignores_ai_and_accepted_findings() {
        let a = finding("DB-ACC-001", "a", Severity::High, FindingSource::Rule);
        let b = finding("DB-GOV-001", "b", Severity::Low, FindingSource::Rule);
        let c = finding("AI", "c", Severity::Critical, FindingSource::Ai);
        let (fa, fb) = (a.fingerprint.clone(), b.fingerprint.clone());
        let run = run_with(vec![a, b, c]);
        let mut settings = AuditSettings::default();
        assert_eq!(run.worst(&settings), Some(Severity::High));
        assert_eq!(run.verdict(&settings), "At risk");
        settings
            .accept(&fa, "known and accepted risk", "t")
            .unwrap();
        assert_eq!(run.worst(&settings), Some(Severity::Low));
        assert_eq!(run.verdict(&settings), "Attention");
        settings
            .accept(&fb, "known and accepted risk", "t")
            .unwrap();
        assert_eq!(run.worst(&settings), None);
        assert_eq!(run.verdict(&settings), "Clean");
    }

    #[test]
    fn open_findings_are_sorted_and_rule_only() {
        let run = run_with(vec![
            finding("DB-GOV-001", "b", Severity::Low, FindingSource::Rule),
            finding("AI", "z", Severity::High, FindingSource::Ai),
            finding("DB-ACC-004", "a", Severity::Critical, FindingSource::Rule),
        ]);
        let open: Vec<&str> = run
            .open_findings(&AuditSettings::default())
            .iter()
            .map(|f| f.check.as_str())
            .collect();
        assert_eq!(open, ["DB-ACC-004", "DB-GOV-001"]);
    }

    fn settings(project_id: &str) -> AuditSettings {
        AuditSettings {
            project_id: project_id.into(),
            ..Default::default()
        }
    }

    fn daily(at: &str, environment: Option<&str>) -> crate::data_checks::CheckSchedule {
        crate::data_checks::CheckSchedule {
            enabled: true,
            daily_at: at.into(),
            environment: environment.map(Into::into),
        }
    }

    #[test]
    fn old_settings_without_schedule_still_load() {
        let s: AuditSettings = serde_json::from_str(r#"{"project_id":"p"}"#).unwrap();
        assert!(s.schedule.is_none());
        let json = serde_json::to_string(&s).unwrap();
        assert!(!json.contains("schedule"));
    }

    #[test]
    fn audit_due_follows_data_check_rule() {
        let mut s = settings("p");
        let at = |h, m| {
            chrono::NaiveDate::from_ymd_opt(2026, 12, 18)
                .unwrap()
                .and_hms_opt(h, m, 0)
                .unwrap()
        };
        assert!(!audit_due(&s, at(9, 0), None));
        s.schedule = Some(daily("06:00", None));
        assert!(!audit_due(&s, at(5, 59), None));
        assert!(audit_due(&s, at(9, 0), None));
        assert!(!audit_due(&s, at(9, 0), Some(at(6, 1))));
        s.schedule.as_mut().unwrap().enabled = false;
        assert!(!audit_due(&s, at(9, 0), None));
    }

    #[test]
    fn scheduled_setup_uses_schedule_environment() {
        let mut s = settings("p");
        assert_eq!(scheduled_request_setup(&s), AuditSetup::default());
        s.setup = Some(AuditSetup {
            environment: Some("Staging".into()),
            api: false,
            ..Default::default()
        });
        s.schedule = Some(daily("06:00", None));
        assert_eq!(
            scheduled_request_setup(&s).environment.as_deref(),
            Some("Staging")
        );
        s.schedule = Some(daily("06:00", Some("QA")));
        let setup = scheduled_request_setup(&s);
        assert_eq!(setup.environment.as_deref(), Some("QA"));
        assert!(!setup.api);
    }

    #[test]
    fn accept_needs_a_reason() {
        let err = AuditSettings::default().accept("abc", "  ok ", "t");
        assert_eq!(
            err,
            Err("give a reason of at least 10 characters".to_string())
        );
        let mut s = AuditSettings::default();
        s.accept("abc", "accepted on purpose", "t").unwrap();
        assert!(s.is_accepted("abc"));
        s.unaccept("abc");
        assert!(!s.is_accepted("abc"));
        assert_eq!(s.unaccepted.len(), 1);
        // Menerima lagi menghapus jejak Reopen.
        s.accept("abc", "accepted again on purpose", "t2").unwrap();
        assert!(s.unaccepted.is_empty());
        // Reopen finding yang tidak diterima tidak meninggalkan jejak.
        s.unaccept("zzz");
        assert!(s.unaccepted.is_empty());
    }

    #[test]
    fn diff_by_fingerprint() {
        let a = finding("X", "a", Severity::Low, FindingSource::Rule);
        let b = finding("X", "b", Severity::Low, FindingSource::Rule);
        let c = finding("X", "c", Severity::Low, FindingSource::Rule);
        let prev = run_with(vec![a.clone(), b.clone()]);
        let mut cur = run_with(vec![b.clone(), c.clone()]);
        // Area temuan (koneksi "a") dicek ulang di run ini.
        cur.scopes = vec![a.scope];
        cur.targets = vec!["db: a".into()];
        let d = diff(Some(&prev), &cur);
        assert_eq!(d.new, vec![c.fingerprint.clone()]);
        assert_eq!(d.fixed, vec![a.fingerprint.clone()]);
        assert_eq!(d.remaining, vec![b.fingerprint.clone()]);
        let d = diff(None, &cur);
        assert_eq!(d.new.len(), 2);
        assert!(d.fixed.is_empty() && d.remaining.is_empty());
    }

    #[test]
    fn scope_active_roundtrip_and_parse() {
        assert_eq!(Scope::parse("active"), Some(Scope::ActiveApi));
        assert_eq!(Scope::parse("Active_API"), Some(Scope::ActiveApi));
        assert_eq!(Scope::ActiveApi.label(), "Active API");
        let json = serde_json::to_string(&Scope::ActiveApi).unwrap();
        assert_eq!(json, "\"active_api\"");
        let back: Scope = serde_json::from_str(&json).unwrap();
        assert_eq!(back, Scope::ActiveApi);
        // Pengaturan lama tanpa `active` tetap terbaca.
        let old: AuditSettings =
            serde_json::from_str(r#"{"project_id":"p1","accepted":[],"use_ai":true}"#).unwrap();
        assert!(old.active.consents.is_empty());
    }

    #[test]
    fn severity_and_scope_labels() {
        assert_eq!(Severity::parse("HIGH"), Some(Severity::High));
        assert_eq!(Severity::parse("nope"), None);
        assert_eq!(Severity::Critical.label(), "Critical");
        assert_eq!(Scope::Code.label(), "Source code");
        assert_eq!(Scope::Api.label(), "REST API");
        assert!(Severity::Critical > Severity::High);
        let json = serde_json::to_string(&Category::SensitiveData).unwrap();
        assert_eq!(json, "\"sensitive_data\"");
    }

    #[test]
    fn old_run_without_new_fields_still_loads() {
        let json = r#"{"run_id":"r","project_id":"p","project_name":"P","environment":null,
            "started_at":"a","finished_at":"b","operator":"o","scopes":["database"],"targets":[],
            "findings":[],"skipped":[],"ai":"not_requested"}"#;
        let run: AuditRun = serde_json::from_str(json).unwrap();
        assert_eq!(run.ai_code, AiStatus::NotRequested);
    }

    #[test]
    fn unchecked_areas_are_not_fixed() {
        let old = Finding {
            check: "DB-ACC-004".into(),
            fingerprint: fingerprint("DB-ACC-004", "main / old@localhost"),
            scope: Scope::Database,
            target: "main / old@localhost".into(),
            ..Default::default()
        };
        let previous = AuditRun {
            scopes: vec![Scope::Database],
            findings: vec![old.clone()],
            ..Default::default()
        };
        // Koneksi tidak terjangkau kali ini: bukan "fixed".
        let unreachable = AuditRun {
            scopes: vec![Scope::Database],
            targets: vec!["db: main".into()],
            skipped: vec![Skipped {
                check: "facts:connect".into(),
                target: "main".into(),
                reason: "timeout".into(),
            }],
            ..Default::default()
        };
        let d = diff(Some(&previous), &unreachable);
        assert!(d.fixed.is_empty(), "{d:?}");
        assert_eq!(d.unverified, vec![old.fingerprint.clone()]);
        // Scope database tidak dijalankan.
        let other = AuditRun {
            scopes: vec![Scope::Api],
            ..Default::default()
        };
        assert!(diff(Some(&previous), &other).fixed.is_empty());
        // Dicek ulang dan hilang: fixed.
        let rechecked = AuditRun {
            scopes: vec![Scope::Database],
            targets: vec!["db: main".into()],
            ..Default::default()
        };
        assert_eq!(
            diff(Some(&previous), &rechecked).fixed,
            vec![old.fingerprint]
        );
    }

    #[test]
    fn run_that_could_not_connect_is_incomplete() {
        let s = AuditSettings::default();
        let run = AuditRun {
            scopes: vec![Scope::Database],
            skipped: vec![Skipped {
                check: "facts:connect".into(),
                target: "main".into(),
                reason: "connection refused".into(),
            }],
            ..Default::default()
        };
        assert!(run.incomplete());
        assert_eq!(run.verdict(&s), "Incomplete");
        let cancelled = AuditRun {
            skipped: vec![Skipped {
                check: "audit".into(),
                target: "remaining stages".into(),
                reason: "the audit was cancelled".into(),
            }],
            ..Default::default()
        };
        assert_eq!(cancelled.verdict(&s), "Incomplete");
        // Probe Production yang ditolak adalah pilihan, bukan run yang gagal.
        let declined = AuditRun {
            skipped: vec![Skipped {
                check: "probe".into(),
                target: "all requests".into(),
                reason: "probing a Production API needs --allow-production".into(),
            }],
            ..Default::default()
        };
        assert_eq!(declined.verdict(&s), "Clean");
    }
}
