//! Dokumentasi API otomatis (Wave 7D).
//!
//! Headless: `model` menyusun satu [`ApiDoc`] dari collection HTTP project,
//! contoh respons, business flow, dan nilai environment yang tidak rahasia.
//! `redact` satu-satunya tempat yang memutuskan apa yang boleh tampil. Semua
//! renderer (Markdown, HTML, PDF, JSON) membaca `ApiDoc` yang sama.

pub mod html;
pub mod markdown;
pub mod model;
pub mod pdf;
pub mod redact;

pub use html::to_html;
pub use markdown::to_markdown;
pub use model::{
    ApiDoc, DocBody, DocEndpoint, DocExample, DocFlow, DocFlowStep, DocInputs, DocSection,
    DocServer, DocVar, DocVarValue, MAX_EXAMPLE_BYTES, anchor_for, build,
};

/// JSON rapi dari dokumen.
pub fn to_json(doc: &ApiDoc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".to_string())
}

/// Format menurut ekstensi path: `.pdf`, `.md`/`.markdown`, `.json`, selain
/// itu HTML (aturan yang sama dengan `security_audit::report::render_for_path`).
pub fn render_for_path(path: &str, doc: &ApiDoc) -> Vec<u8> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => pdf::render(doc),
        "md" | "markdown" => to_markdown(doc).into_bytes(),
        "json" => to_json(doc).into_bytes(),
        _ => to_html(doc).into_bytes(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_docs::model::tests::inputs;
    use crate::api_docs::redact::tests::{SECRETS, secret_fixture};

    #[test]
    fn no_secret_reaches_any_format() {
        let (ws, env) = secret_fixture();
        let doc = build(&inputs(Some(&ws), None, Some(&env)));
        let outputs = [
            ("api.md", render_for_path("api.md", &doc)),
            ("api.html", render_for_path("api.html", &doc)),
            ("api.json", render_for_path("api.json", &doc)),
            ("api.pdf", pdf::render_uncompressed(&doc)),
        ];
        for (name, bytes) in outputs {
            let text = String::from_utf8_lossy(&bytes);
            assert!(text.len() > 100, "{name} is empty");
            for s in SECRETS {
                assert!(!text.contains(s), "{s} leaked into {name}");
            }
        }
    }

    #[test]
    fn render_for_path_picks_the_format() {
        let doc = build(&inputs(None, None, None));
        assert!(render_for_path("a.PDF", &doc).starts_with(b"%PDF-1.4"));
        assert!(render_for_path("a.md", &doc).starts_with(b"# "));
        assert!(render_for_path("a.markdown", &doc).starts_with(b"# "));
        assert!(render_for_path("a.json", &doc).starts_with(b"{"));
        assert!(render_for_path("a.html", &doc).starts_with(b"<!DOCTYPE html>"));
        assert!(render_for_path("noext", &doc).starts_with(b"<!DOCTYPE html>"));
    }
}
