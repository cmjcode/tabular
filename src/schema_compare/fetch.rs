//! Baca seluruh skema satu endpoint ke [`SchemaModel`]: tabel dan kolom lewat
//! `data_transfer::catalog`, lalu satu query katalog per jenis objek
//! ([`super::catalog_sql`]). SQLite dibaca per tabel lewat pragma.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};

use super::catalog_sql;
use super::model::*;
use crate::data_transfer::catalog::{self, Endpoint};
use crate::models::enums::DatabaseType;
use crate::schema_objects::ResultSet;
use crate::schema_objects::sql::{quote_ident, quote_qualified, sql_literal};

pub(crate) use crate::schema_objects::sql::strip_outer_parens;

/// Cakupan pembacaan: jenis objek dan filter nama tabel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchScope {
    pub kinds: BTreeSet<ObjectKind>,
    /// Glob nama tabel (`*` = apa saja), mis. `"order*"`. Berlaku untuk tabel
    /// dan trigger-nya; view dan routine tidak difilter.
    pub table_filter: Option<String>,
    /// Schema yang dibaca (PostgreSQL, MsSQL). `None` = semua schema pengguna.
    pub schema: Option<String>,
}

impl Default for FetchScope {
    fn default() -> Self {
        Self {
            kinds: ObjectKind::ALL.into_iter().collect(),
            table_filter: None,
            schema: None,
        }
    }
}

impl FetchScope {
    fn wants(&self, kind: ObjectKind) -> bool {
        self.kinds.contains(&kind)
    }

    /// Tabel dibaca bila salah satu jenis objek tingkat tabel diminta.
    fn wants_tables(&self) -> bool {
        [
            ObjectKind::Table,
            ObjectKind::Column,
            ObjectKind::PrimaryKey,
            ObjectKind::Index,
            ObjectKind::ForeignKey,
            ObjectKind::Check,
        ]
        .into_iter()
        .any(|k| self.wants(k))
    }

    fn table_passes(&self, table: &str) -> bool {
        match self.table_filter.as_deref().map(str::trim) {
            Some(p) if !p.is_empty() => {
                let bare = table.rsplit('.').next().unwrap_or(table);
                crate::diagram_relations::glob_match(p, table)
                    || crate::diagram_relations::glob_match(p, bare)
            }
            _ => true,
        }
    }
}

const CANCELLED: &str = "Cancelled";

fn check_cancel(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        Err(CANCELLED.to_string())
    } else {
        Ok(())
    }
}

/// Sel teks; NULL (penanda executor atau teks `NULL`) dan string kosong menjadi `None`.
fn cell(row: &[String], i: usize) -> Option<String> {
    row.get(i)
        .map(|s| s.to_string())
        .filter(|s| !s.is_empty() && s != "NULL" && s != crate::data_transfer::NULL_MARKER)
}

fn cell_or_empty(row: &[String], i: usize) -> String {
    cell(row, i).unwrap_or_default()
}

/// Aksi FK dalam huruf besar; `NO ACTION` (bawaan) menjadi `None`.
pub(crate) fn fk_action(raw: Option<String>) -> Option<String> {
    let a = raw?.trim().replace('_', " ").to_ascii_uppercase();
    if a.is_empty() || a == "NO ACTION" {
        None
    } else {
        Some(a)
    }
}

/// Metode indeks; metode bawaan (btree, NONCLUSTERED) menjadi `None`.
fn index_method(raw: Option<String>) -> Option<String> {
    let m = raw?.trim().to_ascii_lowercase();
    if m.is_empty() || m == "btree" || m == "nonclustered" {
        None
    } else {
        Some(m)
    }
}

/// Ekspresi check PostgreSQL `CHECK ((a > 0))` → `a > 0`.
fn strip_check_keyword(expr: &str) -> String {
    let t = expr.trim();
    let body = if t.len() >= 5 && t[..5].eq_ignore_ascii_case("check") {
        &t[5..]
    } else {
        t
    };
    // `NOT VALID` / `NO INHERIT` di akhir definisi PostgreSQL.
    let body = body
        .trim()
        .trim_end_matches(" NOT VALID")
        .trim_end_matches(" NO INHERIT");
    strip_outer_parens(body)
}

/// Default, `AUTO_INCREMENT` dan `ON UPDATE` kolom MySQL dari `COLUMN_DEFAULT`
/// (`None` = NULL) dan `EXTRA`.
pub(crate) fn mysql_column_attrs(
    raw_default: Option<&str>,
    extra: &str,
) -> (Option<String>, bool, Option<String>) {
    let extra_lower = extra.to_ascii_lowercase();
    let auto_increment = extra_lower.contains("auto_increment");
    let on_update = extra_lower
        .find("on update ")
        .map(|i| extra[i + "on update ".len()..].trim().to_string())
        .filter(|u| !u.is_empty());
    let generated = extra_lower.contains("default_generated");
    let default = raw_default.map(|d| {
        let upper = d.trim().to_ascii_uppercase();
        let bare_time = ["CURRENT_TIMESTAMP", "NOW(", "LOCALTIME", "LOCALTIMESTAMP"]
            .iter()
            .any(|k| upper.starts_with(k));
        if generated {
            // Ekspresi: CURRENT_TIMESTAMP boleh polos, selainnya wajib dalam kurung.
            if bare_time {
                d.trim().to_string()
            } else {
                format!("({})", d.trim())
            }
        } else if (upper.starts_with("B'") || upper.starts_with("X'")) && d.ends_with('\'') {
            d.to_string()
        } else {
            sql_literal(&DatabaseType::MySQL, d)
        }
    });
    (default, auto_increment, on_update)
}

/// `CHECK_CLAUSE` MySQL meng-escape kutip (`_utf8mb4\'a\'`); kembalikan teks SQL.
pub(crate) fn mysql_unescape_check(clause: &str) -> String {
    clause.replace("\\'", "'")
}

/// Kunci trigger di model: `tabel.nama` (nama trigger PostgreSQL unik per tabel).
pub(crate) fn trigger_key(table: &str, name: &str) -> String {
    format!("{table}.{name}")
}

/// Nama objek relatif ke schema yang dipilih (`staging.orders` → `orders`).
pub(crate) fn scoped_key(db: &DatabaseType, name: &str, schema: Option<&str>) -> String {
    let name = match db {
        DatabaseType::MsSQL => name.strip_prefix("dbo.").unwrap_or(name),
        _ => name,
    };
    match schema.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => name
            .strip_prefix(&format!("{s}."))
            .unwrap_or(name)
            .to_string(),
        None => name.to_string(),
    }
}

/// Tambahkan satu baris query indeks ke tabel. Kolom: table, index, column,
/// seq, unique, method, desc, include, predicate, constraint, sub_part.
pub(crate) fn add_index_row(t: &mut TableDef, db: &DatabaseType, row: &[String]) {
    let _ = db;
    let index = cell_or_empty(row, 1);
    let column = cell_or_empty(row, 2);
    let desc = cell_or_empty(row, 6).eq_ignore_ascii_case("DESC");
    let include = cell_or_empty(row, 7) == "YES";
    let sub_part = cell(row, 10).filter(|s| s.chars().all(|c| c.is_ascii_digit()));
    let option = match (sub_part, desc) {
        (Some(n), true) => format!("({n}) DESC"),
        (Some(n), false) => format!("({n})"),
        (None, true) => " DESC".to_string(),
        (None, false) => String::new(),
    };
    let pos = match t.indexes.iter().position(|i| i.name == index) {
        Some(p) => p,
        None => {
            let raw = cell(row, 5);
            let upper = raw.as_deref().unwrap_or("").trim().to_ascii_uppercase();
            let (kind, method) = match upper.as_str() {
                "FULLTEXT" | "SPATIAL" => (Some(upper.clone()), None),
                _ => (None, index_method(raw)),
            };
            t.indexes.push(IndexDef {
                name: index,
                unique: cell_or_empty(row, 4) == "YES",
                method,
                kind,
                predicate: cell(row, 8),
                constraint: cell_or_empty(row, 9) == "YES",
                ..Default::default()
            });
            t.indexes.len() - 1
        }
    };
    let ix = &mut t.indexes[pos];
    if include {
        ix.include.push(column);
    } else {
        ix.columns.push(column);
        ix.column_options.push(option);
    }
    if ix.column_options.iter().all(|o| o.is_empty()) {
        ix.column_options.clear();
    }
}

/// Kunci tabel relatif ke schema yang dipilih (`staging.orders` → `orders`,
/// sehingga schema bernama beda tetap cocok), atau `None` bila di luar schema.
fn key_in_scope(db: &DatabaseType, table: &str, schema: Option<&str>) -> Option<String> {
    let schema = schema.map(str::trim).filter(|s| !s.is_empty());
    let Some(schema) = schema else {
        return Some(scoped_key(db, table, None));
    };
    if !matches!(db, DatabaseType::PostgreSQL | DatabaseType::MsSQL) {
        return Some(table.to_string());
    }
    let table = match db {
        DatabaseType::MsSQL => table.strip_prefix("dbo.").unwrap_or(table),
        _ => table,
    };
    let default = matches!(
        (db, schema),
        (DatabaseType::PostgreSQL, "public") | (DatabaseType::MsSQL, "dbo")
    );
    match table.split_once('.') {
        Some((s, rest)) if s == schema => Some(rest.to_string()),
        None if default => Some(table.to_string()),
        _ => None,
    }
}

/// Error query katalog karena server terlalu lama (mis. MySQL < 8.0.16 tanpa
/// `CHECK_CONSTRAINTS`).
fn is_missing_catalog(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    e.contains("check_constraints")
        && (e.contains("unknown table") || e.contains("doesn't exist") || e.contains("1109"))
}

/// Jalankan query katalog opsional. Katalog yang tidak ada di server lama
/// menghasilkan himpunan kosong plus peringatan log; error lain diteruskan.
async fn catalog_query(
    ep: &Endpoint,
    sql: Option<String>,
    what: &str,
    cancel: &AtomicBool,
) -> Result<ResultSet, String> {
    check_cancel(cancel)?;
    let Some(sql) = sql else {
        return Ok(ResultSet::default());
    };
    match ep.query(&sql).await {
        Ok(set) => Ok(set),
        Err(e) if is_missing_catalog(&e) => {
            log::warn!("[SCHEMA_COMPARE] {what} are not available on this server: {e}");
            Ok(ResultSet::default())
        }
        Err(e) => Err(format!("Reading {what} failed: {e}")),
    }
}

/// Baca skema `ep` sesuai `scope`. Cancel diperiksa di antara query dan per
/// tabel SQLite; bila diset hasilnya `Err("Cancelled")`.
pub async fn fetch_schema(
    ep: &Endpoint,
    scope: &FetchScope,
    cancel: &AtomicBool,
) -> Result<SchemaModel, String> {
    check_cancel(cancel)?;
    let db = ep.db_type().clone();
    let mut model = SchemaModel::empty(db.clone());
    model.database = ep.database.clone();
    model.schema = scope.schema.clone();

    // Kunci model -> nama tabel di katalog (untuk membaca kolomnya).
    let mut catalog_names: BTreeMap<String, String> = BTreeMap::new();
    if scope.wants_tables() {
        for name in catalog::list_tables(ep).await? {
            check_cancel(cancel)?;
            let Some(key) = key_in_scope(&db, &name, scope.schema.as_deref()) else {
                continue;
            };
            if !scope.table_passes(&key) {
                continue;
            }
            catalog_names.insert(key.clone(), name.clone());
            model.tables.insert(
                key.clone(),
                TableDef {
                    name: key,
                    ..Default::default()
                },
            );
        }
    }

    if matches!(db, DatabaseType::SQLite) {
        fetch_sqlite(ep, scope, cancel, &mut model).await?;
    } else {
        fetch_catalog(ep, scope, cancel, &mut model, &catalog_names).await?;
    }
    check_cancel(cancel)?;
    Ok(model)
}

async fn fetch_catalog(
    ep: &Endpoint,
    scope: &FetchScope,
    cancel: &AtomicBool,
    model: &mut SchemaModel,
    catalog_names: &BTreeMap<String, String>,
) -> Result<(), String> {
    let db = model.db.clone();
    let scoped = |name: &str| scoped_key(&db, name, scope.schema.as_deref());
    let database = ep.database.as_deref();
    let schema = scope.schema.as_deref();
    let with_columns = scope.wants(ObjectKind::Table) || scope.wants(ObjectKind::Column);
    let with_pk = scope.wants(ObjectKind::Table) || scope.wants(ObjectKind::PrimaryKey);

    if with_columns {
        let keys: Vec<String> = model.tables.keys().cloned().collect();
        for key in keys {
            check_cancel(cancel)?;
            let full = catalog_names
                .get(&key)
                .cloned()
                .unwrap_or_else(|| key.clone());
            let cols = catalog::fetch_columns(ep, &full).await?;
            if let Some(t) = model.tables.get_mut(&key) {
                if !with_pk || t.primary_key.is_empty() {
                    t.primary_key = cols
                        .iter()
                        .filter(|c| c.primary_key)
                        .map(|c| c.name.clone())
                        .collect();
                }
                t.columns = cols
                    .into_iter()
                    .map(|c| ColumnDef {
                        name: c.name,
                        data_type: c.data_type,
                        nullable: c.nullable,
                        ..Default::default()
                    })
                    .collect();
            }
        }
        let set = catalog_query(
            ep,
            catalog_sql::column_defaults_sql(&db, database, schema),
            "column defaults",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let Some(t) = table_mut(model, &cell_or_empty(row, 0)) else {
                continue;
            };
            let col = cell_or_empty(row, 1);
            if let Some(c) = t.columns.iter_mut().find(|c| c.name == col) {
                if matches!(db, DatabaseType::MySQL) {
                    // NULL dan string kosong berbeda: '' adalah default yang sah.
                    let raw = row
                        .get(2)
                        .filter(|v| v.as_str() != crate::data_transfer::NULL_MARKER);
                    let (default, auto_increment, on_update) =
                        mysql_column_attrs(raw.map(String::as_str), &cell_or_empty(row, 3));
                    c.default = default;
                    c.auto_increment = auto_increment;
                    c.on_update = on_update;
                } else {
                    c.default = cell(row, 2);
                    c.identity = cell(row, 3);
                }
            }
        }
    }

    if with_pk {
        let set = catalog_query(
            ep,
            catalog_sql::primary_keys_sql(&db, database, schema),
            "primary keys",
            cancel,
        )
        .await?;
        let mut pks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in &set.rows {
            pks.entry(cell_or_empty(row, 0))
                .or_default()
                .push(cell_or_empty(row, 1));
        }
        for (table, cols) in pks {
            if let Some(t) = table_mut(model, &table) {
                t.primary_key = cols;
            }
        }
    }

    if scope.wants(ObjectKind::Index) {
        let set = catalog_query(
            ep,
            catalog_sql::indexes_sql(&db, database, schema),
            "indexes",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let Some(t) = table_mut(model, &cell_or_empty(row, 0)) else {
                continue;
            };
            add_index_row(t, &db, row);
        }
    }

    if scope.wants(ObjectKind::ForeignKey) {
        let set = catalog_query(
            ep,
            catalog_sql::foreign_keys_sql(&db, database, schema),
            "foreign keys",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let name = cell_or_empty(row, 1);
            let ref_table = scoped(&cell_or_empty(row, 3));
            let Some(t) = table_mut(model, &cell_or_empty(row, 0)) else {
                continue;
            };
            let (col, ref_col) = (cell_or_empty(row, 2), cell_or_empty(row, 4));
            match t.foreign_keys.iter_mut().find(|f| f.name == name) {
                Some(f) => {
                    f.columns.push(col);
                    f.ref_columns.push(ref_col);
                }
                None => t.foreign_keys.push(FkDef {
                    name,
                    columns: vec![col],
                    ref_table,
                    ref_columns: vec![ref_col],
                    on_delete: fk_action(cell(row, 6)),
                    on_update: fk_action(cell(row, 7)),
                }),
            }
        }
    }

    if scope.wants(ObjectKind::Check) {
        let set = catalog_query(
            ep,
            catalog_sql::checks_sql(&db, database, schema),
            "check constraints",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let Some(t) = table_mut(model, &cell_or_empty(row, 0)) else {
                continue;
            };
            let raw = cell_or_empty(row, 2);
            let raw = if matches!(db, DatabaseType::MySQL) {
                mysql_unescape_check(&raw)
            } else {
                raw
            };
            t.checks.push(CheckDef {
                name: cell_or_empty(row, 1),
                expression: strip_check_keyword(&raw),
            });
        }
    }

    let unqualify = |text: String| mysql_unqualify(&db, database.or(Some(&ep.conn.database)), text);

    if scope.wants(ObjectKind::View) {
        let set = catalog_query(
            ep,
            catalog_sql::views_sql(&db, database, schema),
            "views",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let name = scoped(&cell_or_empty(row, 0));
            model.views.insert(
                name.clone(),
                DefinitionDef {
                    name,
                    table: None,
                    routine_kind: None,
                    definition: unqualify(cell_or_empty(row, 1)),
                },
            );
        }
    }

    if scope.wants(ObjectKind::Routine) {
        let set = catalog_query(
            ep,
            catalog_sql::routines_sql(&db, database, schema),
            "routines",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let name = scoped(&cell_or_empty(row, 0));
            let kind = if cell_or_empty(row, 1).eq_ignore_ascii_case("PROCEDURE") {
                RoutineKind::Procedure
            } else {
                RoutineKind::Function
            };
            let mut definition = cell_or_empty(row, 2);
            if matches!(db, DatabaseType::MySQL) {
                check_cancel(cancel)?;
                definition = mysql_show_create(ep, &name, kind).await?;
            }
            model.routines.insert(
                name.clone(),
                DefinitionDef {
                    name,
                    table: None,
                    routine_kind: Some(kind),
                    definition: unqualify(definition),
                },
            );
        }
    }

    if scope.wants(ObjectKind::Trigger) {
        let set = catalog_query(
            ep,
            catalog_sql::triggers_sql(&db, database, schema),
            "triggers",
            cancel,
        )
        .await?;
        for row in &set.rows {
            let table = scoped(&cell_or_empty(row, 1));
            if !scope.table_passes(&table) {
                continue;
            }
            let name = cell_or_empty(row, 0);
            model.triggers.insert(
                trigger_key(&table, &name),
                DefinitionDef {
                    name,
                    table: Some(table),
                    routine_kind: None,
                    definition: unqualify(cell_or_empty(row, 2)),
                },
            );
        }
    }
    Ok(())
}

/// Tabel di model berdasarkan nama dari katalog (relatif ke schema yang dipilih).
fn table_mut<'a>(model: &'a mut SchemaModel, table: &str) -> Option<&'a mut TableDef> {
    let key = scoped_key(&model.db, table, model.schema.as_deref());
    model.tables.get_mut(&key)
}

/// Buang kualifikasi `` `db`. `` dari definisi MySQL agar skrip bisa dijalankan
/// di database tujuan dengan nama lain.
fn mysql_unqualify(db: &DatabaseType, database: Option<&str>, text: String) -> String {
    match (db, database.map(str::trim).filter(|d| !d.is_empty())) {
        (DatabaseType::MySQL, Some(d)) => text.replace(&format!("{}.", quote_ident(db, d)), ""),
        _ => text,
    }
}

/// Teks `CREATE PROCEDURE|FUNCTION` lengkap dari `SHOW CREATE`.
async fn mysql_show_create(ep: &Endpoint, name: &str, kind: RoutineKind) -> Result<String, String> {
    let (what, header) = match kind {
        RoutineKind::Procedure => ("PROCEDURE", "Create Procedure"),
        RoutineKind::Function => ("FUNCTION", "Create Function"),
    };
    let sql = format!(
        "SHOW CREATE {what} {}",
        quote_qualified(&DatabaseType::MySQL, name)
    );
    let set = ep
        .query(&sql)
        .await
        .map_err(|e| format!("Reading routine {name} failed: {e}"))?;
    Ok(set
        .value_by_header(Some(header))
        .unwrap_or_default()
        .to_string())
}

async fn fetch_sqlite(
    ep: &Endpoint,
    scope: &FetchScope,
    cancel: &AtomicBool,
    model: &mut SchemaModel,
) -> Result<(), String> {
    let db = DatabaseType::SQLite;
    let master = ep
        .query("SELECT type, name, tbl_name, sql FROM sqlite_master WHERE sql IS NOT NULL")
        .await?;
    let keys: Vec<String> = model.tables.keys().cloned().collect();
    for key in &keys {
        check_cancel(cancel)?;
        let q = quote_ident(&db, key);
        let mut table = TableDef {
            name: key.clone(),
            ..Default::default()
        };
        if scope.wants(ObjectKind::Table)
            || scope.wants(ObjectKind::Column)
            || scope.wants(ObjectKind::PrimaryKey)
        {
            // cid, name, type, notnull, dflt_value, pk
            let set = ep.query(&format!("PRAGMA table_info({q})")).await?;
            let mut pk: Vec<(u32, String)> = Vec::new();
            for row in &set.rows {
                let name = cell_or_empty(row, 1);
                let pos: u32 = cell_or_empty(row, 5).parse().unwrap_or(0);
                if pos > 0 {
                    pk.push((pos, name.clone()));
                }
                table.columns.push(ColumnDef {
                    name,
                    data_type: cell_or_empty(row, 2),
                    nullable: cell_or_empty(row, 3) != "1",
                    default: cell(row, 4),
                    ..Default::default()
                });
            }
            pk.sort();
            table.primary_key = pk.into_iter().map(|(_, n)| n).collect();
        }
        if scope.wants(ObjectKind::Index) {
            // seq, name, unique, origin, partial
            let list = ep.query(&format!("PRAGMA index_list({q})")).await?;
            for row in &list.rows {
                if cell_or_empty(row, 3) == "pk" {
                    continue;
                }
                let name = cell_or_empty(row, 1);
                check_cancel(cancel)?;
                // seqno, cid, name
                let info = ep
                    .query(&format!("PRAGMA index_info({})", quote_ident(&db, &name)))
                    .await?;
                let mut cols: Vec<(u32, String)> = info
                    .rows
                    .iter()
                    .map(|r| {
                        (
                            cell_or_empty(r, 0).parse().unwrap_or(0),
                            cell_or_empty(r, 2),
                        )
                    })
                    .collect();
                cols.sort();
                table.indexes.push(IndexDef {
                    name,
                    columns: cols.into_iter().map(|(_, c)| c).collect(),
                    unique: cell_or_empty(row, 2) == "1",
                    ..Default::default()
                });
            }
            table.indexes.sort_by(|a, b| a.name.cmp(&b.name));
        }
        if scope.wants(ObjectKind::ForeignKey) {
            // id, seq, table, from, to, on_update, on_delete, match
            let set = ep.query(&format!("PRAGMA foreign_key_list({q})")).await?;
            let mut by_id: BTreeMap<u32, Vec<&Vec<String>>> = BTreeMap::new();
            for row in &set.rows {
                by_id
                    .entry(cell_or_empty(row, 0).parse().unwrap_or(0))
                    .or_default()
                    .push(row);
            }
            for (id, mut rows) in by_id {
                rows.sort_by_key(|r| cell_or_empty(r, 1).parse::<u32>().unwrap_or(0));
                let first = rows[0];
                table.foreign_keys.push(FkDef {
                    name: format!("fk_{key}_{id}"),
                    columns: rows.iter().map(|r| cell_or_empty(r, 3)).collect(),
                    ref_table: cell_or_empty(first, 2),
                    ref_columns: rows.iter().map(|r| cell_or_empty(r, 4)).collect(),
                    on_delete: fk_action(cell(first, 6)),
                    on_update: fk_action(cell(first, 5)),
                });
            }
        }
        if scope.wants(ObjectKind::Check)
            && let Some(sql) = master
                .rows
                .iter()
                .find(|r| cell_or_empty(r, 0) == "table" && &cell_or_empty(r, 1) == key)
                .and_then(|r| cell(r, 3))
        {
            table.checks = parse_sqlite_checks(&sql);
        }
        model.tables.insert(key.clone(), table);
    }

    // FK tanpa kolom tujuan (`REFERENCES users`) menunjuk primary key tabel itu.
    let pks: BTreeMap<String, Vec<String>> = model
        .tables
        .iter()
        .map(|(k, t)| (k.clone(), t.primary_key.clone()))
        .collect();
    for t in model.tables.values_mut() {
        for fk in &mut t.foreign_keys {
            if fk.ref_columns.iter().all(|c| c.is_empty())
                && let Some(pk) = pks.get(&fk.ref_table)
            {
                fk.ref_columns = pk.clone();
            }
        }
    }

    for row in &master.rows {
        let kind = cell_or_empty(row, 0);
        let name = cell_or_empty(row, 1);
        let table = cell_or_empty(row, 2);
        let definition = cell_or_empty(row, 3);
        match kind.as_str() {
            "view" if scope.wants(ObjectKind::View) => {
                model.views.insert(
                    name.clone(),
                    DefinitionDef {
                        name,
                        table: None,
                        routine_kind: None,
                        definition,
                    },
                );
            }
            "trigger" if scope.wants(ObjectKind::Trigger) && scope.table_passes(&table) => {
                model.triggers.insert(
                    trigger_key(&table, &name),
                    DefinitionDef {
                        name,
                        table: Some(table),
                        routine_kind: None,
                        definition,
                    },
                );
            }
            _ => {}
        }
    }
    Ok(())
}

/// Ambil check constraint dari `CREATE TABLE` SQLite. Check tanpa nama diberi
/// nama `check_<n>` (berurutan).
pub(crate) fn parse_sqlite_checks(sql: &str) -> Vec<CheckDef> {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = Vec::new();
    let mut unnamed = 0;
    // Token kata terakhir di luar kutip, untuk mencari `CONSTRAINT <nama>`.
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' || c == '`' || c == '[' {
            let close = if c == '[' { ']' } else { c };
            let start = i + 1;
            i += 1;
            while i < chars.len() && chars[i] != close {
                i += 1;
            }
            words.push(chars[start..i.min(chars.len())].iter().collect());
            i += 1;
            continue;
        }
        if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if word.eq_ignore_ascii_case("check") {
                let mut j = i;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == '(' {
                    let (expr, end) = balanced(&chars, j);
                    let n = words.len();
                    let name = if n >= 2 && words[n - 2].eq_ignore_ascii_case("constraint") {
                        words[n - 1].clone()
                    } else {
                        unnamed += 1;
                        format!("check_{unnamed}")
                    };
                    out.push(CheckDef {
                        name,
                        expression: expr.trim().to_string(),
                    });
                    words.clear();
                    i = end;
                    continue;
                }
            }
            words.push(word);
            continue;
        }
        if c == ',' {
            words.clear();
        }
        i += 1;
    }
    out
}

/// Isi kurung seimbang mulai `chars[open] == '('`; kembalikan isi dan indeks
/// setelah kurung tutup.
fn balanced(chars: &[char], open: usize) -> (String, usize) {
    let mut depth = 0;
    let mut quote: Option<char> = None;
    let mut i = open;
    while i < chars.len() {
        let c = chars[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '\'' | '"' | '`' => quote = Some(c),
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return (chars[open + 1..i].iter().collect(), i + 1);
                    }
                }
                _ => {}
            },
        }
        i += 1;
    }
    (chars[open + 1..].iter().collect(), chars.len())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::data_transfer::catalog::Endpoint;
    use crate::models::enums::{DatabasePool, DatabaseType};
    use crate::models::structs::ConnectionConfig;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    /// Endpoint SQLite in-memory (satu koneksi) yang sudah menjalankan `ddl`.
    pub(crate) async fn sqlite_endpoint(ddl: &str) -> Endpoint {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("sqlite memory");
        if !ddl.trim().is_empty() {
            sqlx::raw_sql(sqlx::AssertSqlSafe(ddl.to_string()))
                .execute(&pool)
                .await
                .expect("fixture ddl");
        }
        Endpoint::new(
            ConnectionConfig {
                connection_type: DatabaseType::SQLite,
                ..Default::default()
            },
            Some(DatabasePool::SQLite(Arc::new(pool))),
            None,
        )
        .connect()
        .await
        .expect("connect")
    }

    const SHOP: &str = "
        CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT UNIQUE);
        CREATE TABLE orders (
            id INTEGER PRIMARY KEY,
            user_id INTEGER REFERENCES users(id) ON DELETE CASCADE,
            total REAL DEFAULT 0 CHECK (total >= 0)
        );
        CREATE INDEX orders_user ON orders(user_id);
        CREATE VIEW v_orders AS SELECT id, total FROM orders;
        CREATE TRIGGER trg_orders AFTER INSERT ON orders BEGIN SELECT 1; END;
    ";

    #[tokio::test]
    async fn fetch_sqlite_schema_reads_all_kinds() {
        let ep = sqlite_endpoint(SHOP).await;
        let m = fetch_schema(&ep, &FetchScope::default(), &AtomicBool::new(false))
            .await
            .expect("fetch");
        assert_eq!(m.tables.len(), 2, "{:?}", m.tables.keys());
        let orders = &m.tables["orders"];
        assert_eq!(orders.indexes.len(), 1, "{:?}", orders.indexes);
        assert_eq!(orders.indexes[0].name, "orders_user");
        assert_eq!(orders.indexes[0].columns, vec!["user_id".to_string()]);
        assert_eq!(orders.foreign_keys[0].ref_table, "users");
        assert_eq!(orders.foreign_keys[0].ref_columns, vec!["id".to_string()]);
        assert_eq!(orders.foreign_keys[0].on_delete.as_deref(), Some("CASCADE"));
        assert_eq!(orders.checks.len(), 1);
        assert!(orders.checks[0].expression.contains("total >= 0"));
        assert_eq!(orders.primary_key, vec!["id".to_string()]);
        let total = orders.columns.iter().find(|c| c.name == "total").unwrap();
        assert_eq!(total.default.as_deref(), Some("0"));
        // NULL dari executor bukan teks default.
        let user_id = orders.columns.iter().find(|c| c.name == "user_id").unwrap();
        assert_eq!(user_id.default, None);
        assert!(m.views.contains_key("v_orders"));
        assert_eq!(
            m.triggers["orders.trg_orders"].table.as_deref(),
            Some("orders")
        );
        assert!(m.routines.is_empty());
        // Indeks UNIQUE kolom ikut terbaca, primary key tidak.
        assert!(m.tables["users"].indexes.iter().all(|i| i.unique));
    }

    #[tokio::test]
    async fn fetch_respects_kinds_and_filter() {
        let ep = sqlite_endpoint(SHOP).await;
        let scope = FetchScope {
            kinds: [ObjectKind::Table, ObjectKind::Column]
                .into_iter()
                .collect(),
            table_filter: Some("ord*".into()),
            schema: None,
        };
        let m = fetch_schema(&ep, &scope, &AtomicBool::new(false))
            .await
            .expect("fetch");
        assert_eq!(m.tables.keys().collect::<Vec<_>>(), vec!["orders"]);
        assert!(m.tables["orders"].indexes.is_empty());
        assert!(m.views.is_empty());
        assert!(m.triggers.is_empty());
    }

    #[tokio::test]
    async fn fetch_stops_when_cancelled() {
        let ep = sqlite_endpoint(SHOP).await;
        let r = fetch_schema(&ep, &FetchScope::default(), &AtomicBool::new(true)).await;
        assert_eq!(r, Err("Cancelled".to_string()));
    }

    fn row(cells: &[&str]) -> Vec<String> {
        cells.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn mysql_default_literals_are_quoted_and_extras_read() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            mysql_column_attrs(Some("active"), ""),
            (s("'active'"), false, None)
        );
        assert_eq!(mysql_column_attrs(Some(""), ""), (s("''"), false, None));
        assert_eq!(
            mysql_column_attrs(Some("it's"), ""),
            (s("'it''s'"), false, None)
        );
        assert_eq!(mysql_column_attrs(Some("0"), ""), (s("'0'"), false, None));
        assert_eq!(
            mysql_column_attrs(Some("b'1'"), ""),
            (s("b'1'"), false, None)
        );
        assert_eq!(
            mysql_column_attrs(None, "auto_increment"),
            (None, true, None)
        );
        assert_eq!(
            mysql_column_attrs(
                Some("CURRENT_TIMESTAMP"),
                "DEFAULT_GENERATED on update CURRENT_TIMESTAMP"
            ),
            (s("CURRENT_TIMESTAMP"), false, s("CURRENT_TIMESTAMP"))
        );
        assert_eq!(
            mysql_column_attrs(Some("uuid()"), "DEFAULT_GENERATED"),
            (s("(uuid())"), false, None)
        );
    }

    #[test]
    fn mysql_check_clause_is_unescaped() {
        assert_eq!(
            mysql_unescape_check(r"(`s` in (_utf8mb4\'a\',_utf8mb4\'b\'))"),
            "(`s` in (_utf8mb4'a',_utf8mb4'b'))"
        );
    }

    #[test]
    fn triggers_are_keyed_by_table() {
        assert_eq!(trigger_key("t1", "trg"), "t1.trg");
        assert_ne!(trigger_key("t1", "trg"), trigger_key("t2", "trg"));
    }

    #[test]
    fn schema_keys_are_relative_to_the_picked_schema() {
        let pg = DatabaseType::PostgreSQL;
        let ms = DatabaseType::MsSQL;
        assert_eq!(scoped_key(&pg, "staging.orders", Some("staging")), "orders");
        assert_eq!(scoped_key(&pg, "orders", Some("public")), "orders");
        assert_eq!(scoped_key(&pg, "other.t", Some("staging")), "other.t");
        assert_eq!(scoped_key(&ms, "dbo.orders", None), "orders");
        assert_eq!(scoped_key(&ms, "sales.orders", Some("sales")), "orders");
        assert_eq!(
            key_in_scope(&pg, "staging.orders", Some("staging")).as_deref(),
            Some("orders")
        );
        assert_eq!(
            key_in_scope(&pg, "prod.orders", Some("prod")).as_deref(),
            Some("orders")
        );
        assert_eq!(key_in_scope(&pg, "prod.orders", Some("staging")), None);
    }

    #[test]
    fn index_rows_carry_kind_prefix_desc_include_and_predicate() {
        let pg = DatabaseType::PostgreSQL;
        let mut t = TableDef::default();
        let n = crate::data_transfer::NULL_MARKER;
        add_index_row(
            &mut t,
            &pg,
            &row(&[
                "t", "ix", "a", "1", "NO", "btree", "DESC", "NO", "(a > 0)", "NO", n,
            ]),
        );
        add_index_row(
            &mut t,
            &pg,
            &row(&[
                "t", "ix", "b", "2", "NO", "btree", "", "YES", "(a > 0)", "NO", n,
            ]),
        );
        add_index_row(
            &mut t,
            &pg,
            &row(&[
                "t", "t_a_key", "a", "1", "YES", "btree", "", "NO", n, "YES", n,
            ]),
        );
        let ix = &t.indexes[0];
        assert_eq!(ix.columns, vec!["a".to_string()]);
        assert_eq!(ix.column_options, vec![" DESC".to_string()]);
        assert_eq!(ix.include, vec!["b".to_string()]);
        assert_eq!(ix.predicate.as_deref(), Some("(a > 0)"));
        assert!(!ix.constraint);
        assert!(t.indexes[1].constraint);

        let my = DatabaseType::MySQL;
        let mut t = TableDef::default();
        add_index_row(
            &mut t,
            &my,
            &row(&[
                "t", "ft", "body", "1", "NO", "FULLTEXT", "", "NO", n, "NO", n,
            ]),
        );
        add_index_row(
            &mut t,
            &my,
            &row(&[
                "t", "ix", "name", "1", "NO", "BTREE", "", "NO", n, "NO", "10",
            ]),
        );
        assert_eq!(t.indexes[0].kind.as_deref(), Some("FULLTEXT"));
        assert_eq!(t.indexes[0].method, None);
        assert_eq!(t.indexes[1].column_options, vec!["(10)".to_string()]);
    }

    #[test]
    fn sqlite_checks_are_parsed_with_names() {
        let sql = "CREATE TABLE t (a INT CHECK (a > 0), b TEXT, \
                   CONSTRAINT b_len CHECK (length(b) < 5), CHECK ((a) < 10))";
        let checks = parse_sqlite_checks(sql);
        assert_eq!(
            checks
                .iter()
                .map(|c| (c.name.as_str(), c.expression.as_str()))
                .collect::<Vec<_>>(),
            vec![
                ("check_1", "a > 0"),
                ("b_len", "length(b) < 5"),
                ("check_2", "(a) < 10"),
            ]
        );
    }
}
