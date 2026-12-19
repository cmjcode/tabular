//! Data dictionary: dokumen skema dari diagram yang terbuka (tabel, kolom,
//! relasi, catatan, endpoint API, proses bisnis) ke Markdown, HTML dan PDF.
//!
//! Headless: hanya membaca `DiagramState` (data yang sudah ada di memori),
//! tanpa `Ui`, database atau jaringan. Dokumen tidak pernah memuat rahasia
//! koneksi: hanya nama koneksi dan nama database. Urutan isi deterministik
//! (diurutkan per nama) supaya dokumen bisa di-diff di git; hanya tanggal
//! pembuatan yang berubah.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::models::structs::{DiagramState, NoteAnchor, RelationOrigin};

/// Opsi dari tab diagram: nama koneksi (label, bukan `ConnectionConfig`) dan database.
#[derive(Clone, Debug, Default, Serialize)]
pub struct DictionaryOptions {
    pub connection_name: Option<String>,
    pub database: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct DictionaryCounts {
    pub tables: usize,
    pub columns: usize,
    pub relations: usize,
    pub groups: usize,
    pub processes: usize,
    pub notes: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct NoteEntry {
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct GroupEntry {
    pub title: String,
    pub tables: Vec<String>,
    pub notes: Vec<NoteEntry>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ColumnEntry {
    pub name: String,
    pub type_name: String,
    /// "PK", "FK", "PK, FK" atau kosong.
    pub key: String,
    pub nullable: Option<bool>,
    /// Tujuan referensi, mis. "users.id".
    pub references: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TableEntry {
    pub name: String,
    pub comment: Option<String>,
    pub groups: Vec<String>,
    pub columns: Vec<ColumnEntry>,
    /// "orders.user_id -> users.id" (tabel ini anak).
    pub references: Vec<String>,
    /// "orders.user_id -> users.id" (tabel ini induk).
    pub referenced_by: Vec<String>,
    pub notes: Vec<NoteEntry>,
    /// "{METHOD} {path}".
    pub endpoints: Vec<String>,
    pub not_in_database: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RelationEntry {
    pub child: String,
    pub child_column: String,
    pub parent: String,
    pub parent_column: String,
    /// "Foreign key", "Inferred", "Manual" atau "Imported".
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ProcessEntry {
    pub title: String,
    pub summary: String,
    /// "1. {title}: {detail}".
    pub steps: Vec<String>,
}

/// Satu dokumen untuk semua format (pola `ReportDoc` Security Audit).
#[derive(Clone, Debug, Default, Serialize)]
pub struct DictionaryDoc {
    /// "Data dictionary: {database}".
    pub title: String,
    /// Koneksi dan database, plus "Subset: …" untuk tab subset.
    pub subtitle: String,
    /// Tanggal panjang, mis. "18 December 2026".
    pub generated_at: String,
    pub counts: DictionaryCounts,
    pub groups: Vec<GroupEntry>,
    pub tables: Vec<TableEntry>,
    pub relations: Vec<RelationEntry>,
    pub processes: Vec<ProcessEntry>,
    /// Peringatan yang ditambahkan renderer (mis. karakter di luar WinAnsi di PDF).
    pub warnings: Vec<String>,
}

/// Teks panah relasi. ASCII supaya tampil sama di PDF (font standar WinAnsi).
fn arrow(child: &str, child_col: &str, parent: &str, parent_col: &str) -> String {
    format!("{child}.{child_col} -> {parent}.{parent_col}")
}

fn origin_label(origin: &RelationOrigin) -> &'static str {
    match origin {
        RelationOrigin::Inferred => "Inferred",
        RelationOrigin::Manual => "Manual",
        RelationOrigin::Imported => "Imported",
    }
}

/// Bangun dokumen dari diagram. `today` dari pemanggil supaya tes deterministik.
pub fn build(
    state: &DiagramState,
    opts: &DictionaryOptions,
    today: chrono::NaiveDate,
) -> DictionaryDoc {
    // Tabel milik database yang di-link tidak ikut: mereka punya diagram sendiri.
    let mut nodes: Vec<_> = state
        .nodes
        .iter()
        .filter(|n| !crate::diagram_links::is_linked_id(&n.id))
        .collect();
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let known: std::collections::HashSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();

    let group_titles: HashMap<&str, &str> = state
        .groups
        .iter()
        .filter(|g| !crate::diagram_links::is_linked_id(&g.id))
        .map(|g| (g.id.as_str(), g.title.as_str()))
        .collect();

    // Relasi: FK dulu, lalu relasi virtual; duplikat (pasangan kolom sama) dibuang.
    let mut relations: Vec<RelationEntry> = Vec::new();
    let mut push_rel = |r: RelationEntry| {
        let dup = relations.iter().any(|x| {
            x.child == r.child
                && x.child_column == r.child_column
                && x.parent == r.parent
                && x.parent_column == r.parent_column
        });
        if !dup {
            relations.push(r);
        }
    };
    for node in &nodes {
        for fk in node
            .foreign_keys
            .iter()
            .filter(|fk| fk.table_name == node.id)
        {
            push_rel(RelationEntry {
                child: fk.table_name.clone(),
                child_column: fk.column_name.clone(),
                parent: fk.referenced_table_name.clone(),
                parent_column: fk.referenced_column_name.clone(),
                kind: "Foreign key".to_string(),
            });
        }
    }
    for v in &state.virtual_relations {
        if !known.contains(v.child.as_str()) && !known.contains(v.parent.as_str()) {
            continue;
        }
        push_rel(RelationEntry {
            child: v.child.clone(),
            child_column: v.child_column.clone(),
            parent: v.parent.clone(),
            parent_column: v.parent_column.clone(),
            kind: origin_label(&v.origin).to_string(),
        });
    }
    relations.sort_by(|a, b| {
        (&a.child, &a.child_column, &a.parent, &a.parent_column).cmp(&(
            &b.child,
            &b.child_column,
            &b.parent,
            &b.parent_column,
        ))
    });

    // Catatan per anchor, urut waktu dibuat.
    let mut notes: Vec<_> = state.notes.iter().collect();
    notes.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
    let note_entry = |n: &crate::models::structs::DiagramNote| NoteEntry {
        title: n.title.clone(),
        body: n.body.clone(),
    };
    let mut table_notes: HashMap<&str, Vec<NoteEntry>> = HashMap::new();
    let mut group_notes: HashMap<&str, Vec<NoteEntry>> = HashMap::new();
    let mut note_count = 0;
    for n in notes.iter().copied() {
        match &n.anchor {
            NoteAnchor::Table(id) if known.contains(id.as_str()) => {
                table_notes
                    .entry(id.as_str())
                    .or_default()
                    .push(note_entry(n));
                note_count += 1;
            }
            NoteAnchor::Group(id) if group_titles.contains_key(id.as_str()) => {
                group_notes
                    .entry(id.as_str())
                    .or_default()
                    .push(note_entry(n));
                note_count += 1;
            }
            _ => {}
        }
    }

    let mut groups_by_title: BTreeMap<String, GroupEntry> = BTreeMap::new();
    for (gid, title) in &group_titles {
        let entry = groups_by_title
            .entry(title.to_string())
            .or_insert_with(|| GroupEntry {
                title: title.to_string(),
                ..Default::default()
            });
        if let Some(ns) = group_notes.remove(gid) {
            entry.notes.extend(ns);
        }
    }

    let mut tables = Vec::with_capacity(nodes.len());
    let mut column_count = 0;
    for node in &nodes {
        // Group: daftar baru `group_ids`, fallback ke `group_id` lama.
        let mut gids: Vec<&str> = node.group_ids.iter().map(String::as_str).collect();
        if gids.is_empty() {
            gids.extend(node.group_id.as_deref());
        }
        let mut groups: Vec<String> = gids
            .iter()
            .filter_map(|gid| group_titles.get(gid).map(|t| t.to_string()))
            .collect();
        groups.sort();
        groups.dedup();
        for g in &groups {
            if let Some(entry) = groups_by_title.get_mut(g) {
                entry.tables.push(node.id.clone());
            }
        }

        // Semua kolom, termasuk yang disembunyikan di tampilan (5C).
        let columns: Vec<ColumnEntry> = node
            .columns
            .iter()
            .map(|name| {
                let meta = node.column_info(name);
                let is_pk = meta.is_some_and(|m| m.is_pk);
                let target = relations
                    .iter()
                    .find(|r| r.child == node.id && r.child_column == *name);
                let key = match (is_pk, target.is_some()) {
                    (true, true) => "PK, FK",
                    (true, false) => "PK",
                    (false, true) => "FK",
                    (false, false) => "",
                };
                ColumnEntry {
                    name: name.clone(),
                    type_name: meta.map(|m| m.type_name.clone()).unwrap_or_default(),
                    key: key.to_string(),
                    nullable: meta.and_then(|m| m.nullable),
                    references: target.map(|r| format!("{}.{}", r.parent, r.parent_column)),
                }
            })
            .collect();
        column_count += columns.len();

        let references = relations
            .iter()
            .filter(|r| r.child == node.id)
            .map(|r| arrow(&r.child, &r.child_column, &r.parent, &r.parent_column))
            .collect();
        let referenced_by = relations
            .iter()
            .filter(|r| r.parent == node.id)
            .map(|r| arrow(&r.child, &r.child_column, &r.parent, &r.parent_column))
            .collect();
        let mut endpoints: Vec<String> = state
            .endpoint_links
            .iter()
            .filter(|e| e.table == node.id)
            .map(|e| {
                format!("{} {}", e.method.trim(), e.path.trim())
                    .trim()
                    .to_string()
            })
            .collect();
        endpoints.sort();
        endpoints.dedup();

        tables.push(TableEntry {
            name: node.id.clone(),
            comment: state
                .table_comments
                .get(&node.id)
                .map(|c| c.trim().to_string())
                .filter(|c| !c.is_empty()),
            groups,
            columns,
            references,
            referenced_by,
            notes: table_notes.remove(node.id.as_str()).unwrap_or_default(),
            endpoints,
            not_in_database: node.detached,
        });
    }
    let groups: Vec<GroupEntry> = groups_by_title
        .into_values()
        .map(|mut g| {
            g.tables.sort();
            g
        })
        .collect();

    let mut processes: Vec<ProcessEntry> = state
        .flow_cards
        .iter()
        .map(|card| ProcessEntry {
            title: crate::diagram_mermaid::flow_title(card),
            summary: card.summary.trim().to_string(),
            steps: card
                .steps
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let (title, detail) = (s.title.trim(), s.detail.trim());
                    if detail.is_empty() {
                        format!("{}. {title}", i + 1)
                    } else {
                        format!("{}. {title}: {detail}", i + 1)
                    }
                })
                .collect(),
        })
        .collect();
    processes.sort_by(|a, b| a.title.cmp(&b.title));

    let database = opts
        .database
        .clone()
        .or_else(|| nodes.iter().find_map(|n| n.database_name.clone()))
        .or_else(|| state.diagram_title.clone())
        .unwrap_or_else(|| "database".to_string());
    let mut subtitle_parts: Vec<String> = Vec::new();
    if let Some(conn) = opts
        .connection_name
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        subtitle_parts.push(format!("Connection: {conn}"));
    }
    subtitle_parts.push(format!("Database: {database}"));
    if let Some(table) = state.scoped_to.as_deref() {
        subtitle_parts.push(format!("Subset: {table} and related tables"));
    }

    DictionaryDoc {
        title: format!("Data dictionary: {database}"),
        subtitle: subtitle_parts.join(" \u{00B7} "),
        generated_at: today.format("%-d %B %Y").to_string(),
        counts: DictionaryCounts {
            tables: tables.len(),
            columns: column_count,
            relations: relations.len(),
            groups: groups.len(),
            processes: processes.len(),
            notes: note_count,
        },
        groups,
        tables,
        relations,
        processes,
        warnings: Vec::new(),
    }
}

// ─── PDF ────────────────────────────────────────────────────────────────────

/// Kalimat peringatan bila ada karakter yang tidak bisa ditulis font standar PDF.
pub const NON_LATIN_WARNING: &str = "Some characters cannot be shown in PDF; use HTML or Markdown.";

/// Lebar kolom tabel kolom (jumlahnya = lebar konten A4, 483 pt).
const COLUMN_WIDTHS: [f32; 5] = [140.0, 110.0, 50.0, 40.0, 143.0];
const RELATION_WIDTHS: [f32; 3] = [200.0, 200.0, 83.0];

/// Ada karakter di luar WinAnsi (akan tercetak `?` di PDF).
fn outside_win_ansi(text: &str) -> bool {
    text.chars().any(|c| {
        c != '?' && !c.is_control() && crate::pdf_writer::to_win_ansi(&c.to_string()) == b"?"
    })
}

fn pdf_notes(notes: &[NoteEntry]) -> Vec<String> {
    notes
        .iter()
        .map(|n| {
            let title = n.title.trim();
            let body = n.body.trim();
            match (title.is_empty(), body.is_empty()) {
                (true, _) => body.to_string(),
                (false, true) => title.to_string(),
                (false, false) => format!("{title}: {body}"),
            }
        })
        .collect()
}

/// Susun halaman PDF (sebelum ditulis); dipakai tes untuk memeriksa tata letak.
pub(crate) fn layout(
    doc: &DictionaryDoc,
    diagram: Option<&crate::pdf_writer::PdfImage>,
) -> Vec<crate::pdf_writer::Page> {
    use crate::pdf_writer::{BOTTOM, CONTENT_W, Font, Layout, MARGIN, Op, fit};
    let mut warnings = doc.warnings.clone();
    if outside_win_ansi(&to_json(doc)) && !warnings.iter().any(|w| w == NON_LATIN_WARNING) {
        warnings.push(NON_LATIN_WARNING.to_string());
    }

    let mut l = Layout::new();
    l.heading(&doc.title, false);
    l.body(&doc.subtitle);
    l.body(&format!("Generated on {}", doc.generated_at));
    l.gap(8.0);
    l.bullets(&summary_lines(doc));
    for w in &warnings {
        l.gap(8.0);
        l.paragraph(w, Font::Bold, 10.0, 14.0, 0.0);
    }

    if let Some(img) = diagram.filter(|i| i.width > 0 && i.height > 0) {
        l.heading("Diagram", true);
        // Skala agar muat di kotak konten, rasio dipertahankan.
        let avail_h = (l.y - BOTTOM).max(1.0);
        let (iw, ih) = (img.width as f32, img.height as f32);
        let scale = (CONTENT_W / iw).min(avail_h / ih);
        let (w, h) = (iw * scale, ih * scale);
        let x = MARGIN + (CONTENT_W - w) / 2.0;
        let y = l.y - h;
        l.ops().push(Op::Image {
            x,
            y,
            w,
            h,
            index: 0,
        });
        l.y = y;
    }

    if !doc.groups.is_empty() {
        l.heading("Groups", true);
        for g in &doc.groups {
            l.subheading(&fit(&g.title, Font::Bold, 11.0, CONTENT_W));
            if g.tables.is_empty() {
                l.body("No tables.");
            } else {
                l.body(&format!("Tables: {}", g.tables.join(", ")));
            }
            if !g.notes.is_empty() {
                l.gap(4.0);
                l.bullets(&pdf_notes(&g.notes));
            }
        }
    }

    l.heading("Tables", true);
    let head = ["Column", "Type", "Key", "Null", "References"];
    for t in &doc.tables {
        l.subheading(&fit(&t.name, Font::Bold, 11.0, CONTENT_W));
        if t.not_in_database {
            l.body("Not in the database (added to the diagram only).");
        }
        if let Some(c) = &t.comment {
            l.body(c);
        }
        if !t.groups.is_empty() {
            l.body(&format!("Groups: {}", t.groups.join(", ")));
        }
        let rows: Vec<Vec<String>> = t
            .columns
            .iter()
            .map(|c| {
                vec![
                    c.name.clone(),
                    c.type_name.clone(),
                    c.key.clone(),
                    null_label(c.nullable).to_string(),
                    c.references.clone().unwrap_or_default(),
                ]
            })
            .collect();
        l.table(&COLUMN_WIDTHS, &head, &rows);
        for (label, items) in [
            ("References", &t.references),
            ("Referenced by", &t.referenced_by),
            ("API endpoints", &t.endpoints),
        ] {
            if !items.is_empty() {
                l.body(&format!("{label}:"));
                l.bullets(items);
            }
        }
        if !t.notes.is_empty() {
            l.body("Notes:");
            l.bullets(&pdf_notes(&t.notes));
        }
    }

    l.heading("Relations", true);
    let rows: Vec<Vec<String>> = doc
        .relations
        .iter()
        .map(|r| {
            vec![
                format!("{}.{}", r.child, r.child_column),
                format!("{}.{}", r.parent, r.parent_column),
                r.kind.clone(),
            ]
        })
        .collect();
    l.table(&RELATION_WIDTHS, &["From", "To", "Kind"], &rows);

    if !doc.processes.is_empty() {
        l.heading("Business processes", true);
        for p in &doc.processes {
            l.subheading(&fit(&p.title, Font::Bold, 11.0, CONTENT_W));
            if !p.summary.is_empty() {
                l.body(&p.summary);
            }
            if !p.steps.is_empty() {
                l.bullets(&p.steps);
            }
        }
    }

    let mut pages = l.pages;
    crate::pdf_writer::stamp_header_footer(
        &mut pages,
        &doc.title,
        &doc.generated_at,
        "Generated by Tabular",
    );
    pages
}

fn render_pdf(
    doc: &DictionaryDoc,
    diagram: Option<&crate::pdf_writer::PdfImage>,
    compress: bool,
) -> Vec<u8> {
    let pages = layout(doc, diagram);
    let images: Vec<crate::pdf_writer::PdfImage> = diagram
        .filter(|i| i.width > 0 && i.height > 0)
        .cloned()
        .into_iter()
        .collect();
    let meta = crate::pdf_writer::DocMeta {
        title: doc.title.clone(),
    };
    crate::pdf_writer::write_document_with_images(&pages, &images, &meta, compress)
}

/// PDF A4 dengan font standar; gambar diagram opsional di halaman tersendiri.
pub fn to_pdf(doc: &DictionaryDoc, diagram: Option<&crate::pdf_writer::PdfImage>) -> Vec<u8> {
    render_pdf(doc, diagram, true)
}

/// Isi berkas menurut ekstensi: .pdf, .md/.markdown, selain itu HTML
/// (pola `security_audit::report::render_for_path`).
pub fn render_for_path(
    path: &str,
    doc: &DictionaryDoc,
    diagram_png: Option<&[u8]>,
    diagram_rgb: Option<&crate::pdf_writer::PdfImage>,
) -> Vec<u8> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match ext.as_str() {
        "pdf" => to_pdf(doc, diagram_rgb),
        "md" | "markdown" => to_markdown(doc).into_bytes(),
        _ => to_html(doc, diagram_png).into_bytes(),
    }
}

/// JSON dokumen (tidak dipakai UI; pintu untuk agent/CLI seperti `report::to_json`).
pub fn to_json(doc: &DictionaryDoc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_default()
}

// ─── Markdown ───────────────────────────────────────────────────────────────

/// Sel tabel Markdown: `|` di-escape, baris baru menjadi `<br>` supaya satu baris.
fn md_cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
}

fn null_label(nullable: Option<bool>) -> &'static str {
    match nullable {
        Some(true) => "Yes",
        Some(false) => "No",
        None => "",
    }
}

/// Anchor unik per tabel: huruf kecil, non-alfanumerik menjadi `-`; slug
/// yang berulang mendapat `-2`, `-3`, … menurut urutan tabel.
fn table_anchors(doc: &DictionaryDoc) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    doc.tables
        .iter()
        .map(|t| {
            let base: String = t
                .name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() {
                        c.to_lowercase().next().unwrap_or(c)
                    } else {
                        '-'
                    }
                })
                .collect();
            let base = format!("table-{base}");
            let n = seen.entry(base.clone()).or_insert(0);
            *n += 1;
            let mut slug = if *n == 1 {
                base.clone()
            } else {
                format!("{base}-{n}")
            };
            // Hindari bentrok dengan slug asli yang kebetulan berakhiran -2.
            let mut k = *n;
            while taken.contains(&slug) {
                k += 1;
                slug = format!("{base}-{k}");
            }
            taken.insert(slug.clone());
            slug
        })
        .collect()
}

fn summary_lines(doc: &DictionaryDoc) -> Vec<String> {
    let c = &doc.counts;
    vec![
        format!("Tables: {}", c.tables),
        format!("Columns: {}", c.columns),
        format!("Relations: {}", c.relations),
        format!("Groups: {}", c.groups),
        format!("Business processes: {}", c.processes),
        format!("Notes: {}", c.notes),
    ]
}

fn md_quote(out: &mut String, note: &NoteEntry) {
    use std::fmt::Write as _;
    let title = if note.title.trim().is_empty() {
        "Note"
    } else {
        note.title.trim()
    };
    let _ = writeln!(out, "> **{}**", title.replace('\n', " "));
    for line in note.body.lines() {
        if line.trim().is_empty() {
            out.push_str(">\n");
        } else {
            let _ = writeln!(out, "> {line}");
        }
    }
    out.push('\n');
}

/// Dokumen Markdown (GitHub-flavoured).
pub fn to_markdown(doc: &DictionaryDoc) -> String {
    use std::fmt::Write as _;
    let anchors = table_anchors(doc);
    let mut out = String::new();
    let _ = writeln!(out, "# {}\n", doc.title);
    let _ = writeln!(out, "{}\n", doc.subtitle);
    let _ = writeln!(out, "Generated on {}\n", doc.generated_at);
    for line in summary_lines(doc) {
        let _ = writeln!(out, "- {line}");
    }
    out.push('\n');
    for w in &doc.warnings {
        let _ = writeln!(out, "> {w}\n");
    }

    out.push_str("## Contents\n\n");
    for (t, a) in doc.tables.iter().zip(&anchors) {
        let _ = writeln!(out, "- [{}](#{a})", md_cell(&t.name));
    }
    out.push('\n');

    if !doc.groups.is_empty() {
        out.push_str("## Groups\n\n");
        for g in &doc.groups {
            let _ = writeln!(out, "### {}\n", g.title);
            if g.tables.is_empty() {
                out.push_str("No tables.\n\n");
            } else {
                let _ = writeln!(out, "Tables: {}\n", g.tables.join(", "));
            }
            for n in &g.notes {
                md_quote(&mut out, n);
            }
        }
    }

    out.push_str("## Tables\n\n");
    for (t, a) in doc.tables.iter().zip(&anchors) {
        let _ = writeln!(out, "<a id=\"{a}\"></a>\n");
        let _ = writeln!(out, "### {}\n", t.name);
        if t.not_in_database {
            out.push_str("*Not in the database (added to the diagram only).*\n\n");
        }
        if let Some(c) = &t.comment {
            let _ = writeln!(out, "{c}\n");
        }
        if !t.groups.is_empty() {
            let _ = writeln!(out, "Groups: {}\n", t.groups.join(", "));
        }
        out.push_str("| Column | Type | Key | Null | References |\n");
        out.push_str("|---|---|---|---|---|\n");
        for c in &t.columns {
            let _ = writeln!(
                out,
                "| {} | {} | {} | {} | {} |",
                md_cell(&c.name),
                md_cell(&c.type_name),
                c.key,
                null_label(c.nullable),
                md_cell(c.references.as_deref().unwrap_or(""))
            );
        }
        out.push('\n');
        for (label, items) in [
            ("References", &t.references),
            ("Referenced by", &t.referenced_by),
        ] {
            if !items.is_empty() {
                let _ = writeln!(out, "{label}:\n");
                for i in items {
                    let _ = writeln!(out, "- {i}");
                }
                out.push('\n');
            }
        }
        if !t.endpoints.is_empty() {
            out.push_str("API endpoints:\n\n");
            for e in &t.endpoints {
                let _ = writeln!(out, "- `{}`", e.replace('`', "'"));
            }
            out.push('\n');
        }
        for n in &t.notes {
            md_quote(&mut out, n);
        }
    }

    out.push_str("## Relations\n\n");
    if doc.relations.is_empty() {
        out.push_str("None.\n\n");
    } else {
        out.push_str("| From | To | Kind |\n|---|---|---|\n");
        for r in &doc.relations {
            let _ = writeln!(
                out,
                "| {} | {} | {} |",
                md_cell(&format!("{}.{}", r.child, r.child_column)),
                md_cell(&format!("{}.{}", r.parent, r.parent_column)),
                r.kind
            );
        }
        out.push('\n');
    }

    if !doc.processes.is_empty() {
        out.push_str("## Business processes\n\n");
        for p in &doc.processes {
            let _ = writeln!(out, "### {}\n", p.title);
            if !p.summary.is_empty() {
                let _ = writeln!(out, "{}\n", p.summary);
            }
            for s in &p.steps {
                let _ = writeln!(out, "{s}");
            }
            out.push('\n');
        }
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

// ─── HTML ───────────────────────────────────────────────────────────────────

const HTML_STYLE: &str = "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Helvetica,Arial,sans-serif;color:#222;max-width:960px;margin:2em auto;padding:0 1em;line-height:1.45}\
h1{border-bottom:2px solid #222;padding-bottom:.2em}h2{border-bottom:1px solid #ccc;margin-top:2em}\
table{border-collapse:collapse;width:100%;margin:.6em 0 1em}th,td{border:1px solid #d0d4d9;padding:4px 8px;text-align:left;vertical-align:top}\
th{background:#e6e8ec}code{font-family:Menlo,Consolas,monospace;font-size:.92em}\
.sub{color:#666}.note{white-space:pre-wrap;background:#fff8d6;border-left:4px solid #e0c040;padding:6px 10px;margin:.5em 0}\
.note b{display:block;white-space:normal}.warn{background:#fdecea;border-left:4px solid #d9534f;padding:6px 10px}\
img.diagram{max-width:100%;border:1px solid #ddd}@media print{a{color:inherit;text-decoration:none}}";

fn esc(s: &str) -> String {
    crate::security_audit::report::escape_html(s)
}

fn html_note(out: &mut String, note: &NoteEntry) {
    use std::fmt::Write as _;
    let title = if note.title.trim().is_empty() {
        "Note"
    } else {
        note.title.trim()
    };
    // Isi catatan apa adanya (tanpa render Markdown, tanpa HTML mentah).
    let _ = writeln!(
        out,
        "<div class=\"note\"><b>{}</b>{}</div>",
        esc(title),
        esc(&note.body)
    );
}

fn html_list(out: &mut String, label: &str, items: &[String], code: bool) {
    use std::fmt::Write as _;
    if items.is_empty() {
        return;
    }
    let _ = writeln!(out, "<p>{}:</p><ul>", esc(label));
    for i in items {
        if code {
            let _ = writeln!(out, "<li><code>{}</code></li>", esc(i));
        } else {
            let _ = writeln!(out, "<li>{}</li>", esc(i));
        }
    }
    out.push_str("</ul>\n");
}

/// HTML mandiri (CSS inline, tanpa skrip), daftar isi dengan anchor per tabel.
/// `diagram_png` = gambar diagram opsional, disisipkan sebagai data URI.
pub fn to_html(doc: &DictionaryDoc, diagram_png: Option<&[u8]>) -> String {
    use base64::Engine as _;
    use std::fmt::Write as _;
    let anchors = table_anchors(doc);
    let mut out = String::new();
    let _ = write!(
        out,
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><title>{}</title><style>{HTML_STYLE}</style></head><body>\n",
        esc(&doc.title)
    );
    let _ = writeln!(out, "<h1>{}</h1>", esc(&doc.title));
    let _ = writeln!(
        out,
        "<p class=\"sub\">{}<br>Generated on {}</p>",
        esc(&doc.subtitle),
        esc(&doc.generated_at)
    );
    out.push_str("<ul>\n");
    for line in summary_lines(doc) {
        let _ = writeln!(out, "<li>{}</li>", esc(&line));
    }
    out.push_str("</ul>\n");
    for w in &doc.warnings {
        let _ = writeln!(out, "<p class=\"warn\">{}</p>", esc(w));
    }
    if let Some(png) = diagram_png {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let _ = writeln!(
            out,
            "<h2>Diagram</h2>\n<img class=\"diagram\" alt=\"Diagram\" src=\"data:image/png;base64,{b64}\">"
        );
    }

    out.push_str("<h2>Contents</h2>\n<ul>\n");
    for (t, a) in doc.tables.iter().zip(&anchors) {
        let _ = writeln!(out, "<li><a href=\"#{a}\">{}</a></li>", esc(&t.name));
    }
    out.push_str("</ul>\n");

    if !doc.groups.is_empty() {
        out.push_str("<h2>Groups</h2>\n");
        for g in &doc.groups {
            let _ = writeln!(out, "<h3>{}</h3>", esc(&g.title));
            if g.tables.is_empty() {
                out.push_str("<p>No tables.</p>\n");
            } else {
                let _ = writeln!(out, "<p>Tables: {}</p>", esc(&g.tables.join(", ")));
            }
            for n in &g.notes {
                html_note(&mut out, n);
            }
        }
    }

    out.push_str("<h2>Tables</h2>\n");
    for (t, a) in doc.tables.iter().zip(&anchors) {
        let _ = writeln!(out, "<h3 id=\"{a}\">{}</h3>", esc(&t.name));
        if t.not_in_database {
            out.push_str("<p><em>Not in the database (added to the diagram only).</em></p>\n");
        }
        if let Some(c) = &t.comment {
            let _ = writeln!(out, "<p>{}</p>", esc(c));
        }
        if !t.groups.is_empty() {
            let _ = writeln!(out, "<p>Groups: {}</p>", esc(&t.groups.join(", ")));
        }
        out.push_str(
            "<table><thead><tr><th>Column</th><th>Type</th><th>Key</th><th>Null</th><th>References</th></tr></thead><tbody>\n",
        );
        for c in &t.columns {
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&c.name),
                esc(&c.type_name),
                esc(&c.key),
                null_label(c.nullable),
                esc(c.references.as_deref().unwrap_or(""))
            );
        }
        out.push_str("</tbody></table>\n");
        html_list(&mut out, "References", &t.references, false);
        html_list(&mut out, "Referenced by", &t.referenced_by, false);
        html_list(&mut out, "API endpoints", &t.endpoints, true);
        for n in &t.notes {
            html_note(&mut out, n);
        }
    }

    out.push_str("<h2>Relations</h2>\n");
    if doc.relations.is_empty() {
        out.push_str("<p>None.</p>\n");
    } else {
        out.push_str(
            "<table><thead><tr><th>From</th><th>To</th><th>Kind</th></tr></thead><tbody>\n",
        );
        for r in &doc.relations {
            let _ = writeln!(
                out,
                "<tr><td>{}</td><td>{}</td><td>{}</td></tr>",
                esc(&format!("{}.{}", r.child, r.child_column)),
                esc(&format!("{}.{}", r.parent, r.parent_column)),
                esc(&r.kind)
            );
        }
        out.push_str("</tbody></table>\n");
    }

    if !doc.processes.is_empty() {
        out.push_str("<h2>Business processes</h2>\n");
        for p in &doc.processes {
            let _ = writeln!(out, "<h3>{}</h3>", esc(&p.title));
            if !p.summary.is_empty() {
                let _ = writeln!(out, "<p>{}</p>", esc(&p.summary));
            }
            if !p.steps.is_empty() {
                out.push_str("<ul>\n");
                for s in &p.steps {
                    let _ = writeln!(out, "<li>{}</li>", esc(s));
                }
                out.push_str("</ul>\n");
            }
        }
    }
    out.push_str("</body></html>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{
        DiagramColumn, DiagramGroup, DiagramNode, DiagramNote, EndpointLink, FlowCard, FlowStep,
        FlowTrigger, ForeignKey, VirtualRelation,
    };
    use eframe::egui;

    pub(super) fn day() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 18).expect("date")
    }

    pub(super) fn col(name: &str, ty: &str, pk: bool, nullable: Option<bool>) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            type_name: ty.into(),
            is_pk: pk,
            nullable,
        }
    }

    pub(super) fn table(id: &str, cols: &[DiagramColumn]) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            columns: cols.iter().map(|c| c.name.clone()).collect(),
            column_meta: cols.to_vec(),
            ..Default::default()
        }
    }

    pub(super) fn fk(table: &str, column: &str, parent: &str, parent_col: &str) -> ForeignKey {
        ForeignKey {
            constraint_name: format!("{table}_{column}_fk"),
            table_name: table.into(),
            column_name: column.into(),
            referenced_table_name: parent.into(),
            referenced_column_name: parent_col.into(),
        }
    }

    pub(super) fn note(
        id: &str,
        anchor: NoteAnchor,
        title: &str,
        body: &str,
        at: &str,
    ) -> DiagramNote {
        DiagramNote {
            id: id.into(),
            anchor,
            title: title.into(),
            body: body.into(),
            color: egui::Color32::YELLOW,
            offset: None,
            size: [200.0, 120.0],
            pinned: false,
            author: None,
            created_at: at.into(),
            updated_at: at.into(),
        }
    }

    fn group(id: &str, title: &str) -> DiagramGroup {
        DiagramGroup {
            id: id.into(),
            title: title.into(),
            color: egui::Color32::BLUE,
            manual_pos: None,
            repo_url: None,
        }
    }

    /// users <- orders (FK), order_items -> orders (virtual, manual).
    pub(super) fn shop() -> DiagramState {
        let users = table(
            "users",
            &[
                col("id", "integer", true, Some(false)),
                col("email", "varchar(255)", false, Some(false)),
                col("nickname", "text", false, Some(true)),
            ],
        );
        let mut orders = table(
            "orders",
            &[
                col("id", "bigint", true, Some(false)),
                col("user_id", "integer", false, Some(true)),
            ],
        );
        orders
            .foreign_keys
            .push(fk("orders", "user_id", "users", "id"));
        let items = table(
            "order_items",
            &[
                col("id", "bigint", true, Some(false)),
                col("order_id", "bigint", false, None),
            ],
        );
        DiagramState {
            nodes: vec![users, orders, items],
            virtual_relations: vec![VirtualRelation {
                child: "order_items".into(),
                child_column: "order_id".into(),
                parent: "orders".into(),
                parent_column: "id".into(),
                origin: RelationOrigin::Manual,
            }],
            ..Default::default()
        }
    }

    fn opts() -> DictionaryOptions {
        DictionaryOptions {
            connection_name: Some("Shop DB".into()),
            database: Some("shop".into()),
        }
    }

    fn entry<'a>(doc: &'a DictionaryDoc, name: &str) -> &'a TableEntry {
        doc.tables
            .iter()
            .find(|t| t.name == name)
            .unwrap_or_else(|| panic!("no table {name}"))
    }

    #[test]
    fn tables_sorted_with_columns_and_keys() {
        let doc = build(&shop(), &opts(), day());
        let names: Vec<&str> = doc.tables.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["order_items", "orders", "users"]);
        assert_eq!(doc.title, "Data dictionary: shop");
        assert_eq!(doc.generated_at, "18 December 2026");
        let orders = entry(&doc, "orders");
        assert_eq!(orders.columns[0].key, "PK");
        assert_eq!(orders.columns[0].type_name, "bigint");
        assert_eq!(orders.columns[0].nullable, Some(false));
        assert_eq!(orders.columns[1].key, "FK");
        assert_eq!(orders.columns[1].references.as_deref(), Some("users.id"));
        assert_eq!(entry(&doc, "order_items").columns[1].nullable, None);
        assert_eq!(entry(&doc, "users").columns[2].key, "");
    }

    #[test]
    fn references_both_directions_from_fk_and_virtual() {
        let doc = build(&shop(), &opts(), day());
        assert_eq!(
            entry(&doc, "orders").references,
            ["orders.user_id -> users.id"]
        );
        assert_eq!(
            entry(&doc, "orders").referenced_by,
            ["order_items.order_id -> orders.id"]
        );
        assert_eq!(
            entry(&doc, "users").referenced_by,
            ["orders.user_id -> users.id"]
        );
        let kinds: Vec<&str> = doc.relations.iter().map(|r| r.kind.as_str()).collect();
        assert_eq!(kinds, ["Manual", "Foreign key"], "sorted by child table");
        assert_eq!(entry(&doc, "order_items").columns[1].key, "FK");
    }

    #[test]
    fn notes_attach_to_tables_and_groups() {
        let mut state = shop();
        state.groups.push(group("g_sales", "Sales"));
        state.nodes[1].group_ids = vec!["g_sales".into()];
        state.notes = vec![
            note(
                "n2",
                NoteAnchor::Table("users".into()),
                "Second",
                "b",
                "2026-02-01T00:00:00Z",
            ),
            note(
                "n1",
                NoteAnchor::Table("users".into()),
                "First",
                "a",
                "2026-01-01T00:00:00Z",
            ),
            note(
                "n3",
                NoteAnchor::Group("g_sales".into()),
                "Team",
                "owned by sales",
                "2026-01-05T00:00:00Z",
            ),
            note(
                "n4",
                NoteAnchor::Table("gone".into()),
                "Orphan",
                "x",
                "2026-01-06T00:00:00Z",
            ),
        ];
        let doc = build(&state, &opts(), day());
        let titles: Vec<&str> = entry(&doc, "users")
            .notes
            .iter()
            .map(|n| n.title.as_str())
            .collect();
        assert_eq!(titles, ["First", "Second"]);
        assert_eq!(doc.groups.len(), 1);
        assert_eq!(doc.groups[0].title, "Sales");
        assert_eq!(doc.groups[0].tables, ["orders"]);
        assert_eq!(doc.groups[0].notes[0].body, "owned by sales");
        assert_eq!(entry(&doc, "orders").groups, ["Sales"]);
        assert_eq!(doc.counts.notes, 3, "orphan note is not counted");
    }

    #[test]
    fn processes_use_flow_title_and_steps() {
        let mut state = shop();
        state.flow_cards = vec![FlowCard {
            id: "flw_1".into(),
            trigger: FlowTrigger {
                method: "POST".into(),
                target: "/orders".into(),
                ..Default::default()
            },
            summary: "Place an order".into(),
            steps: vec![
                FlowStep {
                    title: "Validate".into(),
                    detail: "cart is not empty".into(),
                    ..Default::default()
                },
                FlowStep {
                    title: "Insert order".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }];
        let doc = build(&state, &opts(), day());
        assert_eq!(doc.processes.len(), 1);
        assert_eq!(doc.processes[0].title, "POST /orders");
        assert_eq!(doc.processes[0].summary, "Place an order");
        assert_eq!(
            doc.processes[0].steps,
            ["1. Validate: cart is not empty", "2. Insert order"]
        );
    }

    #[test]
    fn table_comment_and_endpoints_included() {
        let mut state = shop();
        state
            .table_comments
            .insert("users".into(), "  People who can sign in ".into());
        let link = |method: &str, path: &str| EndpointLink {
            table: "users".into(),
            method: method.into(),
            path: path.into(),
            summary: String::new(),
            request_id: None,
            repo_key: None,
            source: None,
        };
        state.endpoint_links = vec![link("POST", "/users"), link("GET", "/users/{id}")];
        let doc = build(&state, &opts(), day());
        let users = entry(&doc, "users");
        assert_eq!(users.comment.as_deref(), Some("People who can sign in"));
        assert_eq!(users.endpoints, ["GET /users/{id}", "POST /users"]);
        assert!(entry(&doc, "orders").endpoints.is_empty());
    }

    #[test]
    fn linked_tables_are_excluded() {
        let mut state = shop();
        let linked_id = crate::diagram_links::namespaced("lnk_abcd", "accounts");
        state
            .nodes
            .push(table(&linked_id, &[col("id", "int", true, Some(false))]));
        let doc = build(&state, &opts(), day());
        assert!(doc.tables.iter().all(|t| t.name != linked_id));
        assert_eq!(doc.counts.tables, 3);
    }

    #[test]
    fn subset_is_labelled() {
        let mut state = shop();
        state.scoped_to = Some("orders".into());
        let doc = build(&state, &opts(), day());
        assert!(
            doc.subtitle.contains("Subset: orders and related tables"),
            "{}",
            doc.subtitle
        );
        assert!(doc.subtitle.contains("Connection: Shop DB"));
        let full = build(&shop(), &opts(), day());
        assert!(!full.subtitle.contains("Subset"));
    }

    #[test]
    fn hidden_columns_are_documented() {
        let mut state = shop();
        state.nodes[0].hidden_columns = vec!["nickname".into()];
        state.nodes[1].keys_only = true;
        let doc = build(&state, &opts(), day());
        assert_eq!(entry(&doc, "users").columns.len(), 3);
        assert_eq!(entry(&doc, "orders").columns.len(), 2);
    }

    #[test]
    fn counts_match_entries() {
        let mut state = shop();
        state.groups.push(group("g1", "Core"));
        state.nodes[0].group_ids = vec!["g1".into()];
        let doc = build(&state, &opts(), day());
        assert_eq!(doc.counts.tables, doc.tables.len());
        assert_eq!(
            doc.counts.columns,
            doc.tables.iter().map(|t| t.columns.len()).sum::<usize>()
        );
        assert_eq!(doc.counts.relations, doc.relations.len());
        assert_eq!(doc.counts.groups, doc.groups.len());
        assert_eq!(doc.counts.processes, doc.processes.len());
        assert_eq!(doc.counts.columns, 7);
    }

    #[test]
    fn markdown_has_sections_and_column_table() {
        let md = to_markdown(&build(&shop(), &opts(), day()));
        assert!(md.starts_with("# Data dictionary: shop\n"), "{md}");
        for section in ["## Contents", "## Tables", "## Relations", "### orders"] {
            assert!(md.contains(section), "missing {section}");
        }
        assert!(md.contains("| Column | Type | Key | Null | References |"));
        assert!(
            md.contains("| user_id | integer | FK | Yes | users.id |"),
            "{md}"
        );
        assert!(md.contains("- [orders](#table-orders)"));
        assert!(md.contains("- orders.user_id -> users.id"));
    }

    #[test]
    fn markdown_table_cells_escape_pipes_and_newlines() {
        let mut state = shop();
        state.nodes[0].columns.push("a|b".into());
        state.nodes[0]
            .column_meta
            .push(col("a|b", "enum('x'|'y')", false, None));
        state.virtual_relations.clear();
        let md = to_markdown(&build(&state, &opts(), day()));
        let row = md
            .lines()
            .find(|l| l.starts_with("| a\\|b "))
            .unwrap_or_else(|| panic!("row not found: {md}"));
        assert_eq!(row, "| a\\|b | enum('x'\\|'y') |  |  |  |");
        assert_eq!(md_cell("one\ntwo\r\nthree"), "one<br>two<br>three");
    }

    #[test]
    fn html_escapes_user_text() {
        let mut state = shop();
        state
            .table_comments
            .insert("users".into(), "<script>alert(1)</script> & \"x\"".into());
        state.notes = vec![note(
            "n1",
            NoteAnchor::Table("users".into()),
            "<b>bold</b>",
            "<img src=x onerror=alert(1)>",
            "2026-01-01T00:00:00Z",
        )];
        state.nodes[0].columns.push("<i>".into());
        let html = to_html(&build(&state, &opts(), day()), None);
        assert!(!html.contains("<script>"), "{html}");
        assert!(!html.contains("<img src=x"));
        assert!(!html.contains("<b>bold"));
        assert!(!html.contains("<td><i></td>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;x&quot;"));
        assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
        assert!(html.contains("<td>&lt;i&gt;</td>"));
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn html_anchors_are_unique_for_similar_names() {
        let mut state = DiagramState::default();
        state.nodes = vec![
            table("order-items", &[col("id", "int", true, Some(false))]),
            table("order_items", &[col("id", "int", true, Some(false))]),
            table("Order Items", &[col("id", "int", true, Some(false))]),
        ];
        let doc = build(&state, &opts(), day());
        let anchors = table_anchors(&doc);
        let mut unique = anchors.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 3, "{anchors:?}");
        let html = to_html(&doc, None);
        for a in &anchors {
            assert!(html.contains(&format!("id=\"{a}\"")), "{a}");
            assert!(html.contains(&format!("href=\"#{a}\"")), "{a}");
        }
    }

    #[test]
    fn html_embeds_image_when_given() {
        let doc = build(&shop(), &opts(), day());
        let html = to_html(&doc, Some(b"\x89PNG fake"));
        assert!(
            html.contains("src=\"data:image/png;base64,iVBORyBmYWtl\""),
            "{html}"
        );
        assert!(!to_html(&doc, None).contains("data:image/png"));
        assert!(!html.contains("<script"));
    }

    fn text_ops(pages: &[crate::pdf_writer::Page]) -> Vec<String> {
        pages
            .iter()
            .flat_map(|p| p.ops.iter())
            .filter_map(|op| match op {
                crate::pdf_writer::Op::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pdf_has_valid_skeleton() {
        let bytes = to_pdf(&build(&shop(), &opts(), day()), None);
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&bytes);
        let count: usize = text
            .split("/Count ")
            .nth(1)
            .and_then(|s| s.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .expect("page count");
        assert!(count >= 1);
    }

    #[test]
    fn large_schema_pdf_stays_inside_pages() {
        use crate::pdf_writer::{MARGIN, Op, PAGE, text_width};
        let mut state = DiagramState::default();
        for t in 0..500 {
            let cols: Vec<DiagramColumn> = (0..40)
                .map(|c| {
                    col(
                        &format!("column_with_a_rather_long_name_{c}"),
                        "character varying(255)",
                        c == 0,
                        Some(c != 0),
                    )
                })
                .collect();
            state.nodes.push(table(&format!("table_{t:03}"), &cols));
        }
        let doc = build(&state, &opts(), day());
        let pages = layout(&doc, None);
        assert!(pages.len() > 100, "{} pages", pages.len());
        for (i, page) in pages.iter().enumerate() {
            for op in &page.ops {
                if let Op::Text {
                    x,
                    y,
                    font,
                    size,
                    text,
                    ..
                } = op
                {
                    assert!(*x >= 0.0 && *y >= 0.0 && *y <= PAGE.1, "page {i}: {text}");
                    let right = x + text_width(text, *font, *size);
                    assert!(
                        right <= PAGE.0 - MARGIN + 0.5,
                        "page {i}: {text} ends at {right}"
                    );
                }
            }
        }
    }

    #[test]
    fn pdf_with_non_latin_text_renders_and_warns() {
        let mut state = shop();
        state.notes = vec![note(
            "n1",
            NoteAnchor::Table("users".into()),
            "说明",
            "订单",
            "2026-01-01T00:00:00Z",
        )];
        let doc = build(&state, &opts(), day());
        let texts = text_ops(&layout(&doc, None));
        assert!(texts.iter().any(|t| t == NON_LATIN_WARNING), "{texts:?}");
        let bytes = render_pdf(&doc, None, false);
        assert!(bytes.ends_with(b"%%EOF\n"));
        assert!(String::from_utf8_lossy(&bytes).contains("(??: ??)"));
        // Teks Latin saja: tanpa peringatan.
        let plain = text_ops(&layout(&build(&shop(), &opts(), day()), None));
        assert!(!plain.iter().any(|t| t == NON_LATIN_WARNING));
    }

    #[test]
    fn pdf_places_diagram_image_inside_the_content_box() {
        use crate::pdf_writer::{BOTTOM, MARGIN, Op, PAGE, PdfImage};
        let img = PdfImage {
            width: 4000,
            height: 1000,
            rgb: vec![255; 4000 * 1000 * 3],
        };
        let doc = build(&shop(), &opts(), day());
        let pages = layout(&doc, Some(&img));
        let (x, y, w, h) = pages
            .iter()
            .flat_map(|p| p.ops.iter())
            .find_map(|op| match op {
                Op::Image { x, y, w, h, .. } => Some((*x, *y, *w, *h)),
                _ => None,
            })
            .expect("image op");
        assert!(x >= MARGIN - 0.01 && x + w <= PAGE.0 - MARGIN + 0.01);
        assert!(y >= BOTTOM - 0.01 && y + h <= PAGE.1);
        assert!((w / h - 4.0).abs() < 0.01, "aspect ratio kept");
    }

    #[test]
    fn render_for_path_picks_the_format() {
        let doc = build(&shop(), &opts(), day());
        assert!(render_for_path("a/b.PDF", &doc, None, None).starts_with(b"%PDF"));
        assert!(render_for_path("d.md", &doc, None, None).starts_with(b"# Data dictionary"));
        assert!(render_for_path("d.markdown", &doc, None, None).starts_with(b"# Data dictionary"));
        assert!(render_for_path("d.html", &doc, None, None).starts_with(b"<!DOCTYPE html>"));
        assert!(render_for_path("dictionary", &doc, None, None).starts_with(b"<!DOCTYPE html>"));
    }
}
