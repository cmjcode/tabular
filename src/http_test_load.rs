//! Load test untuk langkah suite: profil durasi, ramp-up, virtual user dan
//! target RPS opsional. Modul headless; UI hanya menerima ringkasan per detik.
//!
//! Aturan keamanan:
//! - load tidak pernah berjalan di environment Production (`load_allowed`);
//! - hanya request baca (GET, HEAD, OPTIONS) yang boleh punya profil load;
//! - run biasa melewati langkah load; hanya `RunScope::include_load` yang
//!   menjalankannya (MCP tidak pernah menyetelnya).

use serde::{Deserialize, Serialize};

use crate::http_tests::{HttpTestStep, HttpTestSuite};

/// Batas durasi satu profil (detik).
pub const MAX_DURATION_S: u32 = 600;
/// Batas virtual user (thread pengirim).
pub const MAX_VUS: u32 = 200;
/// Batas target request per detik.
pub const MAX_RPS: u32 = 2_000;
/// RPS per virtual user di atas angka ini memicu peringatan lint.
pub const RPS_PER_VU_WARNING: u32 = 50;

/// Profil load satu langkah.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoadProfile {
    pub duration_s: u32,
    #[serde(default)]
    pub ramp_up_s: u32,
    pub vus: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_rps: Option<u32>,
}

impl Default for LoadProfile {
    fn default() -> Self {
        Self {
            duration_s: 30,
            ramp_up_s: 5,
            vus: 10,
            target_rps: None,
        }
    }
}

impl LoadProfile {
    /// Profil dengan nilai dijepit ke batas (dipakai runner dan parser AI).
    pub fn clamped(self) -> Self {
        let duration_s = self.duration_s.clamp(1, MAX_DURATION_S);
        Self {
            duration_s,
            ramp_up_s: self.ramp_up_s.min(duration_s),
            vus: self.vus.clamp(1, MAX_VUS),
            target_rps: self.target_rps.map(|r| r.clamp(1, MAX_RPS)),
        }
    }

    /// Perkiraan jumlah request (untuk konfirmasi dan petunjuk UI). Tanpa
    /// target RPS diasumsikan 10 request per detik per VU aktif.
    pub fn estimated_requests(&self) -> u64 {
        let p = self.clamped();
        match p.target_rps {
            Some(rps) => rps as u64 * p.duration_s as u64,
            None => {
                // Selama ramp-up rata-rata separuh VU aktif.
                let full = (p.duration_s - p.ramp_up_s) as u64 * p.vus as u64;
                let ramp = p.ramp_up_s as u64 * p.vus.div_ceil(2) as u64;
                (full + ramp) * 10
            }
        }
    }
}

/// Langkah aktif yang membawa profil load.
pub fn is_load_step(step: &HttpTestStep) -> bool {
    step.enabled && step.load.is_some()
}

/// Suite punya setidaknya satu langkah load yang aktif.
pub fn has_load_steps(suite: &HttpTestSuite) -> bool {
    suite.steps.iter().any(is_load_step)
}

/// Err berisi alasan English bila suite tidak boleh menjalankan load di
/// environment ini. Satu-satunya tempat keputusan ini dibuat (GUI, CLI, MCP).
pub fn load_allowed(suite: &HttpTestSuite, production: bool) -> Result<(), String> {
    if production && has_load_steps(suite) {
        return Err("Load tests never run on a Production environment.".into());
    }
    if let Some(step) = suite
        .steps
        .iter()
        .find(|s| is_load_step(s) && (s.mutates() || s.is_db()))
    {
        return Err(format!(
            "Load profiles run only on GET, HEAD and OPTIONS requests: '{}'",
            step.name
        ));
    }
    Ok(())
}

/// Nama target assertion yang berlaku untuk langkah load.
pub const LOAD_TARGETS: [&str; 7] = [
    "load:requests",
    "load:rps",
    "load:error_rate",
    "load:p50_ms",
    "load:p95_ms",
    "load:p99_ms",
    "load:max_ms",
];

/// Target assertion `load:*` yang dikenal.
pub fn is_load_target(target: &str) -> bool {
    LOAD_TARGETS.contains(&target.trim())
}

/// Masalah profil load satu langkah (pesan English, level Error).
pub fn load_step_issues(step: &HttpTestStep) -> Vec<String> {
    let mut out = Vec::new();
    if step.load.is_none() {
        for a in &step.assertions {
            if is_load_target(&a.target) {
                out.push(format!(
                    "Target '{}' needs a load profile on this step",
                    a.target
                ));
            }
        }
        return out;
    }
    if step.is_db() {
        out.push("A load profile does not apply to a database step".into());
    } else if step.mutates() {
        out.push(format!(
            "Load profiles run only on GET, HEAD and OPTIONS requests; this step uses {}",
            step.request.method.label()
        ));
    }
    if step.concurrency.is_some() {
        out.push("A step cannot have both a load profile and concurrency".into());
    }
    for a in &step.assertions {
        if !is_load_target(&a.target) {
            out.push(format!(
                "Target '{}' does not apply to a load step; use {}",
                a.target,
                LOAD_TARGETS.join(", ")
            ));
        }
    }
    out
}

/// Peringatan profil load (bukan error): target RPS yang butuh lebih dari
/// 50 request per detik per virtual user.
pub fn load_step_warnings(step: &HttpTestStep) -> Vec<String> {
    let Some(p) = step.load else {
        return Vec::new();
    };
    let p = p.clamped();
    match p.target_rps {
        Some(rps) if rps > p.vus * RPS_PER_VU_WARNING => vec![format!(
            "Target {rps} RPS with {} virtual users: each virtual user would need more than {RPS_PER_VU_WARNING} requests per second",
            p.vus
        )],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::SavedRequest;
    use crate::models::structs::HttpMethod;

    pub(crate) fn load_step(name: &str, method: HttpMethod, p: LoadProfile) -> HttpTestStep {
        HttpTestStep {
            id: name.into(),
            name: name.into(),
            request: SavedRequest {
                method,
                url: "http://127.0.0.1:1/x".into(),
                ..Default::default()
            },
            load: Some(p),
            enabled: true,
            ..Default::default()
        }
    }

    fn suite(steps: Vec<HttpTestStep>) -> HttpTestSuite {
        HttpTestSuite {
            steps,
            ..Default::default()
        }
    }

    #[test]
    fn clamps_profile() {
        let p = LoadProfile {
            duration_s: 0,
            ramp_up_s: 900,
            vus: 1000,
            target_rps: Some(0),
        }
        .clamped();
        assert_eq!(
            p,
            LoadProfile {
                duration_s: 1,
                ramp_up_s: 1,
                vus: 200,
                target_rps: Some(1),
            }
        );
        let p = LoadProfile {
            duration_s: 10,
            ramp_up_s: 50,
            vus: 5,
            target_rps: Some(99_999),
        }
        .clamped();
        assert_eq!(p.ramp_up_s, 10);
        assert_eq!(p.target_rps, Some(MAX_RPS));
        assert!(p.ramp_up_s <= p.duration_s);
    }

    #[test]
    fn load_allowed_rules() {
        let get = load_step("list", HttpMethod::GET, LoadProfile::default());
        let err = load_allowed(&suite(vec![get.clone()]), true).unwrap_err();
        assert!(err.contains("never run on a Production"), "{err}");
        assert!(load_allowed(&suite(vec![get.clone()]), false).is_ok());
        let mut off = get.clone();
        off.enabled = false;
        assert!(load_allowed(&suite(vec![off]), true).is_ok());
        let post = load_step("create order", HttpMethod::POST, LoadProfile::default());
        let err = load_allowed(&suite(vec![post]), false).unwrap_err();
        assert!(err.contains("'create order'"), "{err}");
        assert!(err.contains("GET, HEAD and OPTIONS"), "{err}");
    }
}
