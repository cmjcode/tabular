//! File suite portabel untuk CI: `tabular test export` menulis salinan suite
//! tanpa rahasia literal dan tanpa ketergantungan pada data dir Tabular;
//! `tabular test run --file` membacanya kembali.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::http_collection::HttpWorkspace;
use crate::http_tests::{HttpTestSuite, is_sensitive_var, with_collection_auth};

pub const PORTABLE_FORMAT: &str = "tabular-suite/1";
/// Batas ukuran file suite yang dibaca.
pub const MAX_SUITE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportReport {
    /// Variabel yang harus diisi di `.env` CI, mis. "auth_token (step 'List orders')".
    pub required_vars: Vec<String>,
    pub copied_files: Vec<PathBuf>,
}

/// Isi teks tepat satu `{{nama}}` (boleh berspasi di tepi).
fn is_single_var(text: &str) -> bool {
    let t = text.trim();
    t.strip_prefix("{{")
        .and_then(|r| r.strip_suffix("}}"))
        .is_some_and(|inner| !inner.is_empty() && !inner.contains("{{") && !inner.contains("}}"))
}

/// Pemberi nama variabel pengganti rahasia: nilai sama → variabel sama,
/// nilai beda → akhiran `_2`, `_3`.
struct Namer {
    taken: Vec<String>,
    by_value: HashMap<(String, String), String>,
}

impl Namer {
    fn name_for(&mut self, base: &str, value: &str) -> (String, bool) {
        let key = (base.to_string(), value.to_string());
        if let Some(n) = self.by_value.get(&key) {
            return (n.clone(), false);
        }
        let mut n = 1;
        let name = loop {
            let candidate = if n == 1 {
                base.to_string()
            } else {
                format!("{base}_{n}")
            };
            if !self.taken.contains(&candidate) {
                break candidate;
            }
            n += 1;
        };
        self.taken.push(name.clone());
        self.by_value.insert(key, name.clone());
        (name, true)
    }
}

/// Salinan suite yang bisa dibawa ke CI. Mengembalikan suite dan daftar
/// variabel/file yang harus disiapkan di CI.
pub fn portable_copy(
    suite: &HttpTestSuite,
    workspaces: &[HttpWorkspace],
    data_rows: Option<Vec<BTreeMap<String, String>>>,
) -> (HttpTestSuite, Vec<String>) {
    // Auth "Inherit from Parent" diterapkan sekarang: file portabel tidak punya koleksi.
    let mut out = with_collection_auth(suite, workspaces);
    out.project_id = None;
    out.quick = None;
    out.validation = None;
    if let (Some(rows), Some(data)) = (data_rows, out.data.as_mut()) {
        data.file.clear();
        data.rows = rows;
    }
    let mut required: Vec<String> = Vec::new();
    // Variabel suite yang tampak rahasia dikosongkan; CI mengisinya.
    for (k, v) in out.variables.iter_mut() {
        if is_sensitive_var(k) && !v.is_empty() && !is_single_var(v) {
            v.clear();
            required.push(format!("{k} (suite variable)"));
        }
    }
    let mut namer = Namer {
        taken: out.variables.iter().map(|(k, _)| k.clone()).collect(),
        by_value: HashMap::new(),
    };
    let mut new_vars: Vec<String> = Vec::new();
    for step in out.steps.iter_mut() {
        let step_name = step.name.clone();
        let r = &mut step.request;
        let mut fields: Vec<(&str, &mut String)> = vec![
            ("auth_token", &mut r.bearer_token),
            ("basic_password", &mut r.basic_pass),
            ("api_key", &mut r.api_key_value),
        ];
        fields.extend(r.auth.secret_fields_mut());
        for (base, field) in fields {
            if field.trim().is_empty() || is_single_var(field) {
                continue;
            }
            let (name, fresh) = namer.name_for(base, field);
            *field = format!("{{{{{name}}}}}");
            if fresh {
                new_vars.push(name.clone());
                required.push(format!("{name} (step '{step_name}')"));
            }
        }
        // Header rahasia literal (Authorization, X-Api-Key, Cookie, …).
        for (k, v, _) in r.headers.iter_mut() {
            let lower = k.to_ascii_lowercase();
            let secret = is_sensitive_var(k) || lower == "authorization" || lower == "cookie";
            if !secret || v.trim().is_empty() || v.contains("{{") {
                continue;
            }
            let base: String = lower
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            let (name, fresh) = namer.name_for(&format!("header_{base}"), v);
            *v = format!("{{{{{name}}}}}");
            if fresh {
                new_vars.push(name.clone());
                required.push(format!("{name} (step '{step_name}')"));
            }
        }
        if let Some(f) = &r.body_file {
            required.push(format!("file {} (step '{step_name}')", f.display()));
        }
        for (_, f, on) in &r.form_files {
            if *on {
                required.push(format!("file {} (step '{step_name}')", f.display()));
            }
        }
    }
    for name in new_vars {
        out.variables.push((name, String::new()));
    }
    (out, required)
}

/// Tulis file portabel: JSON rapi dengan `"format": PORTABLE_FORMAT`.
pub fn write_portable(suite: &HttpTestSuite, out: &Path) -> Result<(), String> {
    let mut value = serde_json::to_value(suite).map_err(|e| e.to_string())?;
    if let Value::Object(map) = &mut value {
        map.insert("format".into(), Value::String(PORTABLE_FORMAT.into()));
    }
    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())?;
    std::fs::write(out, text).map_err(|e| format!("cannot write {}: {e}", out.display()))
}

/// Baca file suite: hasil ekspor maupun file suite tersimpan.
pub fn load_suite_file(path: &Path) -> Result<HttpTestSuite, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > MAX_SUITE_BYTES {
        return Err(format!(
            "{} is larger than {} MB",
            path.display(),
            MAX_SUITE_BYTES / (1024 * 1024)
        ));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut value: Value = serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(&text))
        .map_err(|e| format!("{} is not a suite file: {e}", path.display()))?;
    if let Value::Object(map) = &mut value
        && let Some(format) = map.remove("format")
    {
        let f = format.as_str().unwrap_or_default();
        if f != PORTABLE_FORMAT {
            return Err(format!(
                "{} has suite format \"{f}\"; this version of Tabular reads \"{PORTABLE_FORMAT}\"",
                path.display()
            ));
        }
    }
    let mut suite: HttpTestSuite = serde_json::from_value(value)
        .map_err(|e| format!("{} is not a suite file: {e}", path.display()))?;
    suite.ensure_ids();
    Ok(suite)
}

/// Ekspor lengkap: salinan portabel, salin file kontrak ke samping output,
/// tulis file. Data set dari file dibaca di sini (baris menjadi inline).
pub fn export_suite(
    suite: &HttpTestSuite,
    workspaces: &[HttpWorkspace],
    out: &Path,
) -> Result<ExportReport, String> {
    let rows = match &suite.data {
        Some(d) if !d.file.trim().is_empty() => Some(
            crate::http_test_data::load_rows(d, None)
                .map_err(|e| format!("cannot read the data set: {e}"))?,
        ),
        _ => None,
    };
    let (mut copy, required_vars) = portable_copy(suite, workspaces, rows);
    let mut copied_files = Vec::new();
    if let Some(c) = copy.contract.as_mut() {
        let src = crate::http_test_contract::spec_path(c, None)?;
        let name = src
            .file_name()
            .ok_or_else(|| format!("the OpenAPI path {} has no file name", src.display()))?
            .to_os_string();
        let dest = out.parent().unwrap_or(Path::new(".")).join(&name);
        // Menyalin file ke dirinya sendiri mengosongkannya: bandingkan path kanonik.
        let same = match (std::fs::canonicalize(&dest), std::fs::canonicalize(&src)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same {
            std::fs::copy(&src, &dest)
                .map_err(|e| format!("cannot copy the OpenAPI contract {}: {e}", src.display()))?;
        }
        c.spec_path = name.to_string_lossy().into_owned();
        copied_files.push(dest);
    }
    write_portable(&copy, out)?;
    Ok(ExportReport {
        required_vars,
        copied_files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::{HttpWorkspace, ParentAuth, SavedRequest};
    use crate::http_tests::HttpTestStep;
    use crate::models::structs::HttpAuthType;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tabular-portable-{tag}-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn step(name: &str, auth_type: HttpAuthType, token: &str) -> HttpTestStep {
        HttpTestStep {
            id: name.to_lowercase().replace(' ', "_"),
            name: name.into(),
            request: SavedRequest {
                workspace_id: "ws".into(),
                url: "{{base}}/orders".into(),
                auth_type,
                bearer_token: token.into(),
                ..Default::default()
            },
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn export_replaces_literal_secrets() {
        let suite = HttpTestSuite {
            id: "s".into(),
            name: "Orders".into(),
            project_id: Some("p1".into()),
            variables: vec![
                ("base".into(), "http://h".into()),
                ("api_secret".into(), "xyz".into()),
            ],
            steps: vec![
                step("List orders", HttpAuthType::BearerToken, "eyJ.literal"),
                step("Again", HttpAuthType::BearerToken, "eyJ.literal"),
                step("Other", HttpAuthType::BearerToken, "eyJ.other"),
                step("Var", HttpAuthType::BearerToken, "{{token}}"),
            ],
            ..Default::default()
        };
        let (copy, required) = portable_copy(&suite, &[], None);
        let json = serde_json::to_string(&copy).unwrap();
        assert!(!json.contains("eyJ.literal"), "{json}");
        assert!(!json.contains("eyJ.other"), "{json}");
        assert!(!json.contains("xyz"), "{json}");
        assert!(json.contains("{{auth_token}}"), "{json}");
        assert_eq!(copy.steps[1].request.bearer_token, "{{auth_token}}");
        assert_eq!(copy.steps[2].request.bearer_token, "{{auth_token_2}}");
        assert_eq!(copy.steps[3].request.bearer_token, "{{token}}");
        assert!(copy.project_id.is_none());
        assert!(
            required
                .iter()
                .any(|r| r == "auth_token (step 'List orders')"),
            "{required:?}"
        );
        assert!(
            required.iter().any(|r| r.starts_with("api_secret")),
            "{required:?}"
        );
        assert!(
            copy.variables
                .iter()
                .any(|(k, v)| k == "auth_token" && v.is_empty())
        );
    }

    #[test]
    fn export_resolves_inherited_auth() {
        let ws = HttpWorkspace {
            id: "ws".into(),
            auth: Some(ParentAuth {
                auth_type: HttpAuthType::BearerToken,
                bearer_token: "T0ken-literal".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let suite = HttpTestSuite {
            steps: vec![step("List", HttpAuthType::InheritParent, "")],
            ..Default::default()
        };
        let (copy, required) = portable_copy(&suite, &[ws], None);
        assert_eq!(copy.steps[0].request.auth_type, HttpAuthType::BearerToken);
        assert_eq!(copy.steps[0].request.bearer_token, "{{auth_token}}");
        assert!(!crate::http_tests::suite_needs_collection_auth(&copy));
        assert_eq!(required.len(), 1, "{required:?}");
    }

    #[test]
    fn load_accepts_exported_and_stored_files() {
        let dir = temp_dir("load");
        let suite = HttpTestSuite {
            id: "s1".into(),
            name: "Orders".into(),
            steps: vec![step("List", HttpAuthType::NoAuth, "")],
            ..Default::default()
        };
        let exported = dir.join("orders.suite.json");
        write_portable(&suite, &exported).unwrap();
        let text = std::fs::read_to_string(&exported).unwrap();
        assert!(text.contains(PORTABLE_FORMAT), "{text}");
        let back = load_suite_file(&exported).unwrap();
        assert_eq!(back.name, "Orders");
        assert_eq!(back.steps.len(), 1);
        // File suite tersimpan (tanpa "format").
        let stored = dir.join("stored.json");
        std::fs::write(&stored, serde_json::to_string(&suite).unwrap()).unwrap();
        assert_eq!(load_suite_file(&stored).unwrap().id, "s1");
        // Versi format lain ditolak dengan menyebut versinya.
        let future = dir.join("future.json");
        std::fs::write(
            &future,
            r#"{"format":"tabular-suite/9","name":"x","steps":[]}"#,
        )
        .unwrap();
        let err = load_suite_file(&future).unwrap_err();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("tabular-suite/9"), "{err}");
    }
}
