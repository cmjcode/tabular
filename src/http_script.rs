//! Script request deklaratif untuk REST client: nilai yang diisi sebelum
//! kirim (`before`), nilai yang disimpan dari respons (`extract`) dan
//! pemeriksaan respons (`assertions`). Tidak ada mesin JavaScript; lihat
//! ADR 0016.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::http_tests::{AssertOp, AssertResult, Assertion, evaluate, read_target, substitute};
use crate::models::structs::{HttpClientResponse, HttpClientState};

/// Satu baris "Before send": variabel `var` diisi dari template `value`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetVar {
    pub var: String,
    /// Template (`{{$uuid}}`, `{{a}}-x`), diganti saat request dikirim.
    pub value: String,
    pub enabled: bool,
}

/// Script milik satu request tersimpan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestScript {
    /// Diisi sebelum kirim; `value` adalah template (`{{$uuid}}`, `{{a}}-x`).
    pub before: Vec<SetVar>,
    pub extract: Vec<crate::http_tests::Extract>,
    pub assertions: Vec<crate::http_tests::Assertion>,
    /// JSON script dari versi Tabular yang lebih baru yang tidak bisa dibaca
    /// versi ini. Disimpan dan dikirim balik apa adanya supaya tidak hilang;
    /// script seperti ini tidak dijalankan dan tidak bisa diedit di sini.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsupported: Option<serde_json::Value>,
}

impl RequestScript {
    /// Benar bila ketiga daftar kosong dan tidak ada script yang tak terbaca.
    pub fn is_empty(&self) -> bool {
        self.before.is_empty()
            && self.extract.is_empty()
            && self.assertions.is_empty()
            && self.unsupported.is_none()
    }

    /// Baca script dari JSON sync. Bila gagal (versi lebih baru), JSON asli
    /// disimpan di `unsupported` alih-alih dibuang.
    pub fn from_sync_value(value: &serde_json::Value) -> Self {
        if value.is_null() {
            return Self::default();
        }
        match serde_json::from_value::<Self>(value.clone()) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("[SYNC] Request script from a newer version kept unchanged: {e}");
                Self {
                    unsupported: Some(value.clone()),
                    ..Default::default()
                }
            }
        }
    }

    /// JSON untuk sync: script tak terbaca dikirim balik apa adanya.
    pub fn to_sync_value(&self) -> serde_json::Value {
        match &self.unsupported {
            Some(raw) => raw.clone(),
            None => serde_json::to_value(self).unwrap_or(serde_json::Value::Null),
        }
    }
}

/// Nilai `before` yang aktif, dievaluasi berurutan (baris kedua boleh memakai
/// baris pertama). Variabel dinamis dievaluasi sekali per baris, jadi nilai
/// yang sama dipakai di seluruh request.
pub fn run_before(script: &RequestScript, vars: &HashMap<String, String>) -> Vec<(String, String)> {
    let mut scope = vars.clone();
    let mut out: Vec<(String, String)> = Vec::new();
    for row in &script.before {
        let name = row.var.trim();
        if !row.enabled || name.is_empty() {
            continue;
        }
        let value = substitute(&row.value, &scope);
        scope.insert(name.to_string(), value.clone());
        match out.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = value,
            None => out.push((name.to_string(), value)),
        }
    }
    out
}

/// Hasil menjalankan bagian respons dari script.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScriptOutcome {
    /// Hasil extract yang ditemukan: (variabel, nilai).
    pub set: Vec<(String, String)>,
    /// Nama variabel yang nilainya tidak ditemukan di respons.
    pub missing: Vec<String>,
    pub assertions: Vec<AssertResult>,
}

impl ScriptOutcome {
    /// Jumlah assertion yang gagal (termasuk extract yang hilang).
    pub fn failed(&self) -> usize {
        self.assertions.iter().filter(|a| !a.passed).count()
    }
}

/// Jalankan extract lalu checks atas respons. Respons error tidak diproses.
/// Extract yang hilang tidak mengubah nilai lama dan dicatat sebagai check
/// gagal (bentuk sama dengan `http_tests::run_step`).
pub fn run_after(
    script: &RequestScript,
    resp: &HttpClientResponse,
    vars: &HashMap<String, String>,
) -> ScriptOutcome {
    let mut out = ScriptOutcome::default();
    if resp.error.is_some() {
        return out;
    }
    let mut scope = vars.clone();
    let mut missing_rows = Vec::new();
    for ex in &script.extract {
        let var = ex.var.trim();
        if var.is_empty() || ex.from.trim().is_empty() {
            continue;
        }
        match read_target(resp, &ex.from) {
            Some(v) => {
                scope.insert(var.to_string(), v.clone());
                match out.set.iter_mut().find(|(n, _)| n == var) {
                    Some(slot) => slot.1 = v,
                    None => out.set.push((var.to_string(), v)),
                }
            }
            None => {
                out.missing.push(var.to_string());
                missing_rows.push(ex);
            }
        }
    }
    out.assertions = script
        .assertions
        .iter()
        .filter(|a| !a.target.trim().is_empty())
        .map(|a| evaluate(resp, a, &scope))
        .collect();
    for ex in missing_rows {
        out.assertions.push(AssertResult {
            assertion: Assertion {
                target: ex.from.clone(),
                op: AssertOp::Exists,
                value: format!("(extract {{{{{}}}}})", ex.var.trim()),
            },
            passed: false,
            actual: None,
        });
    }
    out
}

/// Awalan scope variabel sesi untuk request di luar collection.
pub const LOOSE_SCOPE: &str = "loose";

/// Kunci scope variabel sesi: collection (atau request lepas per project)
/// ditambah environment aktif, supaya token dari Development tidak terkirim
/// ke Production setelah environment diganti.
pub fn scope_key(
    workspace_id: Option<&str>,
    project_id: Option<&str>,
    environment: &str,
) -> String {
    let collection = match workspace_id.map(str::trim) {
        Some(id) if !id.is_empty() => id.to_string(),
        _ => format!("{LOOSE_SCOPE}:{}", project_id.unwrap_or("").trim()),
    };
    format!("{collection}\u{1f}{environment}")
}

/// Label environment untuk [`scope_key`]: environment project dan
/// environment host API yang aktif.
pub fn env_label(project_env: Option<&str>, api_env: Option<&str>) -> String {
    format!("{}/{}", project_env.unwrap_or(""), api_env.unwrap_or(""))
}

/// Siapkan variabel tab sebelum render: environment project ditimpa nilai
/// sesi scope ini, kecuali di tab langkah suite (langkah memakai variabel
/// suite, bukan variabel sesi REST client).
pub fn prepare_state_vars(
    rv: &RuntimeVars,
    scope: &str,
    state: &mut HttpClientState,
    env: HashMap<String, String>,
) {
    let mut env_only: Vec<(String, String)> =
        env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    env_only.sort();
    state.environment_vars = env_only;
    state.session_vars = rv.vars(scope);
    state.vars_scope = scope.to_string();
    state.env_vars = if state.test_step.is_some() {
        env
    } else {
        rv.merged(scope, &env)
    };
}

/// Pindahkan permintaan dari tab ke variabel sesi, berurutan: hapus semua,
/// hapus per nama, lalu nilai baru dari script.
pub fn drain_state_vars(rv: &mut RuntimeVars, scope: &str, state: &mut HttpClientState) {
    if std::mem::take(&mut state.pending_vars_clear) {
        rv.clear(scope);
    }
    for name in std::mem::take(&mut state.pending_vars_remove) {
        rv.remove(scope, &name);
    }
    let new_vars = std::mem::take(&mut state.pending_vars);
    rv.apply(scope, &new_vars);
}

/// Variabel sesi per collection, hasil script request. Hanya di memori:
/// tidak pernah ditulis ke disk dan tidak dikirim ke AI.
#[derive(Default, Debug, Clone)]
pub struct RuntimeVars {
    by_scope: HashMap<String, HashMap<String, String>>,
}

impl RuntimeVars {
    /// Simpan nilai baru; nilai lama dengan nama sama ditimpa.
    pub fn apply(&mut self, scope: &str, updates: &[(String, String)]) {
        if updates.is_empty() {
            return;
        }
        let map = self.by_scope.entry(scope.to_string()).or_default();
        for (k, v) in updates {
            map.insert(k.clone(), v.clone());
        }
    }

    /// env project ditimpa nilai sesi (nilai terbaru menang).
    pub fn merged(&self, scope: &str, env: &HashMap<String, String>) -> HashMap<String, String> {
        let mut out = env.clone();
        if let Some(map) = self.by_scope.get(scope) {
            out.extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
        }
        out
    }

    /// Variabel sesi satu scope, urut nama.
    pub fn vars(&self, scope: &str) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = self
            .by_scope
            .get(scope)
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();
        out.sort();
        out
    }

    /// Hapus satu variabel sesi.
    pub fn remove(&mut self, scope: &str, name: &str) {
        if let Some(map) = self.by_scope.get_mut(scope) {
            map.remove(name);
        }
    }

    /// Hapus semua variabel sesi satu scope.
    pub fn clear(&mut self, scope: &str) {
        self.by_scope.remove(scope);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resp(body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status: 200,
            body: body.into(),
            ..Default::default()
        }
    }

    fn set(var: &str, value: &str, enabled: bool) -> SetVar {
        SetVar {
            var: var.into(),
            value: value.into(),
            enabled,
        }
    }

    fn extract(var: &str, from: &str) -> crate::http_tests::Extract {
        crate::http_tests::Extract {
            var: var.into(),
            from: from.into(),
        }
    }

    fn check(target: &str, op: AssertOp, value: &str) -> Assertion {
        Assertion {
            target: target.into(),
            op,
            value: value.into(),
        }
    }

    fn env() -> HashMap<String, String> {
        [
            ("base".to_string(), "http://h".to_string()),
            ("tok".to_string(), "env".to_string()),
        ]
        .into()
    }

    #[test]
    fn runtime_vars_scoped_by_collection() {
        let mut rv = RuntimeVars::default();
        rv.apply("A", &[("sess".to_string(), "1".to_string())]);
        assert!(!rv.merged("B", &env()).contains_key("sess"));
        assert_eq!(
            rv.merged("A", &env()).get("sess").map(String::as_str),
            Some("1")
        );
    }

    #[test]
    fn scope_key_separates_environment_and_project() {
        let dev = scope_key(Some("ws"), Some("p1"), "Development");
        let prod = scope_key(Some("ws"), Some("p1"), "Production");
        assert_ne!(dev, prod);
        // Token yang disimpan di Development tidak terkirim ke Production.
        let mut rv = RuntimeVars::default();
        rv.apply(&dev, &[("token".to_string(), "dev-t".to_string())]);
        assert!(!rv.merged(&prod, &HashMap::new()).contains_key("token"));
        assert!(rv.merged(&dev, &HashMap::new()).contains_key("token"));
        // Request lepas tidak berbagi variabel antar project.
        assert_ne!(
            scope_key(None, Some("p1"), "Development"),
            scope_key(Some(" "), Some("p2"), "Development")
        );
        assert!(scope_key(None, None, "").starts_with(LOOSE_SCOPE));
        assert_eq!(env_label(Some("Dev"), None), env_label(Some("Dev"), None));
        assert_ne!(
            env_label(Some("Dev"), Some("DEV")),
            env_label(Some("Dev"), Some("PROD"))
        );
    }

    #[test]
    fn drain_clears_before_applying_new_values() {
        let mut rv = RuntimeVars::default();
        rv.apply(
            "A",
            &[
                ("old".to_string(), "1".to_string()),
                ("x".to_string(), "2".to_string()),
            ],
        );
        rv.apply("B", &[("keep".to_string(), "3".to_string())]);
        let mut state = HttpClientState {
            pending_vars_clear: true,
            pending_vars: vec![("tok".to_string(), "new".to_string())],
            ..Default::default()
        };
        drain_state_vars(&mut rv, "A", &mut state);
        assert_eq!(rv.vars("A"), vec![("tok".to_string(), "new".to_string())]);
        assert_eq!(rv.vars("B").len(), 1);
        assert!(!state.pending_vars_clear && state.pending_vars.is_empty());
        // Hapus satu nama, lalu nilai baru untuk nama yang sama tetap masuk.
        state.pending_vars_remove = vec!["tok".to_string()];
        state.pending_vars = vec![("tok".to_string(), "newer".to_string())];
        drain_state_vars(&mut rv, "A", &mut state);
        assert_eq!(rv.vars("A"), vec![("tok".to_string(), "newer".to_string())]);
        assert!(state.pending_vars_remove.is_empty());
    }

    #[test]
    fn prepare_merges_session_over_env_except_test_steps() {
        let mut rv = RuntimeVars::default();
        rv.apply("A", &[("tok".to_string(), "session".to_string())]);
        let mut state = HttpClientState::default();
        prepare_state_vars(&rv, "A", &mut state, env());
        assert_eq!(
            state.env_vars.get("tok").map(String::as_str),
            Some("session")
        );
        assert_eq!(state.vars_scope, "A");
        assert_eq!(
            state.session_vars,
            vec![("tok".to_string(), "session".to_string())]
        );
        assert!(
            state
                .environment_vars
                .contains(&("tok".to_string(), "env".to_string()))
        );
        // Tab langkah suite: hanya environment, tanpa nilai sesi.
        let mut step = HttpClientState {
            test_step: Some(Default::default()),
            ..Default::default()
        };
        prepare_state_vars(&rv, "A", &mut step, env());
        assert_eq!(step.env_vars.get("tok").map(String::as_str), Some("env"));
    }

    #[test]
    fn session_value_overrides_env() {
        let mut rv = RuntimeVars::default();
        rv.apply("A", &[("tok".to_string(), "s1".to_string())]);
        rv.apply("A", &[("tok".to_string(), "s2".to_string())]);
        let m = rv.merged("A", &env());
        assert_eq!(m.get("tok").map(String::as_str), Some("s2"));
        assert_eq!(m.get("base").map(String::as_str), Some("http://h"));
    }

    #[test]
    fn clear_removes_only_scope() {
        let mut rv = RuntimeVars::default();
        rv.apply(
            "A",
            &[
                ("b".to_string(), "2".to_string()),
                ("a".to_string(), "1".to_string()),
            ],
        );
        rv.apply("B", &[("x".to_string(), "9".to_string())]);
        assert_eq!(
            rv.vars("A"),
            vec![
                ("a".to_string(), "1".to_string()),
                ("b".to_string(), "2".to_string())
            ]
        );
        rv.remove("A", "a");
        assert_eq!(rv.vars("A"), vec![("b".to_string(), "2".to_string())]);
        rv.clear("A");
        assert!(rv.vars("A").is_empty());
        assert_eq!(rv.vars("B").len(), 1);
    }

    #[test]
    fn before_var_is_stable_within_request() {
        let script = RequestScript {
            before: vec![
                set("id", "{{$uuid}}", true),
                set("ref", "order-{{id}}", true),
            ],
            ..Default::default()
        };
        let out = run_before(&script, &HashMap::new());
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, "id");
        assert_eq!(out[0].1.len(), 36);
        assert_eq!(out[1], ("ref".to_string(), format!("order-{}", out[0].1)));
    }

    #[test]
    fn disabled_before_rows_are_skipped() {
        let script = RequestScript {
            before: vec![
                set("a", "1", false),
                set("", "2", true),
                set("b", "3", true),
            ],
            ..Default::default()
        };
        assert_eq!(
            run_before(&script, &HashMap::new()),
            vec![("b".to_string(), "3".to_string())]
        );
    }

    #[test]
    fn extract_then_assert_uses_new_value() {
        let script = RequestScript {
            extract: vec![extract("tok", "json:$.token")],
            assertions: vec![
                check("json:$.n", AssertOp::Equals, "2"),
                check("body", AssertOp::Contains, "{{tok}}"),
            ],
            ..Default::default()
        };
        let out = run_after(&script, &resp(r#"{"token":"t1","n":2}"#), &HashMap::new());
        assert_eq!(out.set, vec![("tok".to_string(), "t1".to_string())]);
        assert_eq!(out.assertions.len(), 2);
        assert!(
            out.assertions.iter().all(|a| a.passed),
            "{:?}",
            out.assertions
        );
        assert_eq!(out.failed(), 0);
    }

    #[test]
    fn missing_extract_keeps_old_value_and_fails() {
        let script = RequestScript {
            extract: vec![extract("tok", "json:$.nope"), extract("", "json:$.token")],
            ..Default::default()
        };
        let vars: HashMap<String, String> = [("tok".to_string(), "old".to_string())].into();
        let out = run_after(&script, &resp(r#"{"token":"t1"}"#), &vars);
        assert!(out.set.is_empty());
        assert_eq!(out.missing, vec!["tok".to_string()]);
        assert_eq!(out.failed(), 1);
        assert_eq!(out.assertions[0].assertion.op, AssertOp::Exists);
    }

    #[test]
    fn error_response_runs_nothing() {
        let script = RequestScript {
            extract: vec![extract("tok", "json:$.token")],
            assertions: vec![check("status", AssertOp::Equals, "200")],
            ..Default::default()
        };
        let r = HttpClientResponse {
            error: Some("refused".into()),
            ..Default::default()
        };
        assert_eq!(
            run_after(&script, &r, &HashMap::new()),
            ScriptOutcome::default()
        );
    }

    #[test]
    fn script_is_empty_only_without_rows() {
        let mut s = RequestScript::default();
        assert!(s.is_empty());
        s.before.push(SetVar::default());
        assert!(!s.is_empty());
    }

    #[test]
    fn set_var_enabled_defaults_false() {
        let v: SetVar = serde_json::from_str(r#"{"var":"a"}"#).unwrap();
        assert!(!v.enabled);
    }
}
