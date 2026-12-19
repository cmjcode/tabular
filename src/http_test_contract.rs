//! Contract test: respons langkah suite dicek terhadap dokumen OpenAPI.
//!
//! Aturan: operasi harus ada, status harus terdokumentasi, body JSON harus
//! cocok dengan skemanya. Pesan tidak pernah memuat nilai respons; galat skema
//! berasal dari [`crate::json_schema_check`] yang bebas nilai.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http_tests::{AssertOp, AssertResult, Assertion, StepResult};
use crate::models::structs::HttpClientResponse;
use crate::openapi_spec::{OpenApiSpec, response_for};

/// Kontrak suite: file OpenAPI (absolut, atau relatif terhadap file suite portabel).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractRef {
    pub spec_path: String,
    /// `true` = pelanggaran membuat langkah gagal; `false` = hanya peringatan.
    #[serde(default = "yes")]
    pub enforce: bool,
}

fn yes() -> bool {
    true
}

impl Default for ContractRef {
    fn default() -> Self {
        Self {
            spec_path: String::new(),
            enforce: true,
        }
    }
}

pub const TARGET_OPERATION: &str = "contract:operation";
pub const TARGET_STATUS: &str = "contract:status";
pub const TARGET_BODY: &str = "contract:body";

fn result(target: &str, op: AssertOp, value: String, passed: bool, actual: String) -> AssertResult {
    AssertResult {
        assertion: Assertion {
            target: target.into(),
            op,
            value,
        },
        passed,
        actual: Some(actual),
    }
}

/// Media type tanpa parameter, huruf kecil.
fn media_of(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
        })
        .unwrap_or_default()
}

fn is_json(media: &str) -> bool {
    media == "application/json" || media.ends_with("+json")
}

/// Media type terdokumentasi `doc` menerima respons `actual`?
fn media_matches(doc: &str, actual: &str) -> bool {
    doc == actual
        || doc == "*/*"
        || (doc == "application/*+json" && is_json(actual))
        || doc
            .strip_suffix("/*")
            .is_some_and(|prefix| actual.starts_with(&format!("{prefix}/")))
}

/// Path file kontrak: absolut, atau relatif terhadap `base_dir` (file suite portabel).
pub fn spec_path(c: &ContractRef, base_dir: Option<&Path>) -> Result<PathBuf, String> {
    let raw = c.spec_path.trim();
    if raw.is_empty() {
        return Err("no OpenAPI file is set".into());
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        return Ok(p.to_path_buf());
    }
    match base_dir {
        Some(dir) => Ok(dir.join(p)),
        None => Err("use an absolute path for the OpenAPI file".into()),
    }
}

/// Baca dokumen kontrak suite.
pub fn load_contract(c: &ContractRef, base_dir: Option<&Path>) -> Result<OpenApiSpec, String> {
    crate::openapi_spec::load(&spec_path(c, base_dir)?)
}

/// Cakupan kontrak suite untuk laporan; `None` bila suite tanpa kontrak.
/// Dokumen yang tidak terbaca setelah run dilaporkan lewat `error`, bukan
/// bagian yang hilang diam-diam.
pub fn coverage_for(
    c: Option<&ContractRef>,
    base_dir: Option<&Path>,
    results: &[StepResult],
) -> Option<ContractCoverage> {
    Some(match load_contract(c?, base_dir) {
        Ok(spec) => coverage(&spec, results),
        Err(e) => ContractCoverage {
            error: Some(format!("The OpenAPI contract could not be read: {e}")),
            ..Default::default()
        },
    })
}

/// Hasil per respons: target `contract:operation`, `contract:status`, `contract:body`.
pub fn check_response(
    spec: &OpenApiSpec,
    method: &str,
    url: &str,
    resp: &HttpClientResponse,
) -> Vec<AssertResult> {
    // Tanpa respons (galat transport) tidak ada yang bisa dicek.
    if resp.status == 0 {
        return Vec::new();
    }
    let method = method.trim().to_ascii_uppercase();
    let path = request_path(url);
    let Some(m) = spec.match_operation(&method, &path) else {
        return vec![result(
            TARGET_OPERATION,
            AssertOp::Exists,
            format!("{method} {path}"),
            false,
            "not in the contract".into(),
        )];
    };
    let op = m.op;
    let skipped = m
        .skipped_prefix
        .map(|p| format!(" (matched after skipping the prefix {p})"))
        .unwrap_or_default();
    let mut out = Vec::new();
    let Some(doc) = response_for(op, resp.status) else {
        out.push(result(
            TARGET_STATUS,
            AssertOp::Exists,
            op.key(),
            false,
            format!("HTTP {} is not documented{skipped}", resp.status),
        ));
        return out;
    };
    if let Some(r) = &doc.unresolved {
        out.push(result(
            TARGET_STATUS,
            AssertOp::Exists,
            op.key(),
            false,
            format!(
                "the response for HTTP {} refers to {r}, which cannot be resolved{skipped}",
                doc.status
            ),
        ));
        return out;
    }
    out.push(result(
        TARGET_STATUS,
        AssertOp::Exists,
        op.key(),
        true,
        format!("HTTP {} documented as {}{skipped}", resp.status, doc.status),
    ));
    if doc.schemas.is_empty() {
        return out;
    }
    let actual = media_of(&resp.headers);
    // Media terdokumentasi yang cocok; bila tidak ada, media JSON pertama
    // (halaman HTML galat pada operasi JSON harus gagal sebagai "bukan JSON").
    let chosen = doc
        .schemas
        .iter()
        .find(|(m, _)| !actual.is_empty() && media_matches(m, &actual))
        .or_else(|| doc.schemas.iter().find(|(m, _)| is_json(m) || m == "*/*"));
    let Some((media, schema)) = chosen else {
        return out;
    };
    if !(is_json(media) || (media.contains('*') && (actual.is_empty() || is_json(&actual)))) {
        // Media non-JSON terdokumentasi: hanya status yang dicek.
        return out;
    }
    let body = |passed: bool, actual: String| {
        result(
            TARGET_BODY,
            AssertOp::MatchesSchema,
            String::new(),
            passed,
            actual,
        )
    };
    if resp.body.trim().is_empty() {
        out.push(body(false, "empty body".into()));
        return out;
    }
    let Ok(json) = serde_json::from_str::<Value>(&resp.body) else {
        out.push(body(false, "response is not JSON".into()));
        return out;
    };
    let errors = crate::json_schema_check::validate_response(
        schema,
        &json,
        &spec.root,
        spec.dialect_for_schemas(),
    );
    out.push(body(
        errors.is_empty(),
        crate::json_schema_check::summarize(&errors),
    ));
    out
}

/// Path URL (tanpa host dan query).
fn request_path(url: &str) -> String {
    let u = url.trim();
    let path = match u.find("://") {
        Some(i) => {
            let rest = &u[i + 3..];
            rest.find('/').map(|j| &rest[j..]).unwrap_or("/")
        }
        None => u,
    };
    let path = path.split(['?', '#']).next().unwrap_or("/");
    if path.is_empty() {
        "/".into()
    } else {
        path.into()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractCoverage {
    pub documented: usize,
    /// "GET /users/{id}" yang dipanggil minimal sekali.
    pub exercised: Vec<String>,
    /// Operasi terdokumentasi yang tidak pernah dipanggil.
    pub missing: Vec<String>,
    /// "POST /internal/reset" dipanggil tetapi tidak ada di spec.
    pub undocumented: Vec<String>,
    /// Dokumen kontrak tidak terbaca saat laporan dibuat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Cakupan kontrak dari hasil langkah HTTP yang mendapat respons.
pub fn coverage(spec: &OpenApiSpec, results: &[StepResult]) -> ContractCoverage {
    let mut cov = ContractCoverage {
        documented: spec.operations.len(),
        ..Default::default()
    };
    for r in results
        .iter()
        .filter(|r| r.kind.is_http() && r.status > 0 && !r.method.is_empty())
    {
        // Hasil kontrak saat run adalah sumbernya: URL di hasil bisa sudah
        // disamarkan (nilai baris data set), pencocokan ulang bisa meleset.
        if !r.contract.is_empty() {
            for a in &r.contract {
                let key = a.assertion.value.clone();
                let list = match a.assertion.target.as_str() {
                    TARGET_OPERATION if !a.passed => &mut cov.undocumented,
                    TARGET_STATUS => &mut cov.exercised,
                    _ => continue,
                };
                if !key.is_empty() && !list.contains(&key) {
                    list.push(key);
                }
            }
            continue;
        }
        let method = r.method.trim().to_ascii_uppercase();
        let path = request_path(&r.url);
        match spec.find_operation(&method, &path) {
            Some(op) => {
                let key = op.key();
                if !cov.exercised.contains(&key) {
                    cov.exercised.push(key);
                }
            }
            None => {
                let key = format!("{method} {path}");
                if !cov.undocumented.contains(&key) {
                    cov.undocumented.push(key);
                }
            }
        }
    }
    cov.missing = spec
        .operations
        .iter()
        .map(|o| o.key())
        .filter(|k| !cov.exercised.contains(k))
        .collect();
    cov
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC: &str = r##"{"openapi":"3.0.3","servers":[{"url":"/v1"}],"paths":{
      "/users/{id}":{"get":{"responses":{
        "200":{"description":"ok","content":{"application/json":{"schema":{"$ref":"#/components/schemas/User"}}}}}},
        "delete":{"responses":{"204":{"description":"gone"}}}},
      "/report":{"get":{"responses":{"200":{"description":"csv","content":{"text/csv":{"schema":{"type":"string"}}}}}}}},
      "components":{"schemas":{"User":{"type":"object","properties":{"id":{"type":"integer"}}}}}}"##;

    fn spec() -> OpenApiSpec {
        crate::openapi_spec::parse(SPEC).unwrap()
    }

    fn resp(status: u16, ct: &str, body: &str) -> HttpClientResponse {
        HttpClientResponse {
            status,
            body: body.into(),
            headers: if ct.is_empty() {
                Vec::new()
            } else {
                vec![("Content-Type".into(), ct.into())]
            },
            ..Default::default()
        }
    }

    fn failed(rs: &[AssertResult]) -> Vec<(String, String)> {
        rs.iter()
            .filter(|r| !r.passed)
            .map(|r| {
                (
                    r.assertion.target.clone(),
                    r.actual.clone().unwrap_or_default(),
                )
            })
            .collect()
    }

    #[test]
    fn checks_status_and_body_kinds() {
        let s = spec();
        let ok = check_response(
            &s,
            "GET",
            "http://h/v1/users/1",
            &resp(200, "application/json; charset=utf-8", r#"{"id":1}"#),
        );
        assert!(ok.iter().all(|r| r.passed), "{ok:?}");
        assert!(ok.iter().any(|r| r.assertion.target == TARGET_BODY));
        // 204 tanpa body dan tanpa konten terdokumentasi.
        let gone = check_response(&s, "DELETE", "http://h/v1/users/1", &resp(204, "", ""));
        assert!(gone.iter().all(|r| r.passed), "{gone:?}");
        // Halaman HTML galat pada operasi JSON.
        let html = check_response(
            &s,
            "GET",
            "http://h/v1/users/1",
            &resp(200, "text/html", "<html>oops</html>"),
        );
        assert_eq!(
            failed(&html),
            [(TARGET_BODY.into(), "response is not JSON".into())]
        );
        let empty = check_response(&s, "GET", "/v1/users/1", &resp(200, "application/json", ""));
        assert_eq!(failed(&empty), [(TARGET_BODY.into(), "empty body".into())]);
        // Pelanggaran skema: lokasi disebut, nilai tidak.
        let bad = check_response(
            &s,
            "GET",
            "/v1/users/1",
            &resp(200, "application/json", r#"{"id":"x"}"#),
        );
        let f = failed(&bad);
        assert_eq!(f.len(), 1, "{bad:?}");
        assert!(f[0].1.contains("$.id"), "{}", f[0].1);
        assert!(!f[0].1.contains("\"x\""), "{}", f[0].1);
        // Media non-JSON terdokumentasi: hanya status.
        let csv = check_response(&s, "GET", "/v1/report", &resp(200, "text/csv", "a,b"));
        assert!(csv.iter().all(|r| r.passed), "{csv:?}");
        assert!(csv.iter().all(|r| r.assertion.target != TARGET_BODY));
        // Galat transport: tidak ada hasil kontrak.
        assert!(check_response(&s, "GET", "/v1/users/1", &resp(0, "", "")).is_empty());
    }

    #[test]
    fn undocumented_operation_and_status() {
        let s = spec();
        let r = check_response(&s, "POST", "/v1/internal/reset", &resp(200, "", ""));
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].assertion.target, TARGET_OPERATION);
        assert_eq!(r[0].assertion.value, "POST /v1/internal/reset");
        assert_eq!(r[0].actual.as_deref(), Some("not in the contract"));
        let r = check_response(&s, "GET", "/v1/users/1", &resp(418, "", ""));
        assert_eq!(
            failed(&r),
            [(TARGET_STATUS.into(), "HTTP 418 is not documented".into())]
        );
    }

    #[test]
    fn coverage_lists_exercised_missing_undocumented() {
        let s = spec();
        let step = |method: &str, url: &str, status: u16| StepResult {
            method: method.into(),
            url: url.into(),
            status,
            ..Default::default()
        };
        let results = vec![
            step("GET", "http://h/v1/users/1", 200),
            step("GET", "http://h/v1/users/2", 200),
            step("POST", "http://h/v1/internal/reset", 200),
            // Tanpa respons: tidak dihitung.
            step("DELETE", "http://h/v1/users/1", 0),
        ];
        let c = coverage(&s, &results);
        assert_eq!(c.documented, 3);
        assert_eq!(c.exercised, ["GET /users/{id}"]);
        assert_eq!(c.undocumented, ["POST /v1/internal/reset"]);
        assert_eq!(c.missing.len(), 2);
        assert!(c.missing.contains(&"DELETE /users/{id}".to_string()));
    }

    #[test]
    fn coverage_uses_run_results_not_masked_urls() {
        let s = spec();
        // URL disamarkan (nilai baris data set) tidak lagi cocok dengan spec,
        // tetapi hasil kontrak saat run tetap dipakai.
        let mut masked = StepResult {
            method: "GET".into(),
            url: "http://h/[row value]/users/1".into(),
            status: 200,
            ..Default::default()
        };
        masked.contract = check_response(
            &s,
            "GET",
            "http://h/v1/users/1",
            &resp(200, "application/json", r#"{"id":1}"#),
        );
        let c = coverage(&s, &[masked]);
        assert_eq!(c.exercised, ["GET /users/{id}"]);
        assert!(c.undocumented.is_empty(), "{c:?}");
        // Dokumen tidak terbaca setelah run: disebut, bukan dibuang.
        let gone = ContractRef {
            spec_path: "/nonexistent/tabular-openapi.yaml".into(),
            enforce: true,
        };
        let c = coverage_for(Some(&gone), None, &[]).unwrap();
        assert!(
            c.error
                .as_deref()
                .is_some_and(|e| e.contains("could not be read")),
            "{c:?}"
        );
        assert!(coverage_for(None, None, &[]).is_none());
    }

    #[test]
    fn unresolved_response_ref_fails_the_status() {
        let s = crate::openapi_spec::parse(
            r##"{"openapi":"3.0.0","paths":{"/a":{"get":{"responses":{
              "200":{"$ref":"other.yaml#/responses/Ok"}}}}}}"##,
        )
        .unwrap();
        let r = check_response(&s, "GET", "/a", &resp(200, "application/json", "{}"));
        let f = failed(&r);
        assert_eq!(f.len(), 1, "{r:?}");
        assert_eq!(f[0].0, TARGET_STATUS);
        assert!(f[0].1.contains("cannot be resolved"), "{}", f[0].1);
    }

    #[test]
    fn write_only_required_is_skipped_in_responses() {
        let s = crate::openapi_spec::parse(
            r##"{"openapi":"3.0.0","paths":{"/u":{"get":{"responses":{
              "200":{"description":"ok","content":{"application/json":{"schema":{
                "type":"object","required":["id","password"],
                "properties":{"id":{"type":"integer"},
                  "password":{"$ref":"#/components/schemas/Secret"}}}}}}}}}},
              "components":{"schemas":{"Secret":{"type":"string","writeOnly":true}}}}"##,
        )
        .unwrap();
        let ok = check_response(
            &s,
            "GET",
            "/u",
            &resp(200, "application/json", r#"{"id":1}"#),
        );
        assert!(ok.iter().all(|r| r.passed), "{ok:?}");
        let bad = check_response(&s, "GET", "/u", &resp(200, "application/json", "{}"));
        assert_eq!(failed(&bad).len(), 1, "{bad:?}");
    }

    #[test]
    fn skipped_prefix_is_named() {
        let s = crate::openapi_spec::parse(
            r#"{"openapi":"3.0.0","paths":{"/users/{id}":{"get":{"responses":{"200":{"description":"ok"}}}}}}"#,
        )
        .unwrap();
        let r = check_response(&s, "GET", "http://h/gw/users/1", &resp(200, "", ""));
        assert!(r[0].passed, "{r:?}");
        assert!(
            r[0].actual
                .as_deref()
                .unwrap_or("")
                .contains("skipping the prefix /gw"),
            "{r:?}"
        );
    }
}
