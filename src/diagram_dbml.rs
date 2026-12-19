//! DBML (dbdiagram.io): ekspor dari `ErModel` dan impor ke `ErModel`.
//! Headless: tanpa `Ui`. Impor tidak pernah panic pada input pengguna; baris
//! yang tidak dikenal dilewati dengan warning (kontrak sama dengan Mermaid).

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use crate::diagram_mermaid::ErModel;

/// Nama polos `[A-Za-z_][A-Za-z0-9_]*` tidak perlu dikutip.
fn is_plain(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Kutip `"…"` bila perlu; `"` di dalam nama di-escape.
fn ident(name: &str) -> String {
    if is_plain(name) {
        name.to_string()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// Tipe kolom: `unknown` bila kosong, dikutip bila ada spasi atau kurung.
fn column_type(ty: &str) -> String {
    let ty = ty.trim();
    if ty.is_empty() {
        "unknown".to_string()
    } else if ty.contains([' ', '(', ')', '"', ',']) {
        format!("\"{}\"", ty.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        ty.to_string()
    }
}

/// Catatan: `'…'` dengan `'` di-escape; multi-baris memakai `'''…'''`.
fn note_text(note: &str) -> String {
    if note.contains('\n') {
        format!("'''{}'''", note.replace("'''", "\\'''"))
    } else {
        format!("'{}'", note.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// DBML dari model; `table_notes` = komentar tabel (DiagramState::table_comments).
pub fn to_dbml(model: &ErModel, table_notes: &HashMap<String, String>) -> String {
    let mut out = String::new();
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for entity in &model.entities {
        let _ = writeln!(out, "Table {} {{", ident(&entity.name));
        for c in &entity.columns {
            let mut settings: Vec<&str> = Vec::new();
            if c.is_pk {
                settings.push("pk");
            }
            if c.nullable == Some(false) {
                settings.push("not null");
            }
            let _ = write!(out, "  {} {}", ident(&c.name), column_type(&c.type_name));
            if !settings.is_empty() {
                let _ = write!(out, " [{}]", settings.join(", "));
            }
            out.push('\n');
        }
        if let Some(note) = table_notes
            .get(&entity.name)
            .filter(|n| !n.trim().is_empty())
        {
            let _ = writeln!(out, "  Note: {}", note_text(note));
        }
        out.push_str("}\n\n");
        let titles = if entity.groups.is_empty() {
            entity.group.iter().collect::<Vec<_>>()
        } else {
            entity.groups.iter().collect()
        };
        for title in titles {
            groups.entry(title.as_str()).or_default().push(&entity.name);
        }
    }
    for r in &model.relations {
        let _ = write!(
            out,
            "Ref: {}.{} > {}.{}",
            ident(&r.child),
            ident(&r.child_column),
            ident(&r.parent),
            ident(&r.parent_column)
        );
        if r.inferred {
            out.push_str(" // inferred");
        }
        out.push('\n');
    }
    if !model.relations.is_empty() {
        out.push('\n');
    }
    for (title, members) in groups {
        let _ = writeln!(
            out,
            "TableGroup {} {{",
            format_args!("\"{}\"", title.replace('"', "\\\""))
        );
        for m in members {
            let _ = writeln!(out, "  {}", ident(m));
        }
        out.push_str("}\n\n");
    }
    while out.ends_with("\n\n") {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram_mermaid::{ErColumn, ErEntity, ErRelation};

    fn col(name: &str, ty: &str, pk: bool, nullable: Option<bool>) -> ErColumn {
        ErColumn {
            name: name.into(),
            type_name: ty.into(),
            is_pk: pk,
            is_fk: false,
            nullable,
        }
    }

    fn entity(name: &str, columns: Vec<ErColumn>, groups: &[&str]) -> ErEntity {
        ErEntity {
            name: name.into(),
            columns,
            groups: groups.iter().map(|g| g.to_string()).collect(),
            group: groups.first().map(|g| g.to_string()),
        }
    }

    #[test]
    fn table_with_pk_and_not_null() {
        let model = ErModel {
            entities: vec![entity(
                "users",
                vec![
                    col("id", "int", true, Some(false)),
                    col("email", "varchar", false, Some(false)),
                    col("bio", "text", false, Some(true)),
                ],
                &[],
            )],
            relations: vec![],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(
            out.contains("Table users {\n  id int [pk, not null]\n  email varchar [not null]\n  bio text\n}\n"),
            "{out}"
        );
    }

    #[test]
    fn odd_names_are_quoted() {
        let model = ErModel {
            entities: vec![entity(
                "order items",
                vec![
                    col("unit price", "decimal(10,2)", false, None),
                    col("misc", "", false, None),
                ],
                &[],
            )],
            relations: vec![],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(out.contains("Table \"order items\" {"), "{out}");
        assert!(
            out.contains("  \"unit price\" \"decimal(10,2)\"\n"),
            "{out}"
        );
        assert!(out.contains("  misc unknown\n"), "{out}");
    }

    #[test]
    fn relations_and_groups() {
        let model = ErModel {
            entities: vec![
                entity("customers", vec![col("id", "int", true, None)], &["Sales"]),
                entity(
                    "orders",
                    vec![
                        col("id", "int", true, None),
                        col("customer_id", "int", false, None),
                    ],
                    &["Sales"],
                ),
                entity("audit", vec![col("order_id", "int", false, None)], &[]),
            ],
            relations: vec![
                ErRelation {
                    child: "orders".into(),
                    child_column: "customer_id".into(),
                    parent: "customers".into(),
                    parent_column: "id".into(),
                    inferred: false,
                },
                ErRelation {
                    child: "audit".into(),
                    child_column: "order_id".into(),
                    parent: "orders".into(),
                    parent_column: "id".into(),
                    inferred: true,
                },
            ],
        };
        let out = to_dbml(&model, &HashMap::new());
        assert!(
            out.contains("Ref: orders.customer_id > customers.id\n"),
            "{out}"
        );
        assert!(
            out.contains("Ref: audit.order_id > orders.id // inferred\n"),
            "{out}"
        );
        assert!(
            out.contains("TableGroup \"Sales\" {\n  customers\n  orders\n}\n"),
            "{out}"
        );
    }

    #[test]
    fn notes_are_escaped() {
        let model = ErModel {
            entities: vec![entity("users", vec![col("id", "int", true, None)], &[])],
            relations: vec![],
        };
        let mut notes = HashMap::new();
        notes.insert("users".to_string(), "it's the main table".to_string());
        let out = to_dbml(&model, &notes);
        assert!(out.contains("  Note: 'it\\'s the main table'\n"), "{out}");
    }
}
