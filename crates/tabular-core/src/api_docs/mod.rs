//! Dokumentasi API otomatis (Wave 7D).
//!
//! Headless: `model` menyusun satu [`ApiDoc`] dari collection HTTP project,
//! contoh respons, business flow, dan nilai environment yang tidak rahasia.
//! `redact` satu-satunya tempat yang memutuskan apa yang boleh tampil. Semua
//! renderer (Markdown, HTML, PDF, JSON) membaca `ApiDoc` yang sama.

pub mod cli;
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

/// Salinan milik sendiri dari bahan dokumen, aman dibawa ke job latar
/// belakang (UI) atau dipakai CLI. Environment tidak pernah memuat nilai
/// rahasia: pemanggil mengosongkannya (lihat [`OwnedDocInputs::scrub_env`]).
#[derive(Debug, Clone)]
pub struct OwnedDocInputs {
    pub project_name: String,
    pub project_id: Option<String>,
    pub workspace: Option<crate::http_collection::HttpWorkspace>,
    pub env: Option<crate::project::ProjectEnv>,
    pub include_flows: bool,
    pub include_examples: bool,
}

impl OwnedDocInputs {
    /// Kosongkan nilai variabel rahasia dan draft secret di memori (D1).
    pub fn scrub_env(env: &mut crate::project::ProjectEnv) {
        for v in &mut env.variables {
            v.pending_secret = None;
            if v.secret {
                v.value.clear();
            }
        }
    }

    /// Susun dokumen dengan set business flow yang sudah dimuat.
    pub fn build_with(&self, flows: Option<&crate::business_flows::BusinessFlowSet>) -> ApiDoc {
        let flows = if self.include_flows { flows } else { None };
        let mut doc = build(&DocInputs {
            project_name: &self.project_name,
            workspace: self.workspace.as_ref(),
            flows,
            env: self.env.as_ref(),
            now: chrono::Utc::now(),
        });
        if !self.include_examples {
            for ep in doc.sections.iter_mut().flat_map(|s| s.endpoints.iter_mut()) {
                ep.examples.clear();
            }
        }
        doc
    }

    /// Susun dokumen; business flow project dibaca dari disk, jadi hanya
    /// dipanggil dari job latar belakang atau CLI.
    pub fn build(&self) -> ApiDoc {
        let flows = match (&self.project_id, self.include_flows) {
            (Some(pid), true) => Some(crate::business_flows::load_set(pid)),
            _ => None,
        };
        self.build_with(flows.as_ref())
    }
}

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
