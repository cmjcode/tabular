//! Renderer PDF untuk [`ApiDoc`], memakai penulis PDF bersama
//! (`crate::pdf_writer`) yang juga dipakai laporan Security Audit.
//!
//! Karakter di luar WinAnsi (CJK, emoji) menjadi `?`, tidak pernah panik.

use super::markdown::{EMPTY_NOTE, date_of, section_title, var_value};
use super::model::{ApiDoc, DocEndpoint};
use crate::pdf_writer::{
    CONTENT_W, DocMeta, Font, INK, Layout, MARGIN, MONO_FILL, PAGE, Page, Rgb, WHITE, fit,
    stamp_header_footer, wrap, write_document,
};

const COVER_BAND: Rgb = (0.09, 0.20, 0.33);
/// Baris maksimum per blok kode (body atau contoh respons).
const MAX_CODE_LINES: usize = 60;

fn cover(l: &mut Layout, doc: &ApiDoc) {
    l.pages.push(Page {
        ops: Vec::new(),
        cover: true,
        size: None,
    });
    let band = PAGE.1 / 3.0;
    l.rect(0.0, PAGE.1 - band, PAGE.0, band, COVER_BAND);
    l.text(
        MARGIN,
        PAGE.1 - 150.0,
        Font::Bold,
        28.0,
        WHITE,
        &fit(&doc.title, Font::Bold, 28.0, CONTENT_W),
    );
    l.text(
        MARGIN,
        PAGE.1 - 180.0,
        Font::Regular,
        16.0,
        WHITE,
        "API documentation",
    );
    let mut y = PAGE.1 - band - 50.0;
    for line in [
        format!("Generated: {}", date_of(&doc.generated_at)),
        format!(
            "Environment: {}",
            doc.environment.as_deref().unwrap_or("none")
        ),
        format!("Endpoints: {}", doc.endpoint_count),
        "Prepared with Tabular".to_string(),
    ] {
        l.text(
            MARGIN,
            y,
            Font::Regular,
            11.0,
            INK,
            &fit(&line, Font::Regular, 11.0, CONTENT_W),
        );
        y -= 18.0;
    }
}

/// Blok Courier berlatar abu, dibungkus selebar halaman.
fn code_block(l: &mut Layout, text: &str) {
    const SIZE: f32 = 8.0;
    const LEAD: f32 = 10.0;
    let mut lines = wrap(text, Font::Mono, SIZE, CONTENT_W - 12.0);
    if lines.len() > MAX_CODE_LINES {
        lines.truncate(MAX_CODE_LINES);
        lines.push("\u{2026} (truncated)".to_string());
    }
    l.gap(2.0);
    for line in &lines {
        l.ensure(LEAD);
        let top = l.y;
        l.rect(MARGIN, top - LEAD, CONTENT_W, LEAD, MONO_FILL);
        l.text(MARGIN + 6.0, top - SIZE, Font::Mono, SIZE, INK, line);
        l.y -= LEAD;
    }
    l.gap(8.0);
}

fn label(l: &mut Layout, text: &str) {
    l.paragraph(text, Font::Bold, 9.5, 13.0, 0.0);
}

fn pairs(l: &mut Layout, title: &str, rows: &[(String, String)]) {
    if rows.is_empty() {
        return;
    }
    label(l, title);
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|(k, v)| vec![k.clone(), v.clone()])
        .collect();
    l.table(
        &[CONTENT_W * 0.35, CONTENT_W * 0.65],
        &["Name", "Value"],
        &rows,
    );
}

fn endpoint(l: &mut Layout, ep: &DocEndpoint) {
    l.subheading(&fit(
        &format!("{} {}", ep.method, ep.path),
        Font::Bold,
        11.0,
        CONTENT_W,
    ));
    if !ep.name.trim().is_empty() && ep.name.trim() != ep.path {
        l.paragraph(ep.name.trim(), Font::Regular, 9.5, 13.0, 0.0);
    }
    if !ep.description.trim().is_empty() {
        l.body(ep.description.trim());
    }
    if !ep.url.is_empty() {
        l.paragraph(&format!("URL: {}", ep.url), Font::Mono, 8.5, 12.0, 0.0);
    }
    l.paragraph(&format!("Auth: {}", ep.auth), Font::Regular, 9.5, 13.0, 0.0);
    l.gap(4.0);
    pairs(l, "Query parameters", &ep.params);
    pairs(l, "Headers", &ep.headers);
    if let Some(body) = &ep.body {
        label(l, &format!("Request body ({})", body.kind));
        code_block(l, &body.content);
    }
    for ex in &ep.examples {
        label(l, &format!("Example: {} {}", ex.status, ex.name));
        code_block(l, &ex.body);
    }
    if !ep.flows.is_empty() {
        l.paragraph(
            &format!("Used in flows: {}", ep.flows.join(", ")),
            Font::Regular,
            9.0,
            12.0,
            0.0,
        );
    }
    if !ep.tables.is_empty() {
        l.paragraph(
            &format!("Tables: {}", ep.tables.join(", ")),
            Font::Regular,
            9.0,
            12.0,
            0.0,
        );
    }
    if let Some(src) = &ep.source {
        l.paragraph(&format!("Source: {src}"), Font::Mono, 8.5, 12.0, 0.0);
    }
    l.gap(6.0);
}

fn layout(doc: &ApiDoc) -> Vec<Page> {
    let mut l = Layout::new();
    cover(&mut l, doc);
    l.new_page();
    if !doc.summary.is_empty() {
        l.heading("Overview", false);
        l.body(&doc.summary);
    }
    if doc.endpoint_count == 0 {
        l.body(EMPTY_NOTE);
    } else {
        if !doc.servers.is_empty() {
            l.heading("Servers", false);
            let rows: Vec<Vec<String>> = doc
                .servers
                .iter()
                .map(|s| vec![s.name.clone(), s.base_url.clone()])
                .collect();
            l.table(
                &[CONTENT_W * 0.35, CONTENT_W * 0.65],
                &["Name", "Base URL"],
                &rows,
            );
        }
        if !doc.variables.is_empty() {
            l.heading("Variables", false);
            let rows: Vec<Vec<String>> = doc
                .variables
                .iter()
                .map(|v| vec![v.name.clone(), var_value(&v.value).to_string()])
                .collect();
            l.table(
                &[CONTENT_W * 0.35, CONTENT_W * 0.65],
                &["Name", "Value"],
                &rows,
            );
        }
        if !doc.flows.is_empty() {
            l.heading("Business flows", false);
            for flow in &doc.flows {
                l.subheading(&fit(&flow.title, Font::Bold, 11.0, CONTENT_W));
                if !flow.why.trim().is_empty() {
                    l.body(flow.why.trim());
                }
                for (i, step) in flow.steps.iter().enumerate() {
                    let mut line = format!("{}. {} {}", i + 1, step.method, step.path);
                    if !step.purpose.trim().is_empty() {
                        line.push_str(": ");
                        line.push_str(step.purpose.trim());
                    }
                    l.paragraph(&line, Font::Regular, 9.5, 13.0, 8.0);
                }
                l.gap(4.0);
            }
        }
        for section in doc.sections.iter().filter(|s| !s.endpoints.is_empty()) {
            l.heading(section_title(&section.path), false);
            if !section.description.trim().is_empty() {
                l.body(section.description.trim());
            }
            for ep in &section.endpoints {
                endpoint(&mut l, ep);
            }
        }
    }
    let date = date_of(&doc.generated_at).to_string();
    stamp_header_footer(&mut l.pages, &doc.title, &date, "Generated by Tabular");
    l.pages
}

fn meta(doc: &ApiDoc) -> DocMeta {
    DocMeta {
        title: doc.title.clone(),
    }
}

/// Render dokumen sebagai PDF 1.4 (content stream terkompresi).
pub fn render(doc: &ApiDoc) -> Vec<u8> {
    write_document(&layout(doc), &meta(doc), true)
}

/// Sama dengan [`render`] tanpa kompresi, supaya tes bisa membaca teksnya.
#[cfg(test)]
pub(crate) fn render_uncompressed(doc: &ApiDoc) -> Vec<u8> {
    write_document(&layout(doc), &meta(doc), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_docs::build;
    use crate::api_docs::model::tests::{inputs, req};
    use crate::http_collection::HttpWorkspace;
    use crate::models::structs::HttpMethod;

    fn count_pages(pdf: &[u8]) -> usize {
        let text = String::from_utf8_lossy(pdf);
        text.split("/Count ")
            .nth(1)
            .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    #[test]
    fn api_pdf_opens_and_paginates() {
        let ws = HttpWorkspace {
            id: "ws".into(),
            name: "Shop".into(),
            requests: (0..40)
                .map(|i| {
                    let mut r = req(
                        &format!("r{i}"),
                        HttpMethod::GET,
                        &format!("https://api.test/items/{i}"),
                    );
                    r.description = "Returns one item with all of its fields.".into();
                    r
                })
                .collect(),
            ..Default::default()
        };
        let pdf = render(&build(&inputs(Some(&ws), None, None)));
        assert!(pdf.starts_with(b"%PDF-1.4"));
        assert!(pdf.ends_with(b"%%EOF\n") || pdf.ends_with(b"%%EOF"));
        assert!(count_pages(&pdf) >= 2, "{}", count_pages(&pdf));
        let empty = render(&build(&inputs(None, None, None)));
        assert!(count_pages(&empty) >= 2);
        let text = String::from_utf8_lossy(&render_uncompressed(&build(&inputs(None, None, None))))
            .into_owned();
        assert!(text.contains("This collection has no requests yet."));
    }

    #[test]
    fn pdf_handles_any_script() {
        let mut r = req("cjk", HttpMethod::POST, "https://api.test/\u{6CE8}\u{6587}");
        r.name = "\u{6CE8}\u{6587}\u{3092}\u{4F5C}\u{308B} \u{1F680}".into();
        r.description = "\u{0645}\u{0631}\u{062D}\u{0628}\u{0627} \u{1F600} (paren) \\ back".into();
        r.examples = vec![crate::http_collection::SavedExample {
            id: "e".into(),
            name: "\u{1F600}".into(),
            status: 200,
            body: "x\n".repeat(200),
            ..Default::default()
        }];
        let ws = HttpWorkspace {
            id: "ws".into(),
            requests: vec![r],
            ..Default::default()
        };
        let doc = build(&inputs(Some(&ws), None, None));
        let pdf = render_uncompressed(&doc);
        let text = String::from_utf8_lossy(&pdf).into_owned();
        assert!(text.contains("\\(paren\\)"));
        assert!(text.contains("\\(truncated\\)"));
        assert!(render(&doc).ends_with(b"%%EOF\n") || render(&doc).ends_with(b"%%EOF"));
    }
}
