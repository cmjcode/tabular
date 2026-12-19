//! Renderer HTML untuk [`ApiDoc`]: satu berkas mandiri.
//!
//! CSS inline saja, tanpa JavaScript dan tanpa resource luar (bisa dibuka
//! offline dan aman dilampirkan ke tiket). Semua teks dinamis lewat
//! `security_audit::report::escape_html`; anchor berasal dari `anchor_for`
//! (ASCII `[a-z0-9-]`) jadi aman di `id`/`href`.

use std::fmt::Write as _;

use super::markdown::{EMPTY_NOTE, date_of, section_title, var_value};
use super::model::{ApiDoc, DocEndpoint};
use crate::security_audit::report::escape_html as esc;

/// Warna badge per method.
pub(crate) fn method_color(method: &str) -> &'static str {
    match method {
        "GET" => "#2e7d32",
        "POST" => "#1565c0",
        "PUT" => "#ef6c00",
        "PATCH" => "#6a1b9a",
        "DELETE" => "#c62828",
        _ => "#546e7a",
    }
}

const CSS: &str = r#"
:root { --bg: #ffffff; --fg: #1f2328; --muted: #59636e; --line: #d1d9e0; --code: #f6f8fa; --side: #f6f8fa; }
@media (prefers-color-scheme: dark) {
  :root { --bg: #0d1117; --fg: #e6edf3; --muted: #9198a1; --line: #3d444d; --code: #151b23; --side: #010409; }
}
* { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--fg); font: 15px/1.55 -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; }
.layout { display: flex; min-height: 100vh; }
nav { width: 300px; flex: none; position: sticky; top: 0; align-self: flex-start; height: 100vh; overflow-y: auto; padding: 20px 16px; background: var(--side); border-right: 1px solid var(--line); font-size: 13px; }
nav h2 { font-size: 12px; text-transform: uppercase; letter-spacing: .04em; color: var(--muted); margin: 16px 0 6px; }
nav ul { list-style: none; margin: 0; padding: 0; }
nav li { margin: 2px 0; }
nav a { color: var(--fg); text-decoration: none; display: block; padding: 2px 4px; border-radius: 4px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
nav a:hover { background: var(--line); }
main { flex: 1; min-width: 0; max-width: 980px; padding: 28px 40px 80px; }
h1 { margin: 0 0 4px; font-size: 28px; }
h2 { margin: 36px 0 12px; padding-bottom: 6px; border-bottom: 1px solid var(--line); font-size: 22px; }
h3 { margin: 28px 0 8px; font-size: 17px; display: flex; gap: 8px; align-items: center; flex-wrap: wrap; }
.meta, .muted { color: var(--muted); }
.badge { display: inline-block; min-width: 54px; padding: 1px 6px; border-radius: 4px; color: #fff; font: 600 11px/1.6 ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; text-align: center; }
nav .badge { min-width: 46px; margin-right: 6px; font-size: 10px; }
.path { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; }
.endpoint { border-top: 1px solid var(--line); padding-top: 4px; }
table { border-collapse: collapse; width: 100%; margin: 8px 0 16px; font-size: 13px; }
th, td { border: 1px solid var(--line); padding: 4px 8px; text-align: left; vertical-align: top; word-break: break-word; }
th { background: var(--code); }
pre { background: var(--code); border: 1px solid var(--line); border-radius: 6px; padding: 10px 12px; overflow-x: auto; font-size: 12.5px; white-space: pre-wrap; word-break: break-word; }
code { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 12.5px; }
.label { font-weight: 600; }
ol.flow li { margin: 3px 0; }
@media print {
  .layout { display: block; }
  nav { position: static; width: auto; height: auto; border: none; page-break-after: always; }
  main { max-width: none; padding: 0; }
  pre { white-space: pre-wrap; }
  .endpoint { page-break-inside: avoid; }
}
"#;

fn badge(method: &str) -> String {
    format!(
        "<span class=\"badge\" style=\"background:{}\">{}</span>",
        method_color(method),
        esc(method)
    )
}

fn pairs_table(out: &mut String, title: &str, rows: &[(String, String)]) {
    if rows.is_empty() {
        return;
    }
    let _ = write!(
        out,
        "<p class=\"label\">{title}</p><table><tr><th>Name</th><th>Value</th></tr>"
    );
    for (k, v) in rows {
        let _ = write!(
            out,
            "<tr><td><code>{}</code></td><td><code>{}</code></td></tr>",
            esc(k),
            esc(v)
        );
    }
    out.push_str("</table>\n");
}

fn endpoint(out: &mut String, ep: &DocEndpoint) {
    let _ = write!(
        out,
        "<section class=\"endpoint\" id=\"{}\"><h3>{} <span class=\"path\">{}</span></h3>\n",
        ep.anchor,
        badge(&ep.method),
        esc(&ep.path)
    );
    if !ep.name.trim().is_empty() && ep.name.trim() != ep.path {
        let _ = writeln!(out, "<p class=\"muted\">{}</p>", esc(ep.name.trim()));
    }
    if !ep.description.trim().is_empty() {
        let _ = writeln!(
            out,
            "<p>{}</p>",
            esc(ep.description.trim()).replace('\n', "<br>")
        );
    }
    if !ep.url.is_empty() {
        let _ = writeln!(
            out,
            "<p><span class=\"label\">URL:</span> <code>{}</code></p>",
            esc(&ep.url)
        );
    }
    let _ = writeln!(
        out,
        "<p><span class=\"label\">Auth:</span> {}</p>",
        esc(&ep.auth)
    );
    pairs_table(out, "Query parameters", &ep.params);
    pairs_table(out, "Headers", &ep.headers);
    if let Some(body) = &ep.body {
        let _ = writeln!(
            out,
            "<p class=\"label\">Request body ({})</p><pre><code>{}</code></pre>",
            esc(&body.kind),
            esc(&body.content)
        );
    }
    if !ep.examples.is_empty() {
        out.push_str("<p class=\"label\">Examples</p>\n");
        for ex in &ep.examples {
            let ct = ex
                .content_type
                .as_deref()
                .map(|c| format!(" <span class=\"muted\">{}</span>", esc(c)))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "<p><code>{}</code> {}{ct}</p><pre><code>{}</code></pre>",
                ex.status,
                esc(&ex.name),
                esc(&ex.body)
            );
        }
    }
    if !ep.flows.is_empty() {
        let flows: Vec<String> = ep.flows.iter().map(|f| esc(f)).collect();
        let _ = writeln!(
            out,
            "<p><span class=\"label\">Used in flows:</span> {}</p>",
            flows.join(", ")
        );
    }
    if !ep.tables.is_empty() {
        let tables: Vec<String> = ep
            .tables
            .iter()
            .map(|t| format!("<code>{}</code>", esc(t)))
            .collect();
        let _ = writeln!(
            out,
            "<p><span class=\"label\">Tables:</span> {}</p>",
            tables.join(", ")
        );
    }
    if let Some(src) = &ep.source {
        let _ = writeln!(
            out,
            "<p><span class=\"label\">Source:</span> <code>{}</code></p>",
            esc(src)
        );
    }
    out.push_str("</section>\n");
}

fn toc(out: &mut String, doc: &ApiDoc) {
    out.push_str("<nav>\n");
    if !doc.flows.is_empty() {
        out.push_str(
            "<h2>Overview</h2><ul><li><a href=\"#business-flows\">Business flows</a></li></ul>\n",
        );
    }
    for (i, section) in doc
        .sections
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.endpoints.is_empty())
    {
        let _ = write!(
            out,
            "<h2><a href=\"#section-{}\">{}</a></h2><ul>",
            i + 1,
            esc(section_title(&section.path))
        );
        for ep in &section.endpoints {
            let _ = write!(
                out,
                "<li><a href=\"#{}\" title=\"{}\">{}<span class=\"path\">{}</span></a></li>",
                ep.anchor,
                esc(&ep.name),
                badge(&ep.method),
                esc(&ep.path)
            );
        }
        out.push_str("</ul>\n");
    }
    out.push_str("</nav>\n");
}

/// Render dokumen sebagai satu berkas HTML mandiri.
pub fn to_html(doc: &ApiDoc) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"generator\" content=\"Tabular\">\n<title>{}</title>\n<style>{CSS}</style>\n</head>\n<body>\n<div class=\"layout\">\n",
        esc(&doc.title)
    );
    if doc.endpoint_count > 0 {
        toc(&mut out, doc);
    }
    out.push_str("<main>\n");
    let _ = writeln!(out, "<h1>{}</h1>", esc(&doc.title));
    let _ = writeln!(
        out,
        "<p class=\"meta\">Generated {} \u{00B7} Environment: {} \u{00B7} {} endpoints</p>",
        esc(date_of(&doc.generated_at)),
        esc(doc.environment.as_deref().unwrap_or("none")),
        doc.endpoint_count
    );
    if !doc.summary.is_empty() {
        let _ = writeln!(out, "<p>{}</p>", esc(&doc.summary).replace('\n', "<br>"));
    }
    if doc.endpoint_count == 0 {
        let _ = writeln!(out, "<p>{EMPTY_NOTE}</p>");
    } else {
        if !doc.servers.is_empty() {
            out.push_str("<h2>Servers</h2><table><tr><th>Name</th><th>Base URL</th></tr>");
            for s in &doc.servers {
                let _ = write!(
                    out,
                    "<tr><td>{}</td><td><code>{}</code></td></tr>",
                    esc(&s.name),
                    esc(&s.base_url)
                );
            }
            out.push_str("</table>\n");
        }
        if !doc.variables.is_empty() {
            out.push_str("<h2>Variables</h2><table><tr><th>Name</th><th>Value</th></tr>");
            for v in &doc.variables {
                let _ = write!(
                    out,
                    "<tr><td><code>{}</code></td><td>{}</td></tr>",
                    esc(&v.name),
                    esc(var_value(&v.value))
                );
            }
            out.push_str("</table>\n");
        }
        if !doc.flows.is_empty() {
            out.push_str("<h2 id=\"business-flows\">Business flows</h2>\n");
            for flow in &doc.flows {
                let _ = writeln!(out, "<h3>{}</h3>", esc(&flow.title));
                if !flow.why.trim().is_empty() {
                    let _ = writeln!(out, "<p>{}</p>", esc(flow.why.trim()));
                }
                out.push_str("<ol class=\"flow\">");
                for step in &flow.steps {
                    let label = format!(
                        "{} <span class=\"path\">{}</span>",
                        badge(&step.method),
                        esc(&step.path)
                    );
                    let link = match &step.anchor {
                        Some(a) => format!("<a href=\"#{a}\">{label}</a>"),
                        None => label,
                    };
                    let purpose = if step.purpose.trim().is_empty() {
                        String::new()
                    } else {
                        format!(": {}", esc(step.purpose.trim()))
                    };
                    let _ = write!(out, "<li>{link}{purpose}</li>");
                }
                out.push_str("</ol>\n");
            }
        }
        for (i, section) in doc.sections.iter().enumerate() {
            if section.endpoints.is_empty() {
                continue;
            }
            let _ = writeln!(
                out,
                "<h2 id=\"section-{}\">{}</h2>",
                i + 1,
                esc(section_title(&section.path))
            );
            if !section.description.trim().is_empty() {
                let _ = writeln!(out, "<p>{}</p>", esc(section.description.trim()));
            }
            for ep in &section.endpoints {
                endpoint(&mut out, ep);
            }
        }
    }
    out.push_str("</main>\n</div>\n</body>\n</html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api_docs::build;
    use crate::api_docs::model::tests::{inputs, req, sample_ws};
    use crate::http_collection::HttpWorkspace;
    use crate::models::structs::HttpMethod;

    #[test]
    fn html_escapes_everything() {
        let mut r = req("x", HttpMethod::GET, "https://api.test/x");
        r.name = "<script>alert(1)</script>".into();
        r.description = "\"><img src=x onerror=1> see https://evil.test".into();
        r.headers = vec![("X-Note".into(), "</code><script>".into(), true)];
        let ws = HttpWorkspace {
            id: "ws".into(),
            name: "<b>Shop</b>".into(),
            requests: vec![r],
            ..Default::default()
        };
        let html = to_html(&build(&inputs(Some(&ws), None, None)));
        assert!(!html.contains("<script"), "{html}");
        assert!(!html.contains("<img"), "{html}");
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&quot;&gt;&lt;img src=x onerror=1&gt;"));
        assert!(!html.contains("<b>Shop"));
    }

    #[test]
    fn html_is_self_contained() {
        let mut ws = sample_ws();
        ws.requests[0].description = "Docs at https://docs.test".into();
        let html = to_html(&build(&inputs(Some(&ws), None, None)));
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(!html.contains("src=\"http"));
        assert!(!html.contains("href=\"http"));
        assert!(!html.contains("<link"));
        assert!(!html.contains("<script"));
        assert!(!html.contains("@import"));
        assert!(html.contains("prefers-color-scheme: dark"));
        assert!(html.contains("@media print"));
        let empty = to_html(&build(&inputs(None, None, None)));
        assert!(empty.contains(EMPTY_NOTE));
    }

    #[test]
    fn html_toc_links_every_endpoint() {
        let ws = sample_ws();
        let doc = build(&inputs(Some(&ws), None, None));
        let html = to_html(&doc);
        let nav_end = html.find("</nav>").unwrap_or_default();
        let nav = &html[..nav_end];
        for ep in doc.sections.iter().flat_map(|s| &s.endpoints) {
            assert!(
                nav.contains(&format!("href=\"#{}\"", ep.anchor)),
                "{}",
                ep.anchor
            );
            assert!(html.contains(&format!("id=\"{}\"", ep.anchor)));
        }
        assert!(nav.contains("#2e7d32") && nav.contains("#1565c0"));
    }
}
