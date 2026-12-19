//! Renderer Markdown untuk [`ApiDoc`].
//!
//! Sel tabel meng-escape `|` dan baris baru; blok kode memakai fence yang
//! lebih panjang dari deretan backtick terpanjang di isinya, jadi teks dari
//! collection tidak bisa keluar dari struktur dokumen.

use std::fmt::Write as _;

use super::model::{ApiDoc, DocEndpoint, DocVarValue};

/// Teks catatan untuk collection tanpa request.
pub const EMPTY_NOTE: &str = "This collection has no requests yet.";

/// Fence backtick satu lebih panjang dari deretan terpanjang (minimal 3).
pub(crate) fn fence_for(content: &str) -> String {
    let mut longest = 0;
    let mut run = 0;
    for c in content.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    "`".repeat((longest + 1).max(3))
}

/// Isi sel tabel: `|` di-escape, baris baru menjadi spasi.
fn cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace(['\r', '\n'], " ")
}

/// Teks satu baris di luar tabel (judul): baris baru menjadi spasi.
fn inline(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// Kode inline dengan backtick yang cukup panjang.
fn code(text: &str) -> String {
    let text = inline(text);
    let mut longest = 0;
    let mut run = 0;
    for c in text.chars() {
        if c == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    let ticks = "`".repeat(longest + 1);
    if longest > 0 {
        format!("{ticks} {text} {ticks}")
    } else {
        format!("`{text}`")
    }
}

fn fenced(out: &mut String, language: &str, content: &str) {
    let fence = fence_for(content);
    let _ = writeln!(out, "{fence}{language}");
    out.push_str(content);
    if !content.ends_with('\n') {
        out.push('\n');
    }
    let _ = writeln!(out, "{fence}\n");
}

/// Tanggal (YYYY-MM-DD) dari RFC 3339.
pub(crate) fn date_of(generated_at: &str) -> &str {
    generated_at.get(..10).unwrap_or(generated_at)
}

/// Judul bagian; root collection menjadi "General".
pub(crate) fn section_title(path: &str) -> &str {
    if path.is_empty() { "General" } else { path }
}

/// Teks nilai variabel menurut D2.
pub(crate) fn var_value(v: &DocVarValue) -> &str {
    match v {
        DocVarValue::Value(s) => s,
        DocVarValue::Secret => "secret",
        DocVarValue::NotSet => "not set",
    }
}

fn pairs_table(out: &mut String, title: &str, rows: &[(String, String)]) {
    if rows.is_empty() {
        return;
    }
    let _ = writeln!(out, "**{title}**\n\n| Name | Value |\n| --- | --- |");
    for (k, v) in rows {
        let _ = writeln!(out, "| {} | {} |", cell(k), cell(v));
    }
    out.push('\n');
}

fn endpoint(out: &mut String, ep: &DocEndpoint) {
    let _ = writeln!(out, "### {} {}\n", ep.method, inline(&ep.path));
    let _ = writeln!(out, "<a id=\"{}\"></a>\n", ep.anchor);
    if !ep.name.trim().is_empty() && ep.name.trim() != ep.path {
        let _ = writeln!(out, "*{}*\n", inline(ep.name.trim()));
    }
    if !ep.description.trim().is_empty() {
        let _ = writeln!(out, "{}\n", ep.description.trim());
    }
    if !ep.url.is_empty() {
        let _ = writeln!(out, "**URL:** {}\n", code(&ep.url));
    }
    let _ = writeln!(out, "**Auth:** {}\n", inline(&ep.auth));
    pairs_table(out, "Query parameters", &ep.params);
    pairs_table(out, "Headers", &ep.headers);
    if let Some(body) = &ep.body {
        let _ = writeln!(out, "**Request body ({})**\n", body.kind);
        fenced(out, body.language, &body.content);
    }
    if !ep.examples.is_empty() {
        out.push_str("**Examples**\n\n");
        for ex in &ep.examples {
            let _ = writeln!(out, "{} {}\n", ex.status, inline(&ex.name));
            let lang = match ex.content_type.as_deref() {
                Some(ct) if ct.contains("json") => "json",
                Some(ct) if ct.contains("xml") => "xml",
                Some(ct) if ct.contains("html") => "html",
                _ => "",
            };
            fenced(out, lang, &ex.body);
        }
    }
    if !ep.flows.is_empty() {
        let flows: Vec<String> = ep.flows.iter().map(|f| inline(f)).collect();
        let _ = writeln!(out, "**Used in flows:** {}\n", flows.join(", "));
    }
    if !ep.tables.is_empty() {
        let tables: Vec<String> = ep.tables.iter().map(|t| code(t)).collect();
        let _ = writeln!(out, "**Tables:** {}\n", tables.join(", "));
    }
    if let Some(src) = &ep.source {
        let _ = writeln!(out, "**Source:** {}\n", code(src));
    }
}

/// Render dokumen sebagai Markdown (CommonMark + tabel GFM).
pub fn to_markdown(doc: &ApiDoc) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", inline(&doc.title));
    let _ = writeln!(
        out,
        "Generated {} \u{00B7} Environment: {} \u{00B7} {} endpoints\n",
        date_of(&doc.generated_at),
        doc.environment
            .as_deref()
            .map(inline)
            .unwrap_or_else(|| "none".into()),
        doc.endpoint_count
    );
    if !doc.summary.is_empty() {
        let _ = writeln!(out, "{}\n", doc.summary);
    }
    if doc.endpoint_count == 0 {
        let _ = writeln!(out, "{EMPTY_NOTE}");
        return out;
    }
    if !doc.servers.is_empty() {
        out.push_str("## Servers\n\n| Name | Base URL |\n| --- | --- |\n");
        for s in &doc.servers {
            let _ = writeln!(out, "| {} | {} |", cell(&s.name), cell(&s.base_url));
        }
        out.push('\n');
    }
    if !doc.variables.is_empty() {
        out.push_str("## Variables\n\n| Name | Value |\n| --- | --- |\n");
        for v in &doc.variables {
            let _ = writeln!(out, "| {} | {} |", cell(&v.name), cell(var_value(&v.value)));
        }
        out.push('\n');
    }
    if !doc.flows.is_empty() {
        out.push_str("## Business flows\n\n");
        for flow in &doc.flows {
            let _ = writeln!(out, "### {}\n", inline(&flow.title));
            if !flow.why.trim().is_empty() {
                let _ = writeln!(out, "{}\n", flow.why.trim());
            }
            for (i, step) in flow.steps.iter().enumerate() {
                let label = format!("{} {}", step.method, inline(&step.path))
                    .replace('[', "\\[")
                    .replace(']', "\\]");
                let link = match &step.anchor {
                    Some(a) => format!("[{label}](#{a})"),
                    None => label,
                };
                if step.purpose.trim().is_empty() {
                    let _ = writeln!(out, "{}. {link}", i + 1);
                } else {
                    let _ = writeln!(out, "{}. {link}: {}", i + 1, inline(step.purpose.trim()));
                }
            }
            out.push('\n');
        }
    }
    for section in doc.sections.iter().filter(|s| !s.endpoints.is_empty()) {
        let _ = writeln!(out, "## {}\n", inline(section_title(&section.path)));
        if !section.description.trim().is_empty() {
            let _ = writeln!(out, "{}\n", section.description.trim());
        }
        for ep in &section.endpoints {
            endpoint(&mut out, ep);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_docs::build;
    use crate::api_docs::model::tests::{inputs, req, sample_ws};
    use crate::http_collection::HttpWorkspace;
    use crate::models::structs::{HttpBodyType, HttpMethod};

    #[test]
    fn markdown_structure() {
        let ws = HttpWorkspace {
            id: "ws".into(),
            name: "Shop".into(),
            requests: vec![
                req("list", HttpMethod::GET, "https://api.test/users"),
                req("create", HttpMethod::POST, "https://api.test/users"),
            ],
            ..Default::default()
        };
        let md = to_markdown(&build(&inputs(Some(&ws), None, None)));
        let order = [
            "# Shop API",
            "Generated 2026-12-18 \u{00B7} Environment: none \u{00B7} 2 endpoints",
            "## Servers",
            "## General",
            "### GET /users",
            "<a id=\"get-users\"></a>",
            "**Auth:** None",
            "### POST /users",
        ];
        let mut at = 0;
        for h in order {
            let found = md[at..].find(h);
            assert!(found.is_some(), "missing {h} after {at}:\n{md}");
            at += found.unwrap_or_default() + h.len();
        }
        assert!(!md.contains(EMPTY_NOTE));
        // Folder tanpa request tidak muncul; folder berisi request muncul.
        let md = to_markdown(&build(&inputs(Some(&sample_ws()), None, None)));
        assert!(md.contains("## Orders / Refunds"));
        assert!(md.contains("## Variables"));
        assert!(md.contains("| base_url | not set |"));
    }

    #[test]
    fn markdown_tables_and_fences_are_safe() {
        let mut r = req("x", HttpMethod::POST, "https://api.test/x");
        r.headers = vec![("X-Mode".into(), "a|b".into(), true)];
        r.body_type = HttpBodyType::OtherText;
        r.body_text = "before\n```\nnot code\n```\nafter".into();
        let ws = HttpWorkspace {
            id: "ws".into(),
            requests: vec![r],
            ..Default::default()
        };
        let md = to_markdown(&build(&inputs(Some(&ws), None, None)));
        assert!(md.contains("| X-Mode | a\\|b |"), "{md}");
        assert!(md.contains("````\nbefore\n```\nnot code"), "{md}");
        assert!(md.contains("after\n````\n"), "{md}");
        assert_eq!(fence_for("no ticks"), "```");
        assert_eq!(fence_for("a `` b ````` c"), "``````");
    }

    #[test]
    fn empty_doc_note() {
        let md = to_markdown(&build(&inputs(None, None, None)));
        assert!(md.starts_with("# Shop API\n"));
        assert!(md.contains(EMPTY_NOTE));
        assert!(!md.contains("## "));
    }
}
