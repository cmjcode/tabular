//! Data set untuk integration test: satu run suite per baris CSV/JSON.
//!
//! Nilai baris hanya hidup di variabel run. Setiap nilai kolom (≥ 3 karakter,
//! juga bentuk JSON-escaped dan URL-encoded-nya) diganti `{{kolom}}` di hasil
//! sebelum masuk file run, laporan, MCP, atau prompt AI.

use std::collections::BTreeMap;
use std::path::Path;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http_tests::{
    HttpTestSuite, Residue, RunIo, RunScope, RunSummary, StepPhase, StepResult, TestEvent,
    run_suite_with,
};

/// Data uji untuk iterasi: satu run suite per baris.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSet {
    /// File `.csv` atau `.json`; absolut, atau relatif terhadap `base_dir` (file suite portabel).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// Baris inline, dipakai bila `file` kosong.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<BTreeMap<String, String>>,
    /// Hentikan iterasi berikutnya setelah satu iterasi gagal.
    #[serde(default)]
    pub stop_on_failure: bool,
}

pub const MAX_DATA_ROWS: usize = 1000;
pub const MAX_DATA_BYTES: u64 = 10 * 1024 * 1024;
/// Nama kolom yang bentrok dengan variabel bawaan run.
pub const RESERVED_COLUMNS: [&str; 2] = ["run_id", "iteration"];

type Row = BTreeMap<String, String>;

/// Nama kolom harus bisa dipakai sebagai `{{variabel}}`.
fn valid_column(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn check_column(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("a data column has an empty name".into());
    }
    if !valid_column(name) {
        return Err(format!(
            "data column \"{name}\" is not a valid variable name (letters, digits, _ . -; not starting with a digit)"
        ));
    }
    Ok(())
}

fn too_many_rows() -> String {
    format!("the data set has more than {MAX_DATA_ROWS} rows")
}

/// Baca baris dari file atau baris inline.
pub fn load_rows(set: &DataSet, base_dir: Option<&Path>) -> Result<Vec<Row>, String> {
    let file = set.file.trim();
    if file.is_empty() {
        for row in &set.rows {
            row.keys().try_for_each(|k| check_column(k))?;
        }
        if set.rows.len() > MAX_DATA_ROWS {
            return Err(too_many_rows());
        }
        return Ok(set.rows.clone());
    }
    let raw = Path::new(file);
    let path = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        match base_dir {
            Some(dir) => dir.join(raw),
            None => return Err("use an absolute path for the data file".into()),
        }
    };
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if ext != "csv" && ext != "json" {
        return Err("the data file must end in .csv or .json".into());
    }
    let meta = std::fs::metadata(&path)
        .map_err(|e| format!("cannot read the data file {}: {e}", path.display()))?;
    if meta.len() > MAX_DATA_BYTES {
        return Err(format!(
            "the data file is larger than {} MB",
            MAX_DATA_BYTES / (1024 * 1024)
        ));
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read the data file {}: {e}", path.display()))?;
    if ext == "csv" {
        parse_csv(&text)
    } else {
        parse_json(&text)
    }
}

/// CSV dengan baris header; BOM dibuang, header di-trim.
pub fn parse_csv(text: &str) -> Result<Vec<Row>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .delimiter(sniff_delimiter(text))
        .from_reader(text.as_bytes());
    let headers: Vec<String> = reader
        .headers()
        .map_err(|e| format!("cannot read the CSV header: {e}"))?
        .iter()
        .map(|h| h.trim().to_string())
        .collect();
    if headers.is_empty() || headers.iter().all(String::is_empty) {
        return Err("the CSV file has no header row".into());
    }
    for (i, h) in headers.iter().enumerate() {
        if h.is_empty() {
            return Err(format!("CSV column {} has an empty name", i + 1));
        }
        check_column(h)?;
        if headers[..i].contains(h) {
            return Err(format!("duplicate CSV column \"{h}\""));
        }
    }
    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| format!("cannot read the CSV file: {e}"))?;
        if record.len() != headers.len() {
            let line = record.position().map(|p| p.line()).unwrap_or(0);
            return Err(format!(
                "line {line} has {} fields, the header has {}",
                record.len(),
                headers.len()
            ));
        }
        if rows.len() >= MAX_DATA_ROWS {
            return Err(too_many_rows());
        }
        rows.push(
            headers
                .iter()
                .cloned()
                .zip(record.iter().map(str::to_string))
                .collect(),
        );
    }
    Ok(rows)
}

/// Pemisah CSV dari baris header: `;` (ekspor Excel berlokal Eropa) bila
/// lebih banyak dari `,` di luar tanda kutip, selain itu `,`.
fn sniff_delimiter(text: &str) -> u8 {
    let header = text.lines().next().unwrap_or("");
    let (mut commas, mut semicolons, mut quoted) = (0usize, 0usize, false);
    for c in header.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semicolons += 1,
            _ => {}
        }
    }
    if semicolons > commas { b';' } else { b',' }
}

/// JSON berupa array objek; nilai non-string menjadi teks JSON-nya.
pub fn parse_json(text: &str) -> Result<Vec<Row>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let not_rows = || "the data file must be a JSON array of objects".to_string();
    let value: Value =
        serde_json::from_str(text).map_err(|e| format!("the data file is not valid JSON: {e}"))?;
    let Value::Array(items) = value else {
        return Err(not_rows());
    };
    if items.len() > MAX_DATA_ROWS {
        return Err(too_many_rows());
    }
    items
        .into_iter()
        .map(|item| {
            let Value::Object(map) = item else {
                return Err(not_rows());
            };
            map.into_iter()
                .map(|(k, v)| {
                    check_column(&k)?;
                    let text = match v {
                        Value::String(s) => s,
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    Ok((k, text))
                })
                .collect()
        })
        .collect()
}

/// Variabel `v` mungkin diisi data set: `iteration`, kolom baris inline, atau
/// apa saja bila datanya dari file (kolom file tidak dibaca tanpa I/O).
pub fn may_provide(data: &DataSet, v: &str) -> bool {
    v == "iteration" || !data.file.trim().is_empty() || data.rows.iter().any(|r| r.contains_key(v))
}

/// Nama kolom gabungan semua baris, terurut.
pub fn columns(rows: &[Row]) -> Vec<String> {
    let set: std::collections::BTreeSet<&String> = rows.iter().flat_map(|r| r.keys()).collect();
    set.into_iter().cloned().collect()
}

/// Satu run suite per baris: variabel baris menimpa variabel awal, ditambah
/// `{{iteration}}` (1-based). `run_id` sama untuk semua iterasi.
///
/// Tiap iterasi adalah `run_suite_with` penuh (Setup → Test → Cleanup), jadi
/// cleanup dijamin per iterasi. Cancel/abort menghentikan loop setelah iterasi
/// berjalan; `stop_on_failure` berhenti setelah iterasi pertama yang punya
/// langkah Test tidak lulus. `cancelled` = masih ada baris yang tidak dijalankan.
#[allow(clippy::too_many_arguments)]
pub fn run_iterations(
    suite: &HttpTestSuite,
    scope: &RunScope,
    vars: HashMap<String, String>,
    rows: &[Row],
    io: &RunIo,
    cancel: &AtomicBool,
    abort: &AtomicBool,
    emit: &mut dyn FnMut(TestEvent),
) -> RunSummary {
    let stop_on_failure = suite.data.as_ref().is_some_and(|d| d.stop_on_failure);
    let mut all = RunSummary::default();
    for (k, row) in rows.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) || abort.load(Ordering::SeqCst) {
            all.cancelled = true;
            break;
        }
        let n = k as u32 + 1;
        let mut v = vars.clone();
        for (col, val) in row {
            if !RESERVED_COLUMNS.contains(&col.as_str()) {
                v.insert(col.clone(), val.clone());
            }
        }
        v.insert("iteration".into(), n.to_string());
        let masks = value_masks(row);
        let mut emit_k = |e: TestEvent| match e {
            TestEvent::StepFinished(mut r) => {
                r.iteration = Some(n);
                scrub_result(&mut r, &masks);
                emit(TestEvent::StepFinished(r));
            }
            other => emit(other),
        };
        log::info!("[HTTP_TESTS] {} iteration {n}/{}", suite.name, rows.len());
        let s = run_suite_with(suite, scope, v, io, cancel, abort, &mut emit_k);
        let failed = s
            .results
            .iter()
            .any(|r| r.phase == StepPhase::Test && !r.skipped && !r.passed());
        all.results.extend(s.results.into_iter().map(|mut r| {
            r.iteration = Some(n);
            scrub_result(&mut r, &masks);
            r
        }));
        all.residue.extend(s.residue.into_iter().map(|mut r| {
            r.iteration = Some(n);
            scrub_residue(&mut r, &masks);
            r
        }));
        all.aborted |= s.aborted;
        if s.preflight_error.is_some() {
            all.preflight_error = s.preflight_error;
        }
        let more = k + 1 < rows.len();
        if s.aborted || s.cancelled {
            all.cancelled |= s.cancelled || more;
            break;
        }
        if stop_on_failure && failed {
            all.cancelled |= more;
            break;
        }
    }
    all
}

/// Pasangan (bentuk nilai, pengganti) untuk menyamarkan nilai SEMUA kolom
/// baris di hasil, termasuk bentuk JSON-escaped dan URL-encoded-nya. Nilai
/// < 3 karakter tidak disamarkan agar teks lain tidak rusak. Yang panjang
/// lebih dulu.
fn value_masks(row: &Row) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in row {
        if RESERVED_COLUMNS.contains(&k.as_str()) || v.chars().count() < 3 {
            continue;
        }
        let with = format!("{{{{{k}}}}}");
        for form in value_forms(v) {
            if !out.iter().any(|(x, _)| *x == form) {
                out.push((form, with.clone()));
            }
        }
    }
    out.sort_by_key(|(v, _)| std::cmp::Reverse(v.len()));
    out
}

/// Bentuk nilai yang mungkin muncul di URL, body, atau header: mentah, isi
/// string JSON, dan beberapa gaya percent-encoding.
fn value_forms(v: &str) -> Vec<String> {
    use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
    // Komponen URL: semua kecuali unreserved RFC 3986.
    const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');
    // Gaya query `url`: hanya kontrol, spasi, `"`, `#`, `<`, `>` (dan `'`).
    const QUERY: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'<')
        .add(b'>')
        .add(b'\'');
    let mut forms = vec![v.to_string()];
    if let Ok(json) = serde_json::to_string(v) {
        forms.push(json[1..json.len() - 1].to_string());
    }
    forms.push(utf8_percent_encode(v, NON_ALPHANUMERIC).to_string());
    forms.push(utf8_percent_encode(v, COMPONENT).to_string());
    forms.push(utf8_percent_encode(v, QUERY).to_string());
    forms.push(url::form_urlencoded::byte_serialize(v.as_bytes()).collect());
    let mut out: Vec<String> = Vec::new();
    for f in forms {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

fn mask(text: &mut String, masks: &[(String, String)]) {
    for (value, with) in masks {
        if text.contains(value.as_str()) {
            *text = text.replace(value.as_str(), with);
        }
    }
}

fn scrub_result(r: &mut StepResult, masks: &[(String, String)]) {
    if masks.is_empty() {
        return;
    }
    mask(&mut r.url, masks);
    mask(&mut r.body_preview, masks);
    for t in [&mut r.error, &mut r.note].into_iter().flatten() {
        mask(t, masks);
    }
    for (_, v) in r.response_headers.iter_mut().chain(r.extracted.iter_mut()) {
        mask(v, masks);
    }
    for a in r.assertions.iter_mut().chain(r.contract.iter_mut()) {
        mask(&mut a.assertion.value, masks);
        if let Some(t) = &mut a.actual {
            mask(t, masks);
        }
    }
    for i in &mut r.instances {
        mask(&mut i.body_preview, masks);
        if let Some(t) = &mut i.error {
            mask(t, masks);
        }
    }
    if let Some(db) = &mut r.db {
        mask(&mut db.sql, masks);
        for cell in db.sample.iter_mut().flatten() {
            mask(cell, masks);
        }
    }
}

fn scrub_residue(r: &mut Residue, masks: &[(String, String)]) {
    mask(&mut r.url, masks);
    mask(&mut r.reason, masks);
    for (_, v) in &mut r.ids {
        mask(v, masks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_and_json_edge_cases() {
        let rows = parse_csv("\u{feff}email,name\na@x.io,\"Doe, J\"\n").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["email"], "a@x.io");
        assert_eq!(rows[0]["name"], "Doe, J");
        let err = parse_csv("a,b\n1\n").unwrap_err();
        assert!(err.contains("line 2"), "{err}");
        let err = parse_json("[1,2]").unwrap_err();
        assert!(err.contains("array of objects"), "{err}");
        let err = parse_json("{\"a\":1}").unwrap_err();
        assert!(err.contains("array of objects"), "{err}");
        let rows = parse_json(r#"[{"n":1,"o":{"k":true},"z":null,"s":"x"}]"#).unwrap();
        assert_eq!(rows[0]["n"], "1");
        assert_eq!(rows[0]["o"], "{\"k\":true}");
        assert_eq!(rows[0]["z"], "");
        assert_eq!(rows[0]["s"], "x");
        assert_eq!(columns(&rows), ["n", "o", "s", "z"]);
    }

    #[test]
    fn semicolon_csv_is_detected() {
        let rows = parse_csv("email;name\na@x.io;\"Doe; J\"\nb@x.io;Bob\n").unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["email"], "a@x.io");
        assert_eq!(rows[0]["name"], "Doe; J");
        // Koma tetap bawaan; titik koma di dalam kutip tidak mengubahnya.
        let rows = parse_csv("a,b\n\"x;y\",2\n").unwrap();
        assert_eq!(rows[0]["a"], "x;y");
    }

    #[test]
    fn rejects_bad_columns_and_limits() {
        let err = parse_csv("ok,bad col\n1,2\n").unwrap_err();
        assert!(err.contains("bad col"), "{err}");
        let err = parse_csv("a,a\n1,2\n").unwrap_err();
        assert!(err.contains("\"a\""), "{err}");
        let err = parse_csv("a,\n1,2\n").unwrap_err();
        assert!(err.contains("empty"), "{err}");
        let mut text = String::from("n\n");
        for i in 0..1001 {
            text.push_str(&format!("{i}\n"));
        }
        let err = parse_csv(&text).unwrap_err();
        assert!(err.contains("1000"), "{err}");
        let err = parse_json(r#"[{"bad col":1}]"#).unwrap_err();
        assert!(err.contains("bad col"), "{err}");
    }

    #[test]
    fn data_set_provides_its_columns_and_iteration() {
        let inline = DataSet {
            rows: vec![BTreeMap::from([("email".to_string(), "a@x".to_string())])],
            ..Default::default()
        };
        assert!(may_provide(&inline, "email"));
        assert!(may_provide(&inline, "iteration"));
        assert!(!may_provide(&inline, "token"));
        // Kolom file tidak diketahui tanpa membaca file.
        let file = DataSet {
            file: "/tmp/rows.csv".into(),
            ..Default::default()
        };
        assert!(may_provide(&file, "token"));
    }

    #[test]
    fn relative_path_needs_base_dir() {
        let set = DataSet {
            file: "rows.csv".into(),
            ..Default::default()
        };
        let err = load_rows(&set, None).unwrap_err();
        assert!(err.contains("absolute path"), "{err}");
        let dir = std::env::temp_dir().join(format!(
            "tabular-data-set-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rows.csv"), "email\na@x\nb@x\n").unwrap();
        let rows = load_rows(&set, Some(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(rows.len(), 2);
        let txt = DataSet {
            file: dir.join("rows.txt").display().to_string(),
            ..Default::default()
        };
        assert!(load_rows(&txt, None).is_err());
        let inline = DataSet {
            rows: vec![BTreeMap::from([("a".to_string(), "1".to_string())])],
            ..Default::default()
        };
        assert_eq!(load_rows(&inline, None).unwrap().len(), 1);
    }

    #[test]
    fn fingerprint_unchanged_without_data() {
        use sha2::{Digest, Sha256};
        let mut suite = crate::http_tests::HttpTestSuite {
            id: "s".into(),
            variables: vec![("base".into(), "http://h".into())],
            steps: vec![crate::http_tests::HttpTestStep {
                id: "a".into(),
                name: "a".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let json = serde_json::to_vec(&(&suite.steps, &suite.variables)).unwrap();
        let old = hex::encode(Sha256::digest(&json));
        assert_eq!(crate::http_tests::suite_fingerprint(&suite), old);
        suite.data = Some(DataSet {
            rows: vec![BTreeMap::from([("a".to_string(), "1".to_string())])],
            ..Default::default()
        });
        assert_ne!(crate::http_tests::suite_fingerprint(&suite), old);
    }

    // ─── Iterasi ────────────────────────────────────────────────────────────

    use crate::http_collection::SavedRequest;
    use crate::http_send::RequestSpec;
    use crate::http_tests::{
        AssertOp, Assertion, Extract, HttpTestStep, HttpTestSuite, RunIo, RunScope, RunSummary,
        StepPhase, TestEvent, TestRun, initial_vars,
    };
    use crate::models::structs::{HttpClientResponse, HttpMethod};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn step(id: &str, phase: StepPhase, method: HttpMethod, url: &str) -> HttpTestStep {
        HttpTestStep {
            id: id.into(),
            name: id.into(),
            phase,
            request: SavedRequest {
                method,
                url: url.into(),
                ..Default::default()
            },
            assertions: vec![Assertion {
                target: "status".into(),
                op: AssertOp::LessThan,
                value: "300".into(),
            }],
            enabled: true,
            ..Default::default()
        }
    }

    fn users_suite(rows: &[&[(&str, &str)]], stop_on_failure: bool) -> HttpTestSuite {
        let mut login = step(
            "login",
            StepPhase::Setup,
            HttpMethod::POST,
            "{{base}}/login",
        );
        login.extract.push(Extract {
            var: "token".into(),
            from: "json:$.token".into(),
        });
        let mut create = step(
            "create",
            StepPhase::Test,
            HttpMethod::POST,
            "{{base}}/users?email={{email}}",
        );
        create.extract.push(Extract {
            var: "id".into(),
            from: "json:$.id".into(),
        });
        let mut del = step(
            "del",
            StepPhase::Cleanup,
            HttpMethod::DELETE,
            "{{base}}/users/{{id}}",
        );
        del.cleanup_for = Some("create".into());
        HttpTestSuite {
            id: "users".into(),
            name: "Users".into(),
            variables: vec![("base".into(), "http://h".into())],
            steps: vec![login, create, del],
            data: Some(DataSet {
                rows: rows
                    .iter()
                    .map(|r| {
                        r.iter()
                            .map(|(k, v)| (k.to_string(), v.to_string()))
                            .collect()
                    })
                    .collect(),
                stop_on_failure,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn answer(spec: &RequestSpec) -> HttpClientResponse {
        let body = if spec.url.ends_with("/login") {
            r#"{"token":"t"}"#
        } else {
            r#"{"id":"u1"}"#
        };
        HttpClientResponse {
            status: 200,
            body: body.into(),
            ..Default::default()
        }
    }

    fn iterate(
        suite: &HttpTestSuite,
        send: &dyn Fn(RequestSpec) -> HttpClientResponse,
        abort: &AtomicBool,
        emit: &mut dyn FnMut(TestEvent),
    ) -> RunSummary {
        let rows = load_rows(suite.data.as_ref().unwrap(), None).unwrap();
        let cancel = AtomicBool::new(false);
        run_iterations(
            suite,
            &RunScope::default(),
            initial_vars(suite),
            &rows,
            &RunIo::http(send),
            &cancel,
            abort,
            emit,
        )
    }

    #[test]
    fn runs_once_per_row_with_row_vars_and_iteration() {
        let suite = users_suite(&[&[("email", "a@x")], &[("email", "b@x")]], false);
        let urls = RefCell::new(Vec::new());
        let send = |spec: RequestSpec| {
            urls.borrow_mut()
                .push(format!("{} {}", spec.method.label(), spec.url));
            answer(&spec)
        };
        let out = iterate(&suite, &send, &AtomicBool::new(false), &mut |_| {});
        let urls = urls.into_inner();
        let a = urls.iter().position(|u| u.contains("email=a@x")).unwrap();
        let b = urls.iter().position(|u| u.contains("email=b@x")).unwrap();
        assert!(a < b, "{urls:?}");
        assert_eq!(out.results.len(), 6);
        let its: Vec<Option<u32>> = out.results.iter().map(|r| r.iteration).collect();
        assert_eq!(its, [1, 1, 1, 2, 2, 2].map(Some));
        assert_eq!(urls.iter().filter(|u| u.starts_with("DELETE")).count(), 2);
        assert!(!out.cancelled);
        assert!(out.residue.is_empty(), "{:?}", out.residue);
    }

    #[test]
    fn stop_on_failure_stops_later_iterations() {
        let suite = users_suite(&[&[("email", "a@x")], &[("email", "b@x")]], true);
        let send = |spec: RequestSpec| {
            if spec.url.contains("email=a@x") {
                HttpClientResponse {
                    status: 500,
                    ..Default::default()
                }
            } else {
                answer(&spec)
            }
        };
        let out = iterate(&suite, &send, &AtomicBool::new(false), &mut |_| {});
        assert!(out.results.iter().all(|r| r.iteration == Some(1)));
        assert_eq!(out.results.len(), 3);
        assert!(out.cancelled);
    }

    #[test]
    fn abort_in_second_iteration_stops_and_reports_its_residue() {
        let suite = users_suite(
            &[
                &[("email", "a@x")],
                &[("email", "b@x")],
                &[("email", "c@x")],
            ],
            false,
        );
        let deletes = RefCell::new(0);
        let send = |spec: RequestSpec| {
            if spec.method == HttpMethod::DELETE {
                *deletes.borrow_mut() += 1;
            }
            answer(&spec)
        };
        let abort = AtomicBool::new(false);
        let mut emit = |e: TestEvent| {
            if let TestEvent::StepFinished(r) = e
                && r.step_id == "create"
                && r.iteration == Some(2)
            {
                abort.store(true, Ordering::SeqCst);
            }
        };
        let out = iterate(&suite, &send, &abort, &mut emit);
        assert_eq!(*deletes.borrow(), 1, "iteration 1 cleaned up");
        assert_eq!(out.residue.len(), 1, "{:?}", out.residue);
        assert_eq!(out.residue[0].iteration, Some(2));
        assert!(out.results.iter().all(|r| r.iteration != Some(3)));
        assert!(out.aborted);
    }

    #[test]
    fn no_data_value_reaches_run_report_prompt_or_mcp() {
        // Kolom biasa (bukan rahasia) dengan tanda kutip: bentuk mentah, JSON-escaped
        // dan URL-encoded tidak boleh muncul di mana pun.
        let mut suite = users_suite(&[&[("email", "o\"neil 1@x.io")]], false);
        suite.steps[1].request.body_text = r#"{"email":"{{email}}"}"#.into();
        let send = |spec: RequestSpec| {
            let mut r = answer(&spec);
            if spec.method == HttpMethod::POST && spec.url.contains("/users") {
                r.status = 500;
                r.body = r#"{"id":"u1","echo":"o\"neil 1@x.io","q":"o%22neil%201%40x.io"}"#.into();
                r.headers = vec![("X-Echo".into(), "o\"neil 1@x.io".into())];
            }
            r
        };
        let out = iterate(&suite, &send, &AtomicBool::new(false), &mut |_| {});
        let run = TestRun::from_summary(
            &suite,
            &RunScope::default(),
            "r1".into(),
            chrono::Utc::now(),
            out,
        );
        let leaks = |what: &str, text: &str| {
            assert!(
                !text.contains("neil"),
                "{what} leaks the data value: {text}"
            );
        };
        leaks("run file", &serde_json::to_string(&run).unwrap());
        let md = crate::http_test_report::to_markdown(&crate::http_test_report::ReportInput {
            suite: &suite,
            run: &run,
            history: &[],
            catalog: &[],
            contract: None,
        });
        leaks("report", &md);
        let (_, prompt) =
            crate::http_test_validate::build_repair_prompts(&suite, &run, &HashMap::new(), &[]);
        assert!(prompt.contains("create"), "{prompt}");
        leaks("repair prompt", &prompt);
        for r in &run.results {
            let detail = crate::agent::test_tools::step_detail(&suite, r);
            leaks("get_test_run", &serde_json::to_string(&detail).unwrap());
            let summary = crate::agent::test_tools::step_summary(r);
            leaks("run_test_suite", &serde_json::to_string(&summary).unwrap());
        }
    }

    #[test]
    fn run_file_never_contains_data_values() {
        let mut suite = users_suite(&[&[("email", "a@x"), ("password", "S3cret!")]], false);
        suite.steps[1].request.url = "{{base}}/users?email={{email}}&p={{password}}".into();
        suite.steps[1].request.body_text = r#"{"password":"{{password}}"}"#.into();
        // Server nakal yang memantulkan kata sandi di body dan header.
        let send = |spec: RequestSpec| {
            let mut r = answer(&spec);
            if spec.method == HttpMethod::POST && spec.url.contains("/users") {
                r.body = r#"{"id":"u1","echo":"S3cret!"}"#.into();
                r.headers = vec![("X-Echo".into(), "S3cret!".into())];
            }
            r
        };
        let out = iterate(&suite, &send, &AtomicBool::new(false), &mut |_| {});
        assert_eq!(out.results.len(), 3);
        let run = TestRun::from_summary(
            &suite,
            &RunScope::default(),
            "r1".into(),
            chrono::Utc::now(),
            out,
        );
        let json = serde_json::to_string(&run).unwrap();
        assert!(!json.contains("S3cret!"), "{json}");
        let md = crate::http_test_report::to_junit(&run);
        assert!(!md.contains("S3cret!"));
        let _ = HashMap::<String, String>::new();
    }
}
