//! Business flow: alur bisnis (perjalanan pengguna lintas beberapa endpoint
//! HTTP) yang diusulkan AI dari repository git sebuah project, dipakai oleh
//! Quick test pada Integration Testing.
//!
//! Headless. Penyimpanan: `{app_data}/business_flows/<project_id>.json`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::http_collection::SavedRequest;
use crate::http_tests::FolderCatalog;

// ─── Model ──────────────────────────────────────────────────────────────────

/// Satu langkah alur: request yang dipanggil.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowRequest {
    pub request_id: String,
    pub method: String,
    pub path: String,
    #[serde(default)]
    pub purpose: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessFlow {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub why: String,
    pub steps: Vec<FlowRequest>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowServer {
    pub folder_id: String,
    pub base_url: String,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowLogin {
    pub request_id: String,
    #[serde(default)]
    pub user_hint: String,
    #[serde(default)]
    pub evidence: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BusinessFlowSet {
    pub project_id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub servers: Vec<FlowServer>,
    #[serde(default)]
    pub login: Option<FlowLogin>,
    #[serde(default)]
    pub flows: Vec<BusinessFlow>,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub repo_key: Option<String>,
    /// RFC 3339.
    #[serde(default)]
    pub generated_at: String,
    #[serde(default)]
    pub backend: String,
    /// AI hanya melihat cuplikan repository.
    #[serde(default)]
    pub partial: bool,
    /// K17: detik Unix, dinaikkan tiap set disimpan dari "Use this…";
    /// dasar penggabungan sync.
    #[serde(default)]
    pub updated_at: i64,
}

// ─── Resolusi langkah ───────────────────────────────────────────────────────

/// K15: request lokal untuk satu langkah. Id yang sama didahulukan, lalu
/// kunci rute (`method` + path) yang sama.
pub fn resolve_step<'a>(
    step: &FlowRequest,
    catalogs: &'a [FolderCatalog],
) -> Option<(&'a FolderCatalog, &'a SavedRequest)> {
    if !step.request_id.is_empty() {
        for cat in catalogs {
            if let Some(req) = cat.requests.iter().find(|r| r.id == step.request_id) {
                return Some((cat, req));
            }
        }
    }
    // Tanpa method/path, kunci rute tidak bermakna: jangan menebak.
    if step.method.trim().is_empty() || step.path.trim().is_empty() {
        return None;
    }
    let key = crate::repo_endpoints::route_key(&step.method, &step.path);
    for cat in catalogs {
        if let Some(req) = cat
            .requests
            .iter()
            .find(|r| crate::repo_endpoints::saved_request_key(r) == key)
        {
            return Some((cat, req));
        }
    }
    None
}

/// Jumlah langkah alur yang ter-resolve di komputer ini.
pub fn resolved_count(flow: &BusinessFlow, catalogs: &[FolderCatalog]) -> usize {
    flow.steps
        .iter()
        .filter(|s| resolve_step(s, catalogs).is_some())
        .count()
}

// ─── Id alur ────────────────────────────────────────────────────────────────

/// Nomor dari id berbentuk `bf_<n>`.
fn flow_number(id: &str) -> Option<u64> {
    id.strip_prefix("bf_")?.parse().ok()
}

/// Bentuk pembanding judul alur/group: huruf kecil, spasi dirapikan (satu
/// spasi di antara kata, tanpa spasi di tepi). Satu-satunya tempat aturan ini.
pub fn norm_title(t: &str) -> String {
    t.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

impl BusinessFlowSet {
    /// Beri id `bf_1`, `bf_2`, … pada alur yang idnya kosong, tanpa bentrok.
    pub fn assign_ids(&mut self) {
        let mut used: HashSet<String> = self
            .flows
            .iter()
            .filter(|f| !f.id.is_empty())
            .map(|f| f.id.clone())
            .collect();
        let mut next = 1u64;
        for f in &mut self.flows {
            if !f.id.is_empty() {
                continue;
            }
            while used.contains(&format!("bf_{next}")) {
                next += 1;
            }
            f.id = format!("bf_{next}");
            used.insert(f.id.clone());
        }
    }

    /// K11: alur dengan judul sama (trim, case-insensitive) dengan alur di
    /// `previous` mewarisi id-nya; sisanya mendapat id di atas nomor terbesar
    /// yang pernah ada di `previous` maupun `self`. Judul kembar dalam `self`
    /// diberi akhiran " (2)", " (3)".
    pub fn inherit_ids(&mut self, previous: &BusinessFlowSet) {
        // Judul kembar diberi akhiran agar tiap alur punya judul unik.
        let mut seen: HashSet<String> = HashSet::new();
        for f in &mut self.flows {
            let base = f.title.trim().to_string();
            let mut candidate = base.clone();
            let mut n = 2;
            while seen.contains(&norm_title(&candidate)) {
                candidate = format!("{base} ({n})");
                n += 1;
            }
            if candidate != base {
                f.title = candidate.clone();
            }
            seen.insert(norm_title(&candidate));
        }

        let mut max = previous
            .flows
            .iter()
            .chain(self.flows.iter())
            .filter_map(|f| flow_number(&f.id))
            .max()
            .unwrap_or(0);
        let mut taken: HashSet<String> = HashSet::new();
        for f in &mut self.flows {
            let inherited = previous
                .flows
                .iter()
                .find(|p| norm_title(&p.title) == norm_title(&f.title))
                .map(|p| p.id.clone())
                .filter(|id| !taken.contains(id));
            f.id = match inherited {
                Some(id) => id,
                None => {
                    max += 1;
                    format!("bf_{max}")
                }
            };
            taken.insert(f.id.clone());
        }
    }

    pub fn flow(&self, id: &str) -> Option<&BusinessFlow> {
        self.flows.iter().find(|f| f.id == id)
    }
}

// ─── Penyimpanan ────────────────────────────────────────────────────────────

pub fn flows_dir() -> PathBuf {
    crate::directory::get_app_data_dir().join("business_flows")
}

fn safe_id(id: &str) -> String {
    id.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

pub fn load_set(project_id: &str) -> BusinessFlowSet {
    load_set_in(&flows_dir(), project_id)
}

pub fn load_set_in(dir: &Path, project_id: &str) -> BusinessFlowSet {
    let path = dir.join(format!("{}.json", safe_id(project_id)));
    let mut set = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<BusinessFlowSet>(&bytes).unwrap_or_else(|e| {
            log::warn!("[BUSINESS_FLOWS] cannot read {}: {e}", path.display());
            BusinessFlowSet::default()
        }),
        Err(_) => BusinessFlowSet::default(),
    };
    set.project_id = project_id.to_string();
    set
}

pub fn save_set(set: &BusinessFlowSet) -> Result<(), String> {
    save_set_in(&flows_dir(), set)
}

pub fn save_set_in(dir: &Path, set: &BusinessFlowSet) -> Result<(), String> {
    if set.project_id.trim().is_empty() {
        return Err("Business flows need a project".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("Could not save business flows: {e}"))?;
    let path = dir.join(format!("{}.json", safe_id(&set.project_id)));
    let json = serde_json::to_string_pretty(set).map_err(|e| e.to_string())?;
    crate::directory::write_file_atomically(&path, json.as_bytes())
        .map_err(|e| format!("Could not save business flows: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::HttpMethod;

    fn flow(id: &str, title: &str) -> BusinessFlow {
        BusinessFlow {
            id: id.into(),
            title: title.into(),
            ..Default::default()
        }
    }

    fn set_of(flows: Vec<BusinessFlow>) -> BusinessFlowSet {
        BusinessFlowSet {
            project_id: "p1".into(),
            flows,
            ..Default::default()
        }
    }

    fn catalog(requests: Vec<SavedRequest>) -> FolderCatalog {
        FolderCatalog {
            folder_id: "f1".into(),
            folder_name: "Shop".into(),
            base_var: "base_url_shop".into(),
            base_url: "http://x".into(),
            requests,
        }
    }

    fn req(id: &str, method: HttpMethod, url: &str) -> SavedRequest {
        SavedRequest {
            id: id.into(),
            method,
            url: url.into(),
            ..Default::default()
        }
    }

    fn tmp() -> std::path::PathBuf {
        // Jam macOS berpresisi mikrodetik: tanpa nomor urut, dua tes paralel
        // bisa mendapat folder yang sama lalu saling menghapus.
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let d = std::env::temp_dir().join(format!(
            "tabular_bf_{}_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = tmp();
        let mut set = set_of(vec![flow("bf_1", "A"), flow("bf_2", "B")]);
        set.flows[0].steps.push(FlowRequest {
            request_id: "r1".into(),
            method: "GET".into(),
            path: "/a".into(),
            purpose: "p".into(),
        });
        set.updated_at = 42;
        save_set_in(&dir, &set).unwrap();
        assert_eq!(load_set_in(&dir, "p1"), set);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_missing_file_is_empty() {
        let dir = tmp();
        let set = load_set_in(&dir, "nope");
        assert_eq!(set.project_id, "nope");
        assert!(set.flows.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_tolerates_corrupt_file() {
        let dir = tmp();
        std::fs::write(dir.join("p1.json"), "{not json").unwrap();
        let set = load_set_in(&dir, "p1");
        assert_eq!(set.project_id, "p1");
        assert!(set.flows.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_requires_project_id() {
        let dir = tmp();
        let err = save_set_in(&dir, &BusinessFlowSet::default()).unwrap_err();
        assert!(err.contains("project"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn assign_ids_fills_only_empty() {
        let mut set = set_of(vec![flow("", "a"), flow("bf_7", "b"), flow("", "c")]);
        set.assign_ids();
        let ids: Vec<&str> = set.flows.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["bf_1", "bf_7", "bf_2"]);
    }

    #[test]
    fn inherit_ids_keeps_id_for_same_title() {
        let prev = set_of(vec![
            flow("bf_1", "Create a vendor"),
            flow("bf_3", "Approve a PO"),
        ]);
        let mut new = set_of(vec![
            flow("", "approve a po "),
            flow("", "Create a vendor"),
            flow("", "Cancel a PO"),
        ]);
        new.inherit_ids(&prev);
        let ids: Vec<&str> = new.flows.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["bf_3", "bf_1", "bf_4"]);
    }

    #[test]
    fn inherit_ids_suffixes_duplicate_titles() {
        let mut new = set_of(vec![flow("", "Pay"), flow("", "Pay"), flow("", "Pay")]);
        new.inherit_ids(&BusinessFlowSet::default());
        let titles: Vec<&str> = new.flows.iter().map(|f| f.title.as_str()).collect();
        assert_eq!(titles, ["Pay", "Pay (2)", "Pay (3)"]);
        let ids: Vec<&str> = new.flows.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["bf_1", "bf_2", "bf_3"]);
    }

    #[test]
    fn file_name_is_sanitised() {
        let dir = tmp();
        let mut set = set_of(vec![]);
        set.project_id = "a/b c".into();
        save_set_in(&dir, &set).unwrap();
        assert!(dir.join("a_b_c.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn step(id: &str, method: &str, path: &str) -> FlowRequest {
        FlowRequest {
            request_id: id.into(),
            method: method.into(),
            path: path.into(),
            purpose: String::new(),
        }
    }

    #[test]
    fn resolve_step_prefers_same_id() {
        let cats = vec![catalog(vec![
            req("r0", HttpMethod::GET, "http://x/other"),
            req("r1", HttpMethod::GET, "http://x/things"),
        ])];
        let (_, r) = resolve_step(&step("r1", "POST", "/other"), &cats).unwrap();
        assert_eq!(r.id, "r1");
    }

    #[test]
    fn resolve_step_falls_back_to_route() {
        let cats = vec![catalog(vec![req(
            "srv_9",
            HttpMethod::POST,
            "http://x/vendors",
        )])];
        let s = step("local_123", "POST", "/vendors");
        let (c, r) = resolve_step(&s, &cats).unwrap();
        assert_eq!(r.id, "srv_9");
        assert_eq!(c.folder_id, "f1");
        let flow = BusinessFlow {
            steps: vec![s, step("x", "GET", "/none")],
            ..Default::default()
        };
        assert_eq!(resolved_count(&flow, &cats), 1);
    }

    #[test]
    fn resolve_step_none_when_missing() {
        let cats = vec![catalog(vec![req("a", HttpMethod::GET, "http://x/a")])];
        assert!(resolve_step(&step("zz", "DELETE", "/gone"), &cats).is_none());
    }

    #[test]
    fn resolve_step_none_when_method_or_path_empty() {
        let cats = vec![catalog(vec![req("a", HttpMethod::GET, "http://x/a")])];
        assert!(resolve_step(&step("zz", "", "/a"), &cats).is_none());
        assert!(resolve_step(&step("zz", "GET", " "), &cats).is_none());
    }

    #[test]
    fn old_set_without_updated_at_loads() {
        let dir = tmp();
        std::fs::write(
            dir.join("p1.json"),
            r#"{"project_id":"p1","flows":[{"id":"bf_1","title":"A","steps":[]}]}"#,
        )
        .unwrap();
        let set = load_set_in(&dir, "p1");
        assert_eq!(set.updated_at, 0);
        assert_eq!(set.flows.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
