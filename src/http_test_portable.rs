//! File suite portabel untuk CI: `tabular test export` menulis salinan suite
//! tanpa rahasia literal dan tanpa ketergantungan pada data dir Tabular;
//! `tabular test run --file` membacanya kembali.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::http_client_widgets::is_sensitive_key;
use crate::http_collection::HttpWorkspace;
use crate::http_tests::{HttpTestSuite, is_sensitive_var, with_collection_auth};

pub const PORTABLE_FORMAT: &str = "tabular-suite/1";
/// Batas ukuran file suite yang dibaca.
pub const MAX_SUITE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExportReport {
    /// Variabel yang harus diisi di `.env` CI, mis. "auth_token (step 'List orders')".
    pub required_vars: Vec<String>,
    /// Variabel suite yang tetap berisi nilai seperti ditulis (hanya nama).
    pub kept_literal: Vec<String>,
    /// Catatan lain untuk pengguna (baris data inline, kolom yang tampak rahasia).
    pub notes: Vec<String>,
    pub copied_files: Vec<PathBuf>,
}

/// Isi teks tepat satu `{{nama}}` (boleh berspasi di tepi).
fn is_single_var(text: &str) -> bool {
    let t = text.trim();
    t.strip_prefix("{{")
        .and_then(|r| r.strip_suffix("}}"))
        .is_some_and(|inner| !inner.is_empty() && !inner.contains("{{") && !inner.contains("}}"))
}

/// Nama variabel suite yang nilainya dianggap rahasia saat ekspor. Lebih lebar
/// dari [`is_sensitive_var`]: file ekspor masuk git, salah kosongkan lebih
/// murah daripada membocorkan.
pub fn export_sensitive_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    is_sensitive_var(name)
        || [
            "pass",
            "pwd",
            "auth",
            "jwt",
            "bearer",
            "key",
            "credential",
            "signature",
        ]
        .iter()
        .any(|p| lower.contains(p))
}

/// Nama variabel aman dari teks bebas: huruf kecil, selain alfanumerik → `_`.
fn var_base(prefix: &str, name: &str) -> String {
    let clean: String = name
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{prefix}_{}", clean.trim_matches('_'))
}

/// Pemberi nama variabel pengganti rahasia: nilai sama → variabel sama,
/// nilai beda → akhiran `_2`, `_3`.
struct Namer {
    taken: Vec<String>,
    by_value: HashMap<(String, String), String>,
    new_vars: Vec<String>,
    required: Vec<String>,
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

    /// Ganti `field` dengan `{{var}}` bila berisi literal; catat variabel baru.
    fn replace(&mut self, base: &str, field: &mut String, step_name: &str) {
        if field.trim().is_empty() || field.contains("{{") {
            return;
        }
        let (name, fresh) = self.name_for(base, field);
        *field = format!("{{{{{name}}}}}");
        if fresh {
            self.new_vars.push(name.clone());
            self.required.push(format!("{name} (step '{step_name}')"));
        }
    }
}

/// Rahasia di URL: `user:pass@` dan nilai query bernama rahasia menjadi
/// variabel. Pemisahan sama dengan `http_ai::redact_url`.
fn replace_url_secrets(url: &mut String, namer: &mut Namer, step_name: &str) {
    let (head, fragment) = match url.find('#') {
        Some(i) => (url[..i].to_string(), url[i..].to_string()),
        None => (url.clone(), String::new()),
    };
    let (mut base, query) = match head.split_once('?') {
        Some((b, q)) => (b.to_string(), Some(q.to_string())),
        None => (head, None),
    };
    if let Some(pos) = base.find("://") {
        let start = pos + 3;
        let end = base[start..].find('/').map_or(base.len(), |i| start + i);
        if let Some(at) = base[start..end].rfind('@') {
            let mut userinfo = base[start..start + at].to_string();
            namer.replace("url_userinfo", &mut userinfo, step_name);
            base.replace_range(start..start + at, &userinfo);
        }
    }
    let query = query.map(|q| {
        q.split('&')
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) if is_sensitive_key(k) || is_sensitive_var(k) => {
                    let mut v = v.to_string();
                    namer.replace(&var_base("query", k), &mut v, step_name);
                    format!("{k}={v}")
                }
                _ => pair.to_string(),
            })
            .collect::<Vec<_>>()
            .join("&")
    });
    let mut out = base;
    if let Some(q) = query {
        out.push('?');
        out.push_str(&q);
    }
    out.push_str(&fragment);
    *url = out;
}

/// Kunci tingkat atas body JSON yang bernama rahasia menjadi variabel. Body
/// yang bukan objek JSON valid (mis. berisi `{{n}}` tanpa kutip) dibiarkan.
fn replace_body_secrets(body: &mut String, namer: &mut Namer, step_name: &str) {
    let Ok(Value::Object(mut map)) = serde_json::from_str::<Value>(body) else {
        return;
    };
    let mut changed = false;
    for (k, v) in map.iter_mut() {
        if !is_sensitive_key(k) {
            continue;
        }
        let mut text = match v {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => continue,
        };
        let before = text.clone();
        namer.replace(&var_base("body", k), &mut text, step_name);
        if text != before {
            *v = Value::String(text);
            changed = true;
        }
    }
    if changed && let Ok(t) = serde_json::to_string_pretty(&Value::Object(map)) {
        *body = t;
    }
}

/// Salinan suite yang bisa dibawa ke CI, beserta variabel yang harus
/// disiapkan di CI dan catatan untuk pengguna.
pub fn portable_copy(
    suite: &HttpTestSuite,
    workspaces: &[HttpWorkspace],
) -> (HttpTestSuite, ExportReport) {
    // Auth "Inherit from Parent" diterapkan sekarang: file portabel tidak punya koleksi.
    let mut out = with_collection_auth(suite, workspaces);
    out.project_id = None;
    out.quick = None;
    out.validation = None;
    let mut report = ExportReport::default();
    // Variabel suite yang tampak rahasia dikosongkan; CI mengisinya.
    for (k, v) in out.variables.iter_mut() {
        if v.is_empty() || is_single_var(v) {
            continue;
        }
        if export_sensitive_name(k) {
            v.clear();
            report.required_vars.push(format!("{k} (suite variable)"));
        } else {
            report.kept_literal.push(k.clone());
        }
    }
    let mut namer = Namer {
        taken: out.variables.iter().map(|(k, _)| k.clone()).collect(),
        by_value: HashMap::new(),
        new_vars: Vec::new(),
        required: Vec::new(),
    };
    for step in out.steps.iter_mut() {
        let step_name = step.name.clone();
        let r = &mut step.request;
        // Skrip request diabaikan runner suite; jangan ikut ke file.
        r.script = Default::default();
        // Contoh respons tersimpan berisi body mentah: tidak pernah diekspor.
        r.examples.clear();
        for (base, field) in [
            ("auth_token", &mut r.bearer_token),
            ("basic_password", &mut r.basic_pass),
            ("api_key", &mut r.api_key_value),
            ("aws_access_key", &mut r.auth.aws_access_key),
            ("oauth1_token", &mut r.auth.oauth1_token),
            ("oauth2_client_id", &mut r.auth.oauth2_client_id),
            ("jwt_payload", &mut r.auth.jwt_payload),
        ] {
            namer.replace(base, field, &step_name);
        }
        for (base, field) in r.auth.secret_fields_mut() {
            namer.replace(base, field, &step_name);
        }
        // Header, param, dan baris form bernama rahasia.
        for (prefix, rows) in [
            ("header", &mut r.headers),
            ("param", &mut r.params),
            ("form", &mut r.form_data),
        ] {
            for (k, v, _) in rows.iter_mut() {
                if is_sensitive_key(k) || is_sensitive_var(k) {
                    namer.replace(&var_base(prefix, k), v, &step_name);
                }
            }
        }
        replace_url_secrets(&mut r.url, &mut namer, &step_name);
        replace_body_secrets(&mut r.body_text, &mut namer, &step_name);
        if let Some(f) = &r.body_file {
            namer
                .required
                .push(format!("file {} (step '{step_name}')", f.display()));
        }
        for (_, f, on) in &r.form_files {
            if *on {
                namer
                    .required
                    .push(format!("file {} (step '{step_name}')", f.display()));
            }
        }
    }
    for name in std::mem::take(&mut namer.new_vars) {
        out.variables.push((name, String::new()));
    }
    report.required_vars.extend(namer.required);
    if let Some(data) = &out.data
        && data.file.trim().is_empty()
        && !data.rows.is_empty()
    {
        let columns = crate::http_test_data::columns(&data.rows);
        report.notes.push(format!(
            "{} data rows inlined; columns: {}",
            data.rows.len(),
            columns.join(", ")
        ));
        let secret: Vec<&String> = columns
            .iter()
            .filter(|c| export_sensitive_name(c))
            .collect();
        if !secret.is_empty() {
            report.notes.push(format!(
                "warning: the inline data rows have secret-looking columns ({}); their values are in the file",
                secret.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
    }
    (out, report)
}

/// Salin `src` ke folder `dir` dengan nama yang sama. File lain yang sudah ada
/// di tujuan tidak pernah ditimpa; isi identik dianggap sudah tersalin.
fn copy_next_to(src: &Path, dir: &Path, what: &str) -> Result<(PathBuf, String), String> {
    let name = src
        .file_name()
        .ok_or_else(|| format!("the {what} path {} has no file name", src.display()))?
        .to_string_lossy()
        .into_owned();
    let dest = dir.join(&name);
    // Menyalin file ke dirinya sendiri mengosongkannya: bandingkan path kanonik.
    let same = match (std::fs::canonicalize(&dest), std::fs::canonicalize(src)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same && dest.exists() {
        let identical = match (std::fs::read(&dest), std::fs::read(src)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !identical {
            return Err(format!(
                "{} already exists and differs from the {what} {}; move it away or export to another folder",
                dest.display(),
                src.display()
            ));
        }
    } else if !same {
        std::fs::copy(src, &dest)
            .map_err(|e| format!("cannot copy the {what} {}: {e}", src.display()))?;
    }
    Ok((dest, name))
}

/// Batas ukuran file env yang dibaca.
pub const MAX_ENV_BYTES: u64 = 1024 * 1024;

/// Parser `.env` ketat untuk run portabel: `NAME=value`, komentar `#`,
/// awalan `export`, kutip tunggal/ganda tanpa ekspansi (`$X` tetap teks),
/// CRLF. Pesan galat menyebut nomor baris dan file, tidak pernah isinya.
pub fn parse_env(text: &str, file: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (n, raw) in text.split('\n').enumerate() {
        let bad = || format!("line {} of {file} is not valid NAME=value", n + 1);
        let line = raw.strip_suffix('\r').unwrap_or(raw).trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map_or(line, str::trim_start);
        let (name, rest) = line.split_once('=').ok_or_else(bad)?;
        let name = name.trim();
        let valid_name = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid_name {
            return Err(bad());
        }
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => {
                let body = &rest[1..];
                let end = body.find(q).ok_or_else(bad)?;
                let after = body[end + 1..].trim();
                if !(after.is_empty() || after.starts_with('#')) {
                    return Err(bad());
                }
                body[..end].to_string()
            }
            _ => {
                // Komentar inline hanya setelah spasi: `a#b` tetap nilai.
                let v = match rest.find(" #") {
                    Some(i) => &rest[..i],
                    None => rest,
                };
                v.trim_end().to_string()
            }
        };
        out.push((name.to_string(), value));
    }
    Ok(out)
}

/// Baca file env (maksimal [`MAX_ENV_BYTES`]).
pub fn load_env_file(path: &Path) -> Result<Vec<(String, String)>, String> {
    let label = path.display().to_string();
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {label}: {e}"))?;
    if meta.len() > MAX_ENV_BYTES {
        return Err(format!("{label} is larger than 1 MB"));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {label}: {e}"))?;
    parse_env(&text, &label)
}

/// Variabel awal run portabel. Urutan menang: baris perintah (`--var`) >
/// file env > nilai di file suite. `env` sudah berisi `--var` di atas file env.
pub fn portable_vars(
    suite: &HttpTestSuite,
    env: &HashMap<String, String>,
) -> HashMap<String, String> {
    let mut vars = crate::http_tests::initial_vars_with(suite, env);
    for (k, v) in env {
        vars.insert(k.clone(), v.clone());
    }
    vars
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

/// Ekspor lengkap: salinan portabel, salin file kontrak dan data set ke
/// samping output (dirujuk dengan nama file), tulis file.
pub fn export_suite(
    suite: &HttpTestSuite,
    workspaces: &[HttpWorkspace],
    out: &Path,
) -> Result<ExportReport, String> {
    let (mut copy, mut report) = portable_copy(suite, workspaces);
    let dir = match out.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    if let Some(c) = copy.contract.as_mut() {
        let src = crate::http_test_contract::spec_path(c, None)?;
        let (dest, name) = copy_next_to(&src, &dir, "OpenAPI contract")?;
        c.spec_path = name;
        report.copied_files.push(dest);
    }
    if let Some(d) = copy.data.as_mut()
        && !d.file.trim().is_empty()
    {
        let src = Path::new(d.file.trim());
        if !src.is_absolute() {
            return Err("use an absolute path for the data set file".into());
        }
        // Data set tetap file terpisah supaya bisa di-git-ignore.
        let (dest, name) = copy_next_to(src, &dir, "data set")?;
        d.file = name;
        d.rows.clear();
        report.copied_files.push(dest);
    }
    write_portable(&copy, out)?;
    Ok(report)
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
    fn export_drops_saved_examples() {
        let mut s = step("List", HttpAuthType::NoAuth, "");
        s.request.examples = vec![crate::http_collection::SavedExample {
            id: "ex1".into(),
            name: "200 OK".into(),
            status: 200,
            body: "{\"card\":\"4111-RAW-BODY\"}".into(),
            ..Default::default()
        }];
        let suite = HttpTestSuite {
            id: "s".into(),
            name: "Orders".into(),
            steps: vec![s],
            ..Default::default()
        };
        let (copy, _) = portable_copy(&suite, &[]);
        assert!(copy.steps[0].request.examples.is_empty());
        let json = serde_json::to_string(&copy).unwrap();
        assert!(!json.contains("4111-RAW-BODY"), "{json}");
    }

    #[test]
    fn export_replaces_literal_secrets() {
        let mut leaky = step("Leaky", HttpAuthType::NoAuth, "");
        {
            let r = &mut leaky.request;
            r.url = "https://bob:hunter2@api.x.io/v1/orders?api_key=QK-123&page=2".into();
            r.params = vec![("access_token".into(), "PT-456".into(), true)];
            r.form_data = vec![
                ("password".into(), "FormPw!".into(), true),
                ("name".into(), "plain".into(), true),
            ];
            r.headers = vec![("Authorization".into(), "Bearer HDR-789".into(), true)];
            r.body_text = r#"{"secret": "BodySecret", "qty": 2}"#.into();
            r.auth.aws_access_key = "AKIAEXAMPLE".into();
            r.auth.oauth1_token = "O1-token".into();
            r.auth.oauth2_client_id = "client-xyz".into();
            r.auth.jwt_payload = r#"{"sub":"jwt-subject"}"#.into();
            r.script.before.push(Default::default());
        }
        let suite = HttpTestSuite {
            id: "s".into(),
            name: "Orders".into(),
            project_id: Some("p1".into()),
            variables: vec![
                ("base".into(), "http://h".into()),
                ("api_secret".into(), "xyz".into()),
                ("db_pwd".into(), "pwd-value".into()),
                ("signing_key".into(), "sk-value".into()),
                ("empty".into(), String::new()),
            ],
            steps: vec![
                step("List orders", HttpAuthType::BearerToken, "eyJ.literal"),
                step("Again", HttpAuthType::BearerToken, "eyJ.literal"),
                step("Other", HttpAuthType::BearerToken, "eyJ.other"),
                step("Var", HttpAuthType::BearerToken, "{{token}}"),
                leaky,
            ],
            ..Default::default()
        };
        let (copy, report) = portable_copy(&suite, &[]);
        let json = serde_json::to_string(&copy).unwrap();
        for secret in [
            "eyJ.literal",
            "eyJ.other",
            "xyz",
            "pwd-value",
            "sk-value",
            "hunter2",
            "QK-123",
            "PT-456",
            "FormPw!",
            "HDR-789",
            "BodySecret",
            "AKIAEXAMPLE",
            "O1-token",
            "client-xyz",
            "jwt-subject",
        ] {
            assert!(!json.contains(secret), "{secret} leaked: {json}");
        }
        assert!(json.contains("{{auth_token}}"), "{json}");
        assert!(json.contains("page=2"), "{json}");
        assert!(json.contains("plain"), "{json}");
        assert_eq!(copy.steps[1].request.bearer_token, "{{auth_token}}");
        assert_eq!(copy.steps[2].request.bearer_token, "{{auth_token_2}}");
        assert_eq!(copy.steps[3].request.bearer_token, "{{token}}");
        let r = &copy.steps[4].request;
        assert!(r.script.is_empty());
        assert_eq!(
            r.url,
            "https://{{url_userinfo}}@api.x.io/v1/orders?api_key={{query_api_key}}&page=2"
        );
        assert_eq!(r.params[0].1, "{{param_access_token}}");
        assert_eq!(r.form_data[0].1, "{{form_password}}");
        assert_eq!(r.headers[0].1, "{{header_authorization}}");
        assert!(r.body_text.contains("{{body_secret}}"), "{}", r.body_text);
        assert!(copy.project_id.is_none());
        let required = &report.required_vars;
        assert!(
            required
                .iter()
                .any(|r| r == "auth_token (step 'List orders')"),
            "{required:?}"
        );
        for name in [
            "api_secret",
            "db_pwd",
            "signing_key",
            "aws_access_key",
            "jwt_payload",
        ] {
            assert!(
                required.iter().any(|r| r.starts_with(name)),
                "{name}: {required:?}"
            );
        }
        assert_eq!(report.kept_literal, ["base"]);
        assert!(
            copy.variables
                .iter()
                .any(|(k, v)| k == "auth_token" && v.is_empty())
        );
    }

    #[test]
    fn inline_rows_are_reported_and_data_files_are_copied() {
        let suite = HttpTestSuite {
            data: Some(crate::http_test_data::DataSet {
                rows: vec![std::collections::BTreeMap::from([
                    ("email".to_string(), "a@x".to_string()),
                    ("password".to_string(), "p".to_string()),
                ])],
                ..Default::default()
            }),
            ..Default::default()
        };
        let (_, report) = portable_copy(&suite, &[]);
        assert!(
            report
                .notes
                .iter()
                .any(|n| n.starts_with("1 data rows inlined; columns: email, password")),
            "{:?}",
            report.notes
        );
        assert!(report.notes.iter().any(|n| n.contains("password")));

        let dir = temp_dir("data");
        let src_dir = dir.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let csv = src_dir.join("rows.csv");
        std::fs::write(&csv, "email\na@x\n").unwrap();
        let with_file = HttpTestSuite {
            data: Some(crate::http_test_data::DataSet {
                file: csv.display().to_string(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let out_dir = dir.join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let out = out_dir.join("s.suite.json");
        let report = export_suite(&with_file, &[], &out).unwrap();
        assert_eq!(report.copied_files, [out_dir.join("rows.csv")]);
        let back = load_suite_file(&out).unwrap();
        let data = back.data.unwrap();
        assert_eq!(data.file, "rows.csv");
        assert!(data.rows.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_never_overwrites_a_different_file() {
        let dir = temp_dir("collide");
        let src_dir = dir.join("spec");
        std::fs::create_dir_all(&src_dir).unwrap();
        let spec = src_dir.join("openapi.json");
        std::fs::write(&spec, r#"{"openapi":"3.0.0","paths":{}}"#).unwrap();
        let suite = HttpTestSuite {
            contract: Some(crate::http_test_contract::ContractRef {
                spec_path: spec.display().to_string(),
                enforce: true,
            }),
            ..Default::default()
        };
        let out_dir = dir.join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let other = out_dir.join("openapi.json");
        std::fs::write(&other, "someone else's file").unwrap();
        let err = export_suite(&suite, &[], &out_dir.join("s.json")).unwrap_err();
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(
            std::fs::read_to_string(&other).unwrap(),
            "someone else's file"
        );
        // Isi identik: boleh, tidak ditimpa.
        std::fs::copy(&spec, &other).unwrap();
        assert!(export_suite(&suite, &[], &out_dir.join("s.json")).is_ok());
        // Ekspor di samping spec itu sendiri tidak mengosongkannya.
        assert!(export_suite(&suite, &[], &src_dir.join("s.json")).is_ok());
        assert!(std::fs::read_to_string(&spec).unwrap().contains("openapi"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn env_files_are_parsed_strictly_without_expansion() {
        let text = "# comment\r\nexport A=1\r\nB = two words # note\r\nC=\"$HOME x\"\r\nD='a#b'\r\nE=x#y\r\n\r\nF=\r\n";
        let vars = parse_env(text, "ci.env").unwrap();
        assert_eq!(
            vars,
            [
                ("A".to_string(), "1".to_string()),
                ("B".to_string(), "two words".to_string()),
                ("C".to_string(), "$HOME x".to_string()),
                ("D".to_string(), "a#b".to_string()),
                ("E".to_string(), "x#y".to_string()),
                ("F".to_string(), String::new()),
            ]
        );
        for bad in [
            "TOKEN s3cr3t-value",
            "TOKEN=\"s3cr3t-value",
            "1X=s3cr3t-value",
        ] {
            let err = parse_env(&format!("OK=1\n{bad}\n"), "ci.env").unwrap_err();
            assert_eq!(err, "line 2 of ci.env is not valid NAME=value");
            assert!(!err.contains("s3cr3t"), "{err}");
        }
    }

    #[test]
    fn command_line_beats_env_file_beats_suite_file() {
        let suite = HttpTestSuite {
            variables: vec![
                ("base".into(), "http://suite".into()),
                ("user".into(), "suite-user".into()),
                ("keep".into(), "suite".into()),
            ],
            ..Default::default()
        };
        // `env` = file env lalu `--var` (dibangun pemanggil dengan urutan itu).
        let env = HashMap::from([
            ("base".to_string(), "http://env".to_string()),
            ("user".to_string(), "cli-user".to_string()),
        ]);
        let vars = portable_vars(&suite, &env);
        assert_eq!(vars["base"], "http://env");
        assert_eq!(vars["user"], "cli-user");
        assert_eq!(vars["keep"], "suite");
        assert!(vars.contains_key("run_id"));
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
        let (copy, report) = portable_copy(&suite, &[ws]);
        let required = report.required_vars;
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
