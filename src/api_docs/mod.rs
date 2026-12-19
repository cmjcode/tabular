//! Dokumentasi API otomatis (Wave 7D).
//!
//! Headless: `model` menyusun satu [`ApiDoc`] dari collection HTTP project,
//! contoh respons, business flow, dan nilai environment yang tidak rahasia.
//! `redact` satu-satunya tempat yang memutuskan apa yang boleh tampil. Semua
//! renderer (Markdown, HTML, PDF, JSON) membaca `ApiDoc` yang sama.

pub mod html;
pub mod markdown;
pub mod model;
pub mod redact;

pub use html::to_html;
pub use markdown::to_markdown;
pub use model::{
    ApiDoc, DocBody, DocEndpoint, DocExample, DocFlow, DocFlowStep, DocInputs, DocSection,
    DocServer, DocVar, DocVarValue, MAX_EXAMPLE_BYTES, anchor_for, build,
};
