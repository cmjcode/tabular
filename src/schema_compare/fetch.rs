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
use crate::schema_objects::sql::{quote_ident, quote_qualified};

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

/// Buang tanda kurung luar yang membungkus seluruh ekspresi: `((a > 0))` → `a > 0`.
pub(crate) fn strip_outer_parens(expr: &str) -> String {
    let mut e = expr.trim();
    loop {
        if !(e.starts_with('(') && e.ends_with(')')) {
            return e.to_string();
        }
        // Pastikan kurung pertama menutup tepat di karakter terakhir.
        let mut depth = 0i32;
        let mut quote: Option<char> = None;
        let mut closes_at_end = false;
        for (i, c) in e.char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None => match c {
                    '\'' | '"' | '`' => quote = Some(c),
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            closes_at_end = i == e.len() - 1;
                            break;
                        }
                    }
                    _ => {}
                },
            }
        }
        if !closes_at_end {
            return e.to_string();
        }
        e = e[1..e.len() - 1].trim();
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

/// Kunci tabel relatif ke schema yang dipilih, atau `None` bila di luar schema.
fn key_in_scope(db: &DatabaseType, table: &str, schema: Option<&str>) -> Option<String> {
    let table = match db {
        DatabaseType::MsSQL => table.strip_prefix("dbo.").unwrap_or(table),
        _ => table,
    };
    let schema = schema.map(str::trim).filter(|s| !s.is_empty());
    let Some(schema) = schema else {
        return Some(table.to_string());
    };
    let default = matches!(
        (db, schema),
        (DatabaseType::PostgreSQL, "public") | (DatabaseType::MsSQL, "dbo")
    );
    match table.split_once('.') {
        Some((s, _)) if s == schema => Some(table.to_string()),
        None if default => Some(table.to_string()),
        _ if !matches!(db, DatabaseType::PostgreSQL | DatabaseType::MsSQL) => {
            Some(table.to_string())
        }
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

    if scope.wants_tables() {
        for name in catalog::list_tables(ep).await? {
            check_cancel(cancel)?;
            let Some(key) = key_in_scope(&db, &name, scope.schema.as_deref()) else {
                continue;
            };
            if !scope.table_passes(&key) {
                continue;
            }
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
        fetch_catalog(ep, scope, cancel, &mut model).await?;
    }
    check_cancel(cancel)?;
    Ok(model)
}

async fn fetch_catalog(
    ep: &Endpoint,
    scope: &FetchScope,
    cancel: &AtomicBool,
    model: &mut SchemaModel,
) -> Result<(), String> {
    let db = model.db.clone();
    let database = ep.database.as_deref();
    let schema = scope.schema.as_deref();
    let with_columns = scope.wants(ObjectKind::Table) || scope.wants(ObjectKind::Column);
    let with_pk = scope.wants(ObjectKind::Table) || scope.wants(ObjectKind::PrimaryKey);

    if with_columns {
        let keys: Vec<String> = model.tables.keys().cloned().collect();
        for key in keys {
            check_cancel(cancel)?;
            let cols = catalog::fetch_columns(ep, &key).await?;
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
                        default: None,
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
                c.default = cell(row, 2);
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
            let index = cell_or_empty(row, 1);
            let Some(t) = table_mut(model, &cell_or_empty(row, 0)) else {
                continue;
            };
            let column = cell_or_empty(row, 2);
            match t.indexes.iter_mut().find(|i| i.name == index) {
                Some(i) => i.columns.push(column),
                None => t.indexes.push(IndexDef {
                    name: index,
                    columns: vec![column],
                    unique: cell_or_empty(row, 4) == "YES",
                    method: index_method(cell(row, 5)),
                }),
            }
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
            let ref_table = cell_or_empty(row, 3);
            let ref_table = if matches!(db, DatabaseType::MsSQL) {
                ref_table
                    .strip_prefix("dbo.")
                    .map(str::to_string)
                    .unwrap_or(ref_table)
            } else {
                ref_table
            };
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
            t.checks.push(CheckDef {
                name: cell_or_empty(row, 1),
                expression: strip_check_keyword(&cell_or_empty(row, 2)),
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
            let name = cell_or_empty(row, 0);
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
            let name = cell_or_empty(row, 0);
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
            let table = cell_or_empty(row, 1);
            if !scope.table_passes(&table) {
                continue;
            }
            let name = cell_or_empty(row, 0);
            model.triggers.insert(
                name.clone(),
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

/// Tabel di model berdasarkan nama dari katalog (MsSQL `dbo.` dibuang).
fn table_mut<'a>(model: &'a mut SchemaModel, table: &str) -> Option<&'a mut TableDef> {
    let key = match model.db {
        DatabaseType::MsSQL => table.strip_prefix("dbo.").unwrap_or(table),
        _ => table,
    };
    model.tables.get_mut(key)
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
                    method: None,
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
                    name.clone(),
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
        assert_eq!(m.triggers["trg_orders"].table.as_deref(), Some("orders"));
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
