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

/// JSON dokumen (tidak dipakai UI; pintu untuk agent/CLI seperti `report::to_json`).
pub fn to_json(doc: &DictionaryDoc) -> String {
    serde_json::to_string_pretty(doc).unwrap_or_default()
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
}
