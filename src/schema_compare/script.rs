//! Skrip migrasi dari [`SchemaDiff`]: satu statement DDL per entri, dalam
//! urutan dependensi (lihat [`forward_script`]). Murni; tidak ada I/O.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::diff::{ChangeKind, ObjectKey, ObjectSnapshot, SchemaChange, SchemaDiff};
use super::diff::{SchemaCompareOptions, definition_identifiers, diff_schema};
use super::model::*;
use crate::data_transfer::compare_structure::{
    ColumnAttribute, ColumnDiff, ColumnDiffKind, StructureResult, StructureSyncParts,
    structure_sync_statements, types_match,
};
use crate::data_transfer::types::{Logical, SourceColumn, map_type, parse_type};
use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::{
    ConstraintKind, ForeignKeyDraft, add_check_sql, add_foreign_key_sql, drop_constraint_sql,
    drop_foreign_key_sql, drop_index_sql, drop_routine_sql, drop_trigger_sql, drop_view_sql,
    quote_ident, quote_qualified,
};

/// Opsi penyusunan skrip.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptOptions {
    /// Sertakan perubahan Drop (bawaan: tidak; drop hanya dicatat sebagai
    /// `-- skipped drop:`).
    pub include_drops: bool,
    /// Jenis objek yang masuk skrip.
    pub kinds: BTreeSet<ObjectKind>,
}

impl Default for ScriptOptions {
    fn default() -> Self {
        Self {
            include_drops: false,
            kinds: ObjectKind::ALL.into_iter().collect(),
        }
    }
}

/// Skrip migrasi: statement yang bisa dijalankan (tanpa pemisah di akhir),
/// peringatan, dan baris `-- manual:` / `-- skipped drop:` yang tidak dijalankan.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationScript {
    pub statements: Vec<String>,
    pub warnings: Vec<String>,
    pub manual: Vec<String>,
}

/// Statement yang membawa body (view, routine, trigger): MySQL perlu
/// `DELIMITER`, MsSQL harus berdiri sendiri dalam satu batch.
/// Buang baris komentar `--` dan baris kosong di awal statement.
fn strip_leading_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    while rest.starts_with("--") {
        rest = match rest.find('\n') {
            Some(i) => rest[i + 1..].trim_start(),
            None => "",
        };
    }
    rest
}

/// Definisi yang tidak bisa dijalankan: kosong atau hanya komentar
/// (objek terenkripsi, atau user tanpa izin membaca definisinya).
fn is_blank_definition(text: &str) -> bool {
    strip_leading_comments(text).trim().is_empty()
}

pub(crate) fn is_body_statement(sql: &str) -> bool {
    let upper = strip_leading_comments(sql).to_ascii_uppercase();
    if !(upper.starts_with("CREATE") || upper.starts_with("ALTER")) {
        return false;
    }
    let head: String = upper.split(['(', '\n']).next().unwrap_or("").to_string();
    head.split_whitespace()
        .take_while(|w| *w != "AS")
        .any(|w| matches!(w, "PROCEDURE" | "FUNCTION" | "TRIGGER" | "VIEW"))
}

/// Statement yang menghapus objek atau kolom.
/// `ALTER COLUMN .. DROP NOT NULL / DEFAULT / IDENTITY / EXPRESSION` tidak
/// menghapus objek atau data.
pub(crate) fn is_drop_statement(sql: &str) -> bool {
    let upper = strip_leading_comments(sql).to_ascii_uppercase();
    if upper.starts_with("DROP ") {
        return true;
    }
    if !upper.starts_with("ALTER TABLE") {
        return false;
    }
    let words: Vec<&str> = upper.split_whitespace().collect();
    words.last() == Some(&"DROP")
        || words.windows(2).any(|w| {
            w[0] == "DROP" && !matches!(w[1], "NOT" | "DEFAULT" | "IDENTITY" | "EXPRESSION")
        })
}

impl MigrationScript {
    /// Skrip teks untuk ditinjau atau disimpan. Peringatan dan baris manual
    /// di atas sebagai komentar. MySQL membungkus routine/trigger/view dengan
    /// `DELIMITER ;;`; MsSQL menutup setiap statement dengan `GO`.
    pub fn render(&self, db: &DatabaseType) -> String {
        let mut out = String::new();
        for w in &self.warnings {
            out.push_str(&format!("-- warning: {w}\n"));
        }
        for m in &self.manual {
            out.push_str(m);
            out.push('\n');
        }
        if !out.is_empty() {
            out.push('\n');
        }
        for st in &self.statements {
            match db {
                DatabaseType::MsSQL => {
                    out.push_str(st);
                    out.push_str("\nGO\n");
                }
                DatabaseType::MySQL if is_body_statement(st) => {
                    out.push_str(&format!("DELIMITER ;;\n{st};;\nDELIMITER ;\n"));
                }
                _ => {
                    out.push_str(st);
                    out.push_str(";\n");
                }
            }
        }
        out
    }

    pub fn has_drops(&self) -> bool {
        self.statements.iter().any(|s| is_drop_statement(s))
    }
}

/// Fase skrip, dalam urutan eksekusi.
#[derive(Clone, Copy)]
enum Phase {
    DropTriggers = 0,
    DropViews,
    DropRoutines,
    DropForeignKeys,
    DropChecks,
    DropIndexes,
    CreateTables,
    Columns,
    PrimaryKeys,
    DropTables,
    Indexes,
    ForeignKeys,
    Checks,
    Routines,
    Views,
    Triggers,
}

const PHASES: usize = Phase::Triggers as usize + 1;

struct Builder<'a> {
    src: &'a DatabaseType,
    dst: &'a DatabaseType,
    phases: Vec<Vec<String>>,
    manual: Vec<String>,
    sqlite_rebuild: BTreeSet<(String, &'static str)>,
    /// Schema target (bukan schema bawaan) untuk mengkualifikasi DDL tabel.
    schema: Option<String>,
    /// Source dan target memakai schema bernama beda: teks definisi menyebut
    /// schema source, jadi tidak dijalankan apa adanya.
    schemas_differ: bool,
    /// `(nama, sql, definisi)` view yang dibuat / di-drop; diurutkan menurut
    /// dependensi antar view di akhir.
    view_creates: Vec<(String, String, String)>,
    view_drops: Vec<(String, String, String)>,
}

/// Schema bukan bawaan, atau `None`.
fn explicit_schema(db: &DatabaseType, schema: Option<&str>) -> Option<String> {
    let s = schema.map(str::trim).filter(|s| !s.is_empty())?;
    let default = match db {
        DatabaseType::PostgreSQL => s == "public",
        DatabaseType::MsSQL => s.eq_ignore_ascii_case("dbo"),
        _ => true,
    };
    (!default).then(|| s.to_string())
}

impl Builder<'_> {
    /// Keluaran builder SQL. Builder menandai langkah yang tidak bisa
    /// dijalankan dengan awalan `-- manual:` (kontrak builder); teks definisi
    /// tidak pernah lewat sini.
    fn push(&mut self, phase: Phase, sql: String) {
        let sql = sql.trim();
        if sql.starts_with("-- manual:") {
            self.manual(sql.trim_end_matches(';').to_string());
            return;
        }
        let sql = sql.trim_end_matches(';').trim_end().to_string();
        if !sql.is_empty() {
            self.phases[phase as usize].push(sql);
        }
    }

    /// Teks definisi (view, routine, trigger) apa adanya, tanpa menebak isinya.
    fn push_definition(&mut self, phase: Phase, sql: &str) {
        let sql = sql.trim().trim_end_matches(';').trim_end().to_string();
        self.phases[phase as usize].push(sql);
    }

    /// Nama objek tabel di target, dikualifikasi schema target bila perlu.
    fn obj(&self, name: &str) -> String {
        match &self.schema {
            Some(s) if !name.contains('.') => format!("{s}.{name}"),
            _ => name.to_string(),
        }
    }

    fn manual(&mut self, line: String) {
        if !self.manual.contains(&line) {
            self.manual.push(line);
        }
    }

    fn same_engine(&self) -> bool {
        self.src == self.dst
    }

    fn table_q(&self, t: &str) -> String {
        quote_qualified(self.dst, &self.obj(t))
    }
}

/// Susun skrip maju dari `diff`. Urutan: drop trigger → drop view → drop
/// routine → drop FK/check → drop indeks → buat/ubah/drop tabel → indeks →
/// FK → check → view → routine → trigger.
pub fn forward_script(diff: &SchemaDiff, opts: &ScriptOptions) -> MigrationScript {
    let src_schema = explicit_schema(&diff.source_db, diff.source_schema.as_deref());
    let dst_schema = explicit_schema(&diff.target_db, diff.target_schema.as_deref());
    let schemas_differ = match (diff.source_schema.as_deref(), diff.target_schema.as_deref()) {
        (Some(a), Some(b)) => !a.trim().eq_ignore_ascii_case(b.trim()),
        _ => false,
    } && (src_schema.is_some() || dst_schema.is_some());
    let mut b = Builder {
        src: &diff.source_db,
        dst: &diff.target_db,
        phases: vec![Vec::new(); PHASES],
        manual: Vec::new(),
        sqlite_rebuild: BTreeSet::new(),
        schema: dst_schema,
        schemas_differ,
        view_creates: Vec::new(),
        view_drops: Vec::new(),
    };
    for change in &diff.changes {
        if !opts.kinds.contains(&change.key.kind) {
            continue;
        }
        if change.kind == ChangeKind::Drop && !opts.include_drops {
            b.manual(format!(
                "-- skipped drop: {} {}",
                kind_word(change.key.kind),
                change.key.display()
            ));
            continue;
        }
        script_change(&mut b, change);
    }
    for (table, what) in std::mem::take(&mut b.sqlite_rebuild) {
        b.manual(format!("-- manual: rebuild table {table} to change {what}"));
    }
    // View: buat yang dibutuhkan dulu; drop yang bergantung dulu.
    let creates = std::mem::take(&mut b.view_creates);
    for i in dependency_order(&creates) {
        b.push_definition(Phase::Views, &creates[i].1);
    }
    let drops = std::mem::take(&mut b.view_drops);
    for i in dependency_order(&drops).into_iter().rev() {
        let sql = drops[i].1.clone();
        b.push(Phase::DropViews, sql);
    }
    MigrationScript {
        statements: b.phases.into_iter().flatten().collect(),
        warnings: Vec::new(),
        manual: b.manual,
    }
}

/// Bagian nama terakhir tanpa kutip, huruf kecil (`"s"."v"` → `v`).
fn bare_lower(name: &str) -> String {
    let head = name.split('(').next().unwrap_or(name);
    head.rsplit('.')
        .next()
        .unwrap_or(head)
        .trim_matches(|c| matches!(c, '"' | '`' | '[' | ']'))
        .to_lowercase()
}

/// Urutan topologis `(nama, sql, definisi)`: objek yang disebut definisi
/// objek lain datang lebih dulu. Siklus: sisanya menurut urutan masukan.
fn dependency_order(items: &[(String, String, String)]) -> Vec<usize> {
    let names: Vec<String> = items.iter().map(|(n, _, _)| bare_lower(n)).collect();
    let deps: Vec<Vec<usize>> = items
        .iter()
        .enumerate()
        .map(|(i, (_, _, def))| {
            let ids = definition_identifiers(def);
            names
                .iter()
                .enumerate()
                .filter(|(j, n)| *j != i && names[i] != **n && ids.contains(*n))
                .map(|(j, _)| j)
                .collect()
        })
        .collect();
    let mut done = vec![false; items.len()];
    let mut out = Vec::with_capacity(items.len());
    while out.len() < items.len() {
        let mut progressed = false;
        for i in 0..items.len() {
            if !done[i] && deps[i].iter().all(|&d| done[d]) {
                done[i] = true;
                out.push(i);
                progressed = true;
            }
        }
        if !progressed {
            for (i, d) in done.iter_mut().enumerate() {
                if !*d {
                    *d = true;
                    out.push(i);
                }
            }
        }
    }
    out
}

fn kind_word(kind: ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Table => "table",
        ObjectKind::Column => "column",
        ObjectKind::PrimaryKey => "primary key",
        ObjectKind::Index => "index",
        ObjectKind::ForeignKey => "foreign key",
        ObjectKind::Check => "check",
        ObjectKind::View => "view",
        ObjectKind::Routine => "routine",
        ObjectKind::Trigger => "trigger",
    }
}

fn script_change(b: &mut Builder, c: &SchemaChange) {
    let table = c.key.table.clone().unwrap_or_default();
    match c.key.kind {
        ObjectKind::Table => script_table(b, c),
        ObjectKind::Column => script_column(b, &table, c),
        ObjectKind::PrimaryKey => script_primary_key(b, &table, c),
        ObjectKind::Index => {
            if let Some(ObjectSnapshot::Index(d)) = &c.target
                && c.kind != ChangeKind::Create
            {
                drop_index(b, &table, d);
            }
            if let Some(ObjectSnapshot::Index(s)) = &c.source
                && c.kind != ChangeKind::Drop
            {
                create_index(b, Phase::Indexes, &table, s);
            }
        }
        ObjectKind::ForeignKey => {
            if matches!(b.dst, DatabaseType::SQLite) {
                b.sqlite_rebuild.insert((table, "foreign keys"));
                return;
            }
            if let Some(ObjectSnapshot::ForeignKey(d)) = &c.target
                && c.kind != ChangeKind::Create
            {
                let sql = drop_foreign_key_sql(b.dst, &b.obj(&table), &d.name);
                b.push(Phase::DropForeignKeys, sql);
            }
            if let Some(ObjectSnapshot::ForeignKey(s)) = &c.source
                && c.kind != ChangeKind::Drop
            {
                add_fk(b, &table, s);
            }
        }
        ObjectKind::Check => {
            if matches!(b.dst, DatabaseType::SQLite) {
                b.sqlite_rebuild.insert((table, "check constraints"));
                return;
            }
            if let Some(ObjectSnapshot::Check(d)) = &c.target
                && c.kind != ChangeKind::Create
            {
                match drop_constraint_sql(b.dst, &b.obj(&table), ConstraintKind::Check, &d.name) {
                    Ok(sql) => b.push(Phase::DropChecks, sql),
                    Err(e) => b.manual(format!("-- manual: {e} ({table}.{})", d.name)),
                }
            }
            if let Some(ObjectSnapshot::Check(s)) = &c.source
                && c.kind != ChangeKind::Drop
            {
                add_check(b, &table, s);
            }
        }
        ObjectKind::View | ObjectKind::Routine | ObjectKind::Trigger => script_definition(b, c),
    }
}

/// Kolom indeks: identifier dikutip, ekspresi (`lower(email)`) apa adanya.
fn index_part(db: &DatabaseType, col: &str) -> String {
    let c = col.trim();
    if !c.is_empty() && c.chars().all(|ch| ch.is_alphanumeric() || ch == '_') {
        quote_ident(db, c)
    } else {
        c.to_string()
    }
}

fn create_index(b: &mut Builder, phase: Phase, table: &str, s: &IndexDef) {
    // Autoindex SQLite (constraint UNIQUE) dibuat ulang sebagai indeks unik bernama.
    let name = if s.name.starts_with("sqlite_autoindex_") {
        let bare = table.rsplit('.').next().unwrap_or(table);
        format!("{bare}_{}_key", s.columns.join("_"))
    } else {
        s.name.clone()
    };
    let same = b.same_engine();
    if !same && (s.kind.is_some() || s.predicate.is_some()) {
        let what = s.kind.as_deref().unwrap_or("partial").to_ascii_lowercase();
        b.manual(format!(
            "-- manual: create {what} index {table}.{name} by hand ({} indexes are not translated to {})",
            b.src.as_db_str(),
            b.dst.as_db_str()
        ));
        return;
    }
    let dst = b.dst.clone();
    let table_q = b.table_q(table);
    let name_q = quote_ident(&dst, &name);
    let quote_list = |cols: &[String]| {
        cols.iter()
            .map(|c| index_part(&dst, c))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if same && s.constraint && matches!(dst, DatabaseType::PostgreSQL | DatabaseType::MsSQL) {
        b.push(
            phase,
            format!(
                "ALTER TABLE {table_q} ADD CONSTRAINT {name_q} UNIQUE ({})",
                quote_list(&s.columns)
            ),
        );
        return;
    }
    let cols = s
        .columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let opt = if same { s.column_option(i) } else { "" };
            format!("{}{opt}", index_part(&dst, c))
        })
        .collect::<Vec<_>>()
        .join(", ");
    let unique = if s.unique { "UNIQUE " } else { "" };
    let method = if same {
        s.method.as_deref().map(str::trim).filter(|m| !m.is_empty())
    } else {
        None
    };
    let include = if same && !s.include.is_empty() {
        format!(" INCLUDE ({})", quote_list(&s.include))
    } else {
        String::new()
    };
    let predicate = match s.predicate.as_deref().map(str::trim) {
        Some(p) if same && !p.is_empty() => format!(" WHERE {p}"),
        _ => String::new(),
    };
    let sql = match dst {
        DatabaseType::PostgreSQL => {
            let using = method.map(|m| format!(" USING {m}")).unwrap_or_default();
            format!(
                "CREATE {unique}INDEX {name_q} ON {table_q}{using} ({cols}){include}{predicate}"
            )
        }
        DatabaseType::MySQL => {
            let kind = match s.kind.as_deref() {
                Some(k) if same => format!("{} ", k.to_ascii_uppercase()),
                _ => String::new(),
            };
            let unique = if kind.is_empty() { unique } else { "" };
            let using = match method {
                Some(m) if !m.eq_ignore_ascii_case("btree") => {
                    format!(" USING {}", m.to_ascii_uppercase())
                }
                _ => String::new(),
            };
            format!("CREATE {unique}{kind}INDEX {name_q} ON {table_q} ({cols}){using}")
        }
        DatabaseType::MsSQL => {
            let clustered = if method.is_some_and(|m| m.eq_ignore_ascii_case("clustered")) {
                "CLUSTERED "
            } else {
                ""
            };
            format!(
                "CREATE {unique}{clustered}INDEX {name_q} ON {table_q} ({cols}){include}{predicate}"
            )
        }
        _ => format!("CREATE {unique}INDEX {name_q} ON {table_q} ({cols}){predicate}"),
    };
    b.push(phase, sql);
}

fn drop_index(b: &mut Builder, table: &str, d: &IndexDef) {
    if d.name.starts_with("sqlite_autoindex_") {
        b.sqlite_rebuild
            .insert((table.to_string(), "unique constraints"));
        return;
    }
    // Indeks milik constraint UNIQUE tidak bisa di-DROP INDEX.
    let sql = if d.constraint && matches!(b.dst, DatabaseType::PostgreSQL | DatabaseType::MsSQL) {
        format!(
            "ALTER TABLE {} DROP CONSTRAINT {}",
            b.table_q(table),
            quote_ident(b.dst, &d.name)
        )
    } else {
        drop_index_sql(b.dst, &b.obj(table), &d.name)
    };
    b.push(Phase::DropIndexes, sql);
}

fn add_fk(b: &mut Builder, table: &str, s: &FkDef) {
    let draft = ForeignKeyDraft {
        name: s.name.clone(),
        columns: s.columns.join(", "),
        ref_table: b.obj(&s.ref_table),
        ref_columns: s.ref_columns.join(", "),
        on_delete: s.on_delete.clone().unwrap_or_default(),
        on_update: s.on_update.clone().unwrap_or_default(),
    };
    match add_foreign_key_sql(b.dst, &b.obj(table), &draft) {
        Ok(sql) => b.push(Phase::ForeignKeys, sql),
        Err(e) => b.manual(format!("-- manual: {e} ({table}.{})", s.name)),
    }
}

fn add_check(b: &mut Builder, table: &str, s: &CheckDef) {
    if !b.same_engine() {
        b.manual(format!(
            "-- manual: translate check {} on {table} to {}: {}",
            s.name,
            b.dst.as_db_str(),
            s.expression
        ));
        return;
    }
    match add_check_sql(b.dst, &b.obj(table), &s.name, &s.expression) {
        Ok(sql) => b.push(Phase::Checks, sql),
        Err(e) => b.manual(format!("-- manual: {e} ({table}.{})", s.name)),
    }
}

/// Default PostgreSQL dari sequence (`nextval('t_id_seq'::regclass)`).
fn is_pg_sequence_default(d: &str) -> bool {
    d.trim().to_ascii_lowercase().starts_with("nextval(")
}

/// Tipe serial PostgreSQL untuk tipe integer, atau `None`.
fn pg_serial_type(ty: &str) -> Option<&'static str> {
    match ty.trim().to_ascii_lowercase().as_str() {
        "integer" | "int" | "int4" => Some("serial"),
        "bigint" | "int8" => Some("bigserial"),
        "smallint" | "int2" => Some("smallserial"),
        _ => None,
    }
}

/// Definisi kolom untuk `CREATE TABLE` / `ADD COLUMN` / MySQL `MODIFY COLUMN`:
/// tipe, identity, default, NOT NULL, lalu MySQL `ON UPDATE` dan `AUTO_INCREMENT`.
fn column_def_sql(b: &mut Builder, table: &str, c: &ColumnDef, primary_key: bool) -> String {
    let same = b.same_engine();
    let mut ty = map_type(b.src, b.dst, &c.data_type, primary_key);
    let mut default = c
        .default
        .as_deref()
        .map(str::trim)
        .filter(|d| same && !d.is_empty())
        .map(str::to_string);
    let mut identity = None;
    if same && matches!(b.dst, DatabaseType::PostgreSQL) {
        if let Some(d) = default.clone()
            && is_pg_sequence_default(&d)
        {
            // Sequence di luar cakupan compare: serial membuat sequence-nya sendiri.
            match pg_serial_type(&ty) {
                Some(serial) => ty = serial.to_string(),
                None => b.manual(format!(
                    "-- manual: {table}.{} uses sequence default {d}; create the sequence and set the default by hand",
                    c.name
                )),
            }
            default = None;
        }
        if let Some(id) = c.identity.as_deref().filter(|i| !i.trim().is_empty()) {
            identity = Some(format!(" GENERATED {} AS IDENTITY", id.trim()));
        }
    }
    let mut sql = format!("{} {ty}", quote_ident(b.dst, &c.name));
    if let Some(id) = identity {
        sql.push_str(&id);
    }
    if let Some(d) = default {
        sql.push_str(&format!(" DEFAULT {d}"));
    }
    if !c.nullable || primary_key {
        sql.push_str(" NOT NULL");
    }
    if same && matches!(b.dst, DatabaseType::MySQL) {
        if let Some(u) = c.on_update.as_deref().filter(|u| !u.trim().is_empty()) {
            sql.push_str(&format!(" ON UPDATE {}", u.trim()));
        }
        if c.auto_increment {
            sql.push_str(" AUTO_INCREMENT");
        }
    }
    sql
}

fn script_table(b: &mut Builder, c: &SchemaChange) {
    match (c.kind, &c.source, &c.target) {
        (ChangeKind::Create, Some(ObjectSnapshot::Table(t)), _) => {
            let mut defs: Vec<String> = Vec::new();
            for col in &t.columns {
                let pk = t.primary_key.contains(&col.name);
                defs.push(format!("  {}", column_def_sql(b, &t.name, col, pk)));
            }
            if !t.primary_key.is_empty() {
                defs.push(format!(
                    "  PRIMARY KEY ({})",
                    t.primary_key
                        .iter()
                        .map(|k| quote_ident(b.dst, k))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            let sqlite = matches!(b.dst, DatabaseType::SQLite);
            if sqlite {
                // SQLite tidak bisa menambah FK setelah tabel ada.
                for fk in &t.foreign_keys {
                    let mut line = format!(
                        "  FOREIGN KEY ({}) REFERENCES {} ({})",
                        fk.columns
                            .iter()
                            .map(|x| quote_ident(b.dst, x))
                            .collect::<Vec<_>>()
                            .join(", "),
                        quote_qualified(b.dst, &b.obj(&fk.ref_table)),
                        fk.ref_columns
                            .iter()
                            .map(|x| quote_ident(b.dst, x))
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    if let Some(a) = &fk.on_delete {
                        line.push_str(&format!(" ON DELETE {a}"));
                    }
                    if let Some(a) = &fk.on_update {
                        line.push_str(&format!(" ON UPDATE {a}"));
                    }
                    defs.push(line);
                }
            }
            if b.same_engine() {
                for ck in &t.checks {
                    let named = if ck.name.starts_with("check_") && sqlite {
                        String::new()
                    } else {
                        format!("CONSTRAINT {} ", quote_ident(b.dst, &ck.name))
                    };
                    defs.push(format!("  {named}CHECK ({})", ck.expression));
                }
            } else {
                for ck in &t.checks {
                    add_check(b, &t.name, ck);
                }
            }
            let sql = format!(
                "CREATE TABLE {} (\n{}\n)",
                b.table_q(&t.name),
                defs.join(",\n")
            );
            b.push(Phase::CreateTables, sql);
            for ix in &t.indexes {
                create_index(b, Phase::Indexes, &t.name, ix);
            }
            if !sqlite {
                for fk in &t.foreign_keys {
                    add_fk(b, &t.name, fk);
                }
            }
        }
        (ChangeKind::Drop, _, Some(ObjectSnapshot::Table(t))) => {
            let sql = format!("DROP TABLE {}", b.table_q(&t.name));
            b.push(Phase::DropTables, sql);
        }
        _ => {}
    }
}

fn to_source(c: &ColumnDef) -> SourceColumn {
    SourceColumn {
        name: c.name.clone(),
        data_type: c.data_type.clone(),
        nullable: c.nullable,
        primary_key: false,
    }
}

fn script_column(b: &mut Builder, table: &str, c: &SchemaChange) {
    let table_q = b.table_q(table);
    match (c.kind, &c.source, &c.target) {
        (ChangeKind::Create, Some(ObjectSnapshot::Column(s)), _) => {
            if matches!(b.dst, DatabaseType::SQLite)
                && !s.nullable
                && (s.default.is_none() || !b.same_engine())
            {
                b.manual(format!(
                    "-- manual: SQLite cannot add NOT NULL column {table}.{} without a default",
                    s.name
                ));
                return;
            }
            let add = if matches!(b.dst, DatabaseType::MsSQL) {
                "ADD"
            } else {
                "ADD COLUMN"
            };
            let def = column_def_sql(b, table, s, false);
            let sql = format!("ALTER TABLE {table_q} {add} {def}");
            b.push(Phase::Columns, sql);
        }
        (ChangeKind::Drop, _, Some(ObjectSnapshot::Column(d))) => {
            let sql = format!(
                "ALTER TABLE {table_q} DROP COLUMN {}",
                quote_ident(b.dst, &d.name)
            );
            b.push(Phase::Columns, sql);
        }
        (ChangeKind::Alter, Some(ObjectSnapshot::Column(s)), Some(ObjectSnapshot::Column(d)))
            if b.same_engine() && matches!(b.dst, DatabaseType::MySQL) =>
        {
            // MODIFY COLUMN menulis ulang seluruh definisi kolom: bawa default,
            // ON UPDATE dan AUTO_INCREMENT agar tidak hilang.
            let nullable_reported = c.details.iter().any(|x| x.starts_with("Nullable:"));
            let merged = ColumnDef {
                name: d.name.clone(),
                data_type: if types_match(&s.data_type, &d.data_type, b.src, b.dst) {
                    d.data_type.clone()
                } else {
                    s.data_type.clone()
                },
                nullable: if nullable_reported || s.nullable == d.nullable {
                    s.nullable
                } else {
                    d.nullable
                },
                ..s.clone()
            };
            let def = column_def_sql(b, table, &merged, false);
            b.push(
                Phase::Columns,
                format!("ALTER TABLE {table_q} MODIFY COLUMN {def}"),
            );
        }
        (ChangeKind::Alter, Some(ObjectSnapshot::Column(s)), Some(ObjectSnapshot::Column(d))) => {
            let mut changed = Vec::new();
            if !types_match(&s.data_type, &d.data_type, b.src, b.dst) {
                changed.push(ColumnAttribute::Type);
            }
            if s.nullable != d.nullable {
                changed.push(ColumnAttribute::Nullable);
            }
            if !changed.is_empty() {
                let result = StructureResult {
                    diffs: vec![ColumnDiff {
                        name: d.name.clone(),
                        kind: ColumnDiffKind::Changed,
                        source: Some(to_source(s)),
                        target: Some(to_source(d)),
                        changed,
                    }],
                    ..Default::default()
                };
                for sql in structure_sync_statements(
                    &result,
                    b.src,
                    b.dst,
                    &table_q,
                    StructureSyncParts::default(),
                ) {
                    b.push(Phase::Columns, sql);
                }
            }
            if b.same_engine() && s.identity != d.identity {
                b.manual(format!(
                    "-- manual: change the identity of {table}.{} to {}",
                    d.name,
                    s.identity.as_deref().unwrap_or("none")
                ));
            }
            if b.same_engine() && s.default != d.default {
                let col = quote_ident(b.dst, &d.name);
                match (b.dst, s.default.as_deref()) {
                    (DatabaseType::PostgreSQL, Some(v)) if is_pg_sequence_default(v) => {
                        b.manual(format!(
                            "-- manual: {table}.{} now uses sequence default {v}; create the sequence and set the default by hand",
                            d.name
                        ))
                    }
                    (DatabaseType::PostgreSQL | DatabaseType::MySQL, Some(v)) => b.push(
                        Phase::Columns,
                        format!("ALTER TABLE {table_q} ALTER COLUMN {col} SET DEFAULT {v}"),
                    ),
                    (DatabaseType::PostgreSQL | DatabaseType::MySQL, None) => b.push(
                        Phase::Columns,
                        format!("ALTER TABLE {table_q} ALTER COLUMN {col} DROP DEFAULT"),
                    ),
                    _ => b.manual(format!(
                        "-- manual: change the default of {table}.{} to {}",
                        d.name,
                        s.default.as_deref().unwrap_or("none")
                    )),
                }
            }
        }
        _ => {}
    }
}

fn script_primary_key(b: &mut Builder, table: &str, c: &SchemaChange) {
    let cols = |snap: &Option<ObjectSnapshot>| match snap {
        Some(ObjectSnapshot::PrimaryKey(v)) => v.clone(),
        _ => Vec::new(),
    };
    let (new_pk, old_pk) = (cols(&c.source), cols(&c.target));
    let table_q = b.table_q(table);
    let bare = table.rsplit('.').next().unwrap_or(table);
    match b.dst {
        DatabaseType::SQLite => {
            b.sqlite_rebuild
                .insert((table.to_string(), "the primary key"));
            return;
        }
        DatabaseType::MsSQL if !old_pk.is_empty() => {
            b.manual(format!(
                "-- manual: drop the primary key constraint of {table} before changing it"
            ));
            return;
        }
        _ => {}
    }
    if !old_pk.is_empty() {
        let sql = match b.dst {
            DatabaseType::MySQL => format!("ALTER TABLE {table_q} DROP PRIMARY KEY"),
            _ => format!(
                "ALTER TABLE {table_q} DROP CONSTRAINT IF EXISTS {}",
                quote_ident(b.dst, &format!("{bare}_pkey"))
            ),
        };
        b.push(Phase::PrimaryKeys, sql);
    }
    if !new_pk.is_empty() {
        let sql = format!(
            "ALTER TABLE {table_q} ADD PRIMARY KEY ({})",
            new_pk
                .iter()
                .map(|k| quote_ident(b.dst, k))
                .collect::<Vec<_>>()
                .join(", ")
        );
        b.push(Phase::PrimaryKeys, sql);
    }
}

/// Buang `DEFINER=<user>@<host>` dari kepala definisi MySQL (sebelum kata
/// kunci objeknya) agar objek dibuat atas nama user yang menjalankan skrip.
fn strip_mysql_definer(text: &str) -> String {
    let upper = text.to_ascii_uppercase();
    let Some(pos) = upper.find("DEFINER=") else {
        return text.to_string();
    };
    let head_end = [
        " PROCEDURE ",
        " FUNCTION ",
        " TRIGGER ",
        " VIEW ",
        " EVENT ",
    ]
    .iter()
    .filter_map(|k| upper.find(k))
    .min()
    .unwrap_or(0);
    if pos > head_end {
        return text.to_string();
    }
    let rest = &text[pos + "DEFINER=".len()..];
    let mut end = rest.len();
    let mut quote: Option<char> = None;
    for (i, ch) in rest.char_indices() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if matches!(ch, '`' | '\'' | '"') => quote = Some(ch),
            None if ch.is_whitespace() => {
                end = i;
                break;
            }
            None => {}
        }
    }
    format!("{}{}", &text[..pos], rest[end..].trim_start())
}

fn script_definition(b: &mut Builder, c: &SchemaChange) {
    let key: &ObjectKey = &c.key;
    let verb = match c.kind {
        ChangeKind::Create => "create",
        ChangeKind::Drop => "drop",
        ChangeKind::Alter => "update",
    };
    if !b.same_engine() {
        b.manual(format!(
            "-- manual: {verb} {} {} by hand ({} definitions are not translated to {})",
            kind_word(key.kind),
            key.display(),
            b.src.as_db_str(),
            b.dst.as_db_str()
        ));
        return;
    }
    if b.schemas_differ {
        b.manual(format!(
            "-- manual: {verb} {} {} by hand (its definition names the source schema)",
            kind_word(key.kind),
            key.display()
        ));
        return;
    }
    let def = |snap: &Option<ObjectSnapshot>| match snap {
        Some(ObjectSnapshot::Definition(d)) => Some(d.clone()),
        _ => None,
    };
    let (src, dst) = (def(&c.source), def(&c.target));
    // Definisi yang akan dibuat harus terbaca; bila kosong (terenkripsi atau
    // tanpa izin) objek target tidak di-drop sama sekali.
    if c.kind != ChangeKind::Drop {
        let Some(s) = &src else {
            return;
        };
        if is_blank_definition(&s.definition) {
            b.manual(format!(
                "-- manual: {verb} {} {} by hand (its definition could not be read: encrypted or no permission)",
                kind_word(key.kind),
                key.display()
            ));
            return;
        }
    }
    // PostgreSQL: function/procedure cukup CREATE OR REPLACE (definisi dari
    // pg_get_functiondef sudah memakai OR REPLACE), tanpa drop.
    let replace_in_place = c.kind == ChangeKind::Alter
        && key.kind == ObjectKind::Routine
        && matches!(b.dst, DatabaseType::PostgreSQL)
        && src
            .as_ref()
            .is_some_and(|s| s.definition.to_ascii_uppercase().contains("OR REPLACE"));
    if let Some(d) = &dst
        && c.kind != ChangeKind::Create
        && !replace_in_place
    {
        match key.kind {
            ObjectKind::View => {
                let sql = drop_view_sql(b.dst, &b.obj(&d.name), false);
                b.view_drops
                    .push((d.name.clone(), sql, d.definition.clone()));
            }
            ObjectKind::Routine => {
                let kind = d.routine_kind.unwrap_or(RoutineKind::Function);
                let sql = drop_routine_sql(b.dst, &b.obj(&d.name), kind);
                b.push(Phase::DropRoutines, sql);
            }
            _ => {
                let table = d.table.clone().unwrap_or_default();
                let sql = drop_trigger_sql(b.dst, &b.obj(&table), &d.name);
                b.push(Phase::DropTriggers, sql);
            }
        }
    }
    if let Some(s) = &src
        && c.kind != ChangeKind::Drop
    {
        let text = if matches!(b.dst, DatabaseType::MySQL) {
            strip_mysql_definer(&s.definition)
        } else {
            s.definition.clone()
        };
        match key.kind {
            ObjectKind::View => b
                .view_creates
                .push((s.name.clone(), text, s.definition.clone())),
            ObjectKind::Routine => b.push_definition(Phase::Routines, &text),
            _ => b.push_definition(Phase::Triggers, &text),
        }
    }
}

/// Skrip maju (`up`) dan skrip rollback (`down`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptPair {
    pub up: MigrationScript,
    pub down: MigrationScript,
}

/// `down` = `forward_script(diff_schema(target, source))`, dibatasi pada
/// perubahan yang benar-benar dijalankan `up`, ditambah peringatan untuk
/// data yang dihancurkan `up` dan tidak bisa dipulihkan rollback.
pub fn script_pair(
    source: &SchemaModel,
    target: &SchemaModel,
    opts: &SchemaCompareOptions,
    script: &ScriptOptions,
) -> ScriptPair {
    let up_diff = diff_schema(source, target, opts);
    let mut up = forward_script(&up_diff, script);

    let mut down_diff = diff_schema(target, source, opts);
    // Rollback dijalankan di target: dialek dan schema target.
    down_diff.target_db = target.db.clone();
    down_diff.target_schema = target.schema.clone();
    // Create di down = Drop di up. Bila up tidak men-drop, objek itu masih ada
    // dan down tidak boleh membuatnya lagi.
    if !script.include_drops {
        down_diff.changes.retain(|c| c.kind != ChangeKind::Create);
    }
    let down_opts = ScriptOptions {
        include_drops: true,
        kinds: script.kinds.clone(),
    };
    let mut down = forward_script(&down_diff, &down_opts);

    let executed = |c: &&SchemaChange| {
        script.kinds.contains(&c.key.kind) && (script.include_drops || c.kind != ChangeKind::Drop)
    };
    for c in up_diff.changes.iter().filter(executed) {
        if let Some(w) = data_loss(&up_diff, c) {
            match w {
                Loss::Dropped(what) => {
                    up.warnings.push(format!("Drops data: {what}"));
                    down.warnings
                        .push(format!("Data in {what} is not restored by the rollback"));
                }
                Loss::Narrowed(what) => {
                    up.warnings.push(format!("Narrows type: {what}"));
                    down.warnings.push(format!(
                        "{what} was narrowed; values may have been truncated"
                    ));
                }
            }
        }
    }
    for c in down_diff.changes.iter() {
        if !down_opts.kinds.contains(&c.key.kind) {
            continue;
        }
        if let Some(w) = data_loss(&down_diff, c) {
            match w {
                Loss::Dropped(what) => down.warnings.push(format!("Drops data: {what}")),
                Loss::Narrowed(what) => down.warnings.push(format!("Narrows type: {what}")),
            }
        }
    }
    ScriptPair { up, down }
}

enum Loss {
    Dropped(String),
    Narrowed(String),
}

/// Kehilangan data yang ditimbulkan satu perubahan.
fn data_loss(diff: &SchemaDiff, c: &SchemaChange) -> Option<Loss> {
    match (c.key.kind, c.kind) {
        (ObjectKind::Table, ChangeKind::Drop) => Some(Loss::Dropped(c.key.name.clone())),
        (ObjectKind::Column, ChangeKind::Drop) => Some(Loss::Dropped(c.key.display())),
        (ObjectKind::Column, ChangeKind::Alter) => match (&c.source, &c.target) {
            (Some(ObjectSnapshot::Column(s)), Some(ObjectSnapshot::Column(d)))
                if !types_match(&s.data_type, &d.data_type, &diff.source_db, &diff.target_db)
                    && !widens(
                        &parse_type(&diff.source_db, &s.data_type),
                        &parse_type(&diff.target_db, &d.data_type),
                    ) =>
            {
                Some(Loss::Narrowed(c.key.display()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// `new` terbukti menampung semua nilai `old`. Yang tidak terbukti
/// (termasuk tipe tak dikenal) dianggap menyempit dan diberi peringatan.
fn widens(new: &Logical, old: &Logical) -> bool {
    use Logical::*;
    let int_digits = |l: &Logical| match l {
        Bool => Some(1),
        SmallInt => Some(5),
        Int => Some(10),
        BigInt => Some(19),
        _ => None,
    };
    let text_len = |l: &Logical| match l {
        Char(n) | Varchar(n) => Some(n.unwrap_or(u32::MAX)),
        Text => Some(u32::MAX),
        _ => None,
    };
    if new == old {
        return !matches!(new, Unknown);
    }
    if let (Some(a), Some(b)) = (int_digits(new), int_digits(old)) {
        return a >= b;
    }
    if let (Some(a), Some(b)) = (text_len(new), text_len(old)) {
        return a >= b;
    }
    match (new, old) {
        (Text, o) => !matches!(o, Binary | Unknown),
        (Decimal(None), Decimal(_)) => true,
        (Decimal(Some((p, s))), Decimal(Some((p2, s2)))) => s >= s2 && p - s >= p2 - s2,
        (Decimal(None), o) => int_digits(o).is_some(),
        (Decimal(Some((p, s))), o) => int_digits(o).is_some_and(|d| p - s >= d),
        (Double, Float | SmallInt | Int | Bool) => true,
        (Float, SmallInt | Bool) => true,
        (Timestamp | TimestampTz, Date) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;
    use crate::schema_compare::diff::tests::{col, model, table};
    use crate::schema_compare::diff::{SchemaCompareOptions, diff_schema};

    fn all_kinds(include_drops: bool) -> ScriptOptions {
        ScriptOptions {
            include_drops,
            ..Default::default()
        }
    }

    fn change(
        kind: ObjectKind,
        table: Option<&str>,
        name: &str,
        ck: ChangeKind,
        source: Option<ObjectSnapshot>,
        target: Option<ObjectSnapshot>,
    ) -> SchemaChange {
        SchemaChange {
            key: ObjectKey {
                kind,
                table: table.map(str::to_string),
                name: name.into(),
            },
            kind: ck,
            details: Vec::new(),
            source,
            target,
        }
    }

    fn view(name: &str, def: &str) -> DefinitionDef {
        DefinitionDef {
            name: name.into(),
            table: None,
            routine_kind: None,
            definition: def.into(),
        }
    }

    fn first_words(s: &MigrationScript) -> Vec<String> {
        s.statements
            .iter()
            .map(|st| st.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
            .collect()
    }

    #[test]
    fn script_orders_objects_by_dependency() {
        let pg = DatabaseType::PostgreSQL;
        let mut u = table("u", &[("id", "integer")]);
        u.primary_key = vec!["id".into()];
        let diff = SchemaDiff {
            source_schema: None,
            target_schema: None,
            source_db: pg.clone(),
            target_db: pg.clone(),
            // Sengaja diacak: urutan skrip tidak bergantung urutan diff.
            changes: vec![
                change(
                    ObjectKind::View,
                    None,
                    "v",
                    ChangeKind::Create,
                    Some(ObjectSnapshot::Definition(view(
                        "v",
                        "CREATE VIEW v AS SELECT a FROM t",
                    ))),
                    None,
                ),
                change(
                    ObjectKind::ForeignKey,
                    Some("t"),
                    "t_u_fk",
                    ChangeKind::Create,
                    Some(ObjectSnapshot::ForeignKey(FkDef {
                        name: "t_u_fk".into(),
                        columns: vec!["u_id".into()],
                        ref_table: "u".into(),
                        ref_columns: vec!["id".into()],
                        on_delete: None,
                        on_update: None,
                    })),
                    None,
                ),
                change(
                    ObjectKind::Column,
                    Some("t"),
                    "a",
                    ChangeKind::Alter,
                    Some(ObjectSnapshot::Column(col("a", "bigint"))),
                    Some(ObjectSnapshot::Column(col("a", "integer"))),
                ),
                change(
                    ObjectKind::Table,
                    None,
                    "u",
                    ChangeKind::Create,
                    Some(ObjectSnapshot::Table(u)),
                    None,
                ),
                change(
                    ObjectKind::View,
                    None,
                    "v",
                    ChangeKind::Drop,
                    None,
                    Some(ObjectSnapshot::Definition(view(
                        "v",
                        "CREATE VIEW v AS SELECT 1",
                    ))),
                ),
            ],
        };
        let s = forward_script(&diff, &all_kinds(true));
        assert_eq!(
            first_words(&s),
            vec![
                "DROP VIEW IF",
                "CREATE TABLE \"u\"",
                "ALTER TABLE \"t\"",
                "ALTER TABLE \"t\"",
                "CREATE VIEW v",
            ],
            "{:#?}",
            s.statements
        );
        assert!(
            s.statements[2].contains("TYPE bigint"),
            "{}",
            s.statements[2]
        );
        assert!(
            s.statements[3].contains("FOREIGN KEY"),
            "{}",
            s.statements[3]
        );
        assert!(s.statements.iter().all(|st| !st.trim_end().ends_with(';')));
    }

    #[test]
    fn drops_are_skipped_unless_enabled() {
        let pg = DatabaseType::PostgreSQL;
        let src = model(pg.clone(), vec![table("t", &[("id", "integer")])]);
        let dst = model(
            pg.clone(),
            vec![table("t", &[("id", "integer"), ("note", "text")])],
        );
        let diff = diff_schema(&src, &dst, &SchemaCompareOptions::default());
        let s = forward_script(&diff, &all_kinds(false));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(s.manual.len(), 1);
        assert!(
            s.manual[0].starts_with("-- skipped drop:"),
            "{}",
            s.manual[0]
        );
        assert!(!s.has_drops());
        let s = forward_script(&diff, &all_kinds(true));
        assert_eq!(
            s.statements,
            vec![r#"ALTER TABLE "t" DROP COLUMN "note""#.to_string()]
        );
        assert!(s.has_drops());
    }

    #[test]
    fn cross_engine_definitions_become_manual_lines() {
        let mut src = model(DatabaseType::MySQL, vec![]);
        src.views
            .insert("v".into(), view("v", "CREATE VIEW `v` AS select 1"));
        let mut dst = model(DatabaseType::PostgreSQL, vec![]);
        dst.views
            .insert("v".into(), view("v", "CREATE VIEW v AS SELECT 2"));
        let diff = diff_schema(&src, &dst, &SchemaCompareOptions::default());
        let s = forward_script(&diff, &all_kinds(true));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(s.manual.len(), 1, "{:?}", s.manual);
        assert!(s.manual[0].starts_with("-- manual:") && s.manual[0].contains('v'));
    }

    #[test]
    fn sqlite_fk_change_is_manual() {
        let lite = DatabaseType::SQLite;
        let mut src = table("orders", &[("id", "integer"), ("user_id", "integer")]);
        src.foreign_keys.push(FkDef {
            name: "fk_orders_0".into(),
            columns: vec!["user_id".into()],
            ref_table: "users".into(),
            ref_columns: vec!["id".into()],
            on_delete: None,
            on_update: None,
        });
        let dst = table("orders", &[("id", "integer"), ("user_id", "integer")]);
        let diff = diff_schema(
            &model(lite.clone(), vec![src]),
            &model(lite, vec![dst]),
            &SchemaCompareOptions::default(),
        );
        let s = forward_script(&diff, &all_kinds(true));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(
            s.manual,
            vec!["-- manual: rebuild table orders to change foreign keys".to_string()]
        );
    }

    #[test]
    fn dependent_view_is_recreated_when_base_columns_change() {
        let pg = DatabaseType::PostgreSQL;
        let mut src = model(pg.clone(), vec![table("t", &[("id", "integer")])]);
        src.views
            .insert("v".into(), view("v", "CREATE VIEW v AS SELECT id FROM t"));
        let mut dst = model(pg, vec![table("t", &[("id", "integer"), ("note", "text")])]);
        dst.views = src.views.clone();
        let diff = diff_schema(&src, &dst, &SchemaCompareOptions::default());
        let s = forward_script(&diff, &all_kinds(true));
        assert_eq!(
            first_words(&s),
            vec!["DROP VIEW IF", "ALTER TABLE \"t\"", "CREATE VIEW v"],
            "{:#?}",
            s.statements
        );
    }

    #[test]
    fn render_wraps_mysql_routines_and_mssql_go() {
        let s = MigrationScript {
            statements: vec![
                "ALTER TABLE `t` ADD COLUMN `a` int".into(),
                "CREATE PROCEDURE `p`() BEGIN SELECT 1; END".into(),
            ],
            warnings: vec!["Drops data: t.b".into()],
            manual: vec!["-- manual: something".into()],
        };
        let my = s.render(&DatabaseType::MySQL);
        assert!(my.contains("-- warning: Drops data: t.b"), "{my}");
        assert!(my.contains("-- manual: something"), "{my}");
        assert!(my.contains("ALTER TABLE `t` ADD COLUMN `a` int;\n"), "{my}");
        assert!(
            my.contains("DELIMITER ;;\nCREATE PROCEDURE `p`() BEGIN SELECT 1; END;;\nDELIMITER ;"),
            "{my}"
        );
        let ms = MigrationScript {
            statements: vec!["CREATE VIEW [v] AS SELECT 1".into()],
            warnings: vec![],
            manual: vec![],
        }
        .render(&DatabaseType::MsSQL);
        assert!(ms.contains("CREATE VIEW [v] AS SELECT 1\nGO"), "{ms}");
        // Skrip yang dirender bisa dipecah lagi menjadi statement yang sama.
        let split = crate::schema_objects::exec::split_for_engine(&DatabaseType::MsSQL, &ms);
        assert_eq!(split.len(), 1, "{split:?}");
    }

    mod round_trip {
        use super::super::*;
        use crate::schema_compare::diff::{SchemaCompareOptions, diff_schema};
        use crate::schema_compare::fetch::tests::sqlite_endpoint;
        use crate::schema_compare::fetch::{FetchScope, fetch_schema};
        use std::sync::atomic::AtomicBool;

        const A: &str = "
            CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT, b INTEGER DEFAULT 0);
            CREATE INDEX ix_b ON t(b);
            CREATE VIEW v AS SELECT id, b FROM t;
            CREATE TRIGGER tg AFTER INSERT ON t BEGIN SELECT 1; END;
        ";
        const B: &str = "CREATE TABLE t (id INTEGER PRIMARY KEY, a TEXT);";

        async fn fetch(ep: &crate::data_transfer::catalog::Endpoint) -> SchemaModel {
            fetch_schema(ep, &FetchScope::default(), &AtomicBool::new(false))
                .await
                .expect("fetch")
        }

        #[tokio::test]
        async fn round_trip_up_then_down_restores_target() {
            let a = sqlite_endpoint(A).await;
            let b = sqlite_endpoint(B).await;
            let (ma, mb) = (fetch(&a).await, fetch(&b).await);
            let opts = SchemaCompareOptions::default();
            let pair = script_pair(&ma, &mb, &opts, &ScriptOptions::default());
            assert!(!pair.up.statements.is_empty());
            b.execute(&pair.up.statements).await.expect("up");
            let mb2 = fetch(&b).await;
            let after_up = diff_schema(&ma, &mb2, &opts);
            assert!(after_up.is_empty(), "{:#?}", after_up.changes);
            b.execute(&pair.down.statements).await.expect("down");
            let mb3 = fetch(&b).await;
            let after_down = diff_schema(&mb, &mb3, &opts);
            assert!(after_down.is_empty(), "{:#?}", after_down.changes);
            // Rollback men-drop kolom b yang dibuat up: datanya hilang.
            assert!(
                pair.down.warnings.iter().any(|w| w == "Drops data: t.b"),
                "{:?}",
                pair.down.warnings
            );
        }

        #[tokio::test]
        async fn round_trip_without_drops_keeps_target_only_objects() {
            // Target punya kolom ekstra yang tidak di-drop up; down tidak boleh
            // mencoba membuatnya lagi.
            let a = sqlite_endpoint("CREATE TABLE t (id INTEGER PRIMARY KEY, x TEXT);").await;
            let b = sqlite_endpoint("CREATE TABLE t (id INTEGER PRIMARY KEY, extra TEXT);").await;
            let (ma, mb) = (fetch(&a).await, fetch(&b).await);
            let opts = SchemaCompareOptions::default();
            let pair = script_pair(&ma, &mb, &opts, &ScriptOptions::default());
            b.execute(&pair.up.statements)
                .await
                .unwrap_or_else(|e| panic!("up {:?}: {e}", pair.up.statements));
            b.execute(&pair.down.statements)
                .await
                .unwrap_or_else(|e| panic!("down {:?}: {e}", pair.down.statements));
            let after_down = diff_schema(&mb, &fetch(&b).await, &opts);
            assert!(after_down.is_empty(), "{:#?}", after_down.changes);
        }
    }

    #[test]
    fn rollback_warns_about_dropped_column_data() {
        let lite = DatabaseType::SQLite;
        let src = model(lite.clone(), vec![table("orders", &[("id", "integer")])]);
        let dst = model(
            lite,
            vec![table("orders", &[("id", "integer"), ("note", "text")])],
        );
        let pair = script_pair(
            &src,
            &dst,
            &SchemaCompareOptions::default(),
            &ScriptOptions {
                include_drops: true,
                ..Default::default()
            },
        );
        assert_eq!(
            pair.up.statements,
            vec![r#"ALTER TABLE "orders" DROP COLUMN "note""#.to_string()]
        );
        assert_eq!(
            pair.up.warnings,
            vec!["Drops data: orders.note".to_string()]
        );
        assert!(
            pair.down
                .statements
                .iter()
                .any(|s| s.contains(r#"ADD COLUMN "note""#)),
            "{:?}",
            pair.down.statements
        );
        assert!(
            pair.down
                .warnings
                .contains(&"Data in orders.note is not restored by the rollback".to_string()),
            "{:?}",
            pair.down.warnings
        );
        assert!(
            pair.down
                .render(&DatabaseType::SQLite)
                .contains("-- warning: Data in orders.note is not restored by the rollback")
        );
    }

    fn diff_of(db: DatabaseType, changes: Vec<SchemaChange>) -> SchemaDiff {
        SchemaDiff {
            source_db: db.clone(),
            target_db: db,
            changes,
            source_schema: None,
            target_schema: None,
        }
    }

    fn routine(name: &str, kind: RoutineKind, def: &str) -> DefinitionDef {
        DefinitionDef {
            name: name.into(),
            table: None,
            routine_kind: Some(kind),
            definition: def.into(),
        }
    }

    fn def_change(
        kind: ObjectKind,
        name: &str,
        ck: ChangeKind,
        src: Option<DefinitionDef>,
        dst: Option<DefinitionDef>,
    ) -> SchemaChange {
        change(
            kind,
            None,
            name,
            ck,
            src.map(ObjectSnapshot::Definition),
            dst.map(ObjectSnapshot::Definition),
        )
    }

    #[test]
    fn definition_with_header_comment_is_dropped_and_recreated() {
        let ms = DatabaseType::MsSQL;
        let new = "-- header\nCREATE PROCEDURE p AS SELECT 2";
        let diff = diff_of(
            ms.clone(),
            vec![def_change(
                ObjectKind::Routine,
                "p",
                ChangeKind::Alter,
                Some(routine("p", RoutineKind::Procedure, new)),
                Some(routine(
                    "p",
                    RoutineKind::Procedure,
                    "CREATE PROCEDURE p AS SELECT 1",
                )),
            )],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            s.statements,
            vec!["DROP PROCEDURE [p]".to_string(), new.to_string()]
        );
        assert!(s.manual.is_empty(), "{:?}", s.manual);
        // MySQL: komentar di depan tidak menghalangi DELIMITER.
        let my = MigrationScript {
            statements: vec!["-- c\nCREATE PROCEDURE `p`() BEGIN SELECT 1; END".into()],
            ..Default::default()
        }
        .render(&DatabaseType::MySQL);
        assert!(my.contains("DELIMITER ;;\n-- c\nCREATE PROCEDURE"), "{my}");
    }

    #[test]
    fn empty_definition_is_manual_and_never_dropped() {
        let pg = DatabaseType::PostgreSQL;
        let diff = diff_of(
            pg,
            vec![
                def_change(
                    ObjectKind::View,
                    "v",
                    ChangeKind::Alter,
                    Some(view("v", "  ")),
                    Some(view("v", "CREATE VIEW v AS SELECT 1")),
                ),
                def_change(
                    ObjectKind::Routine,
                    "f()",
                    ChangeKind::Create,
                    Some(routine("f()", RoutineKind::Function, "")),
                    None,
                ),
            ],
        );
        let s = forward_script(&diff, &all_kinds(true));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(s.manual.len(), 2, "{:?}", s.manual);
        assert!(s.manual.iter().all(|m| m.starts_with("-- manual:")));
        assert!(
            s.manual.iter().any(|m| m.contains("view v")),
            "{:?}",
            s.manual
        );
    }

    fn mysql_col(name: &str, ty: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: ty.into(),
            nullable: true,
            ..Default::default()
        }
    }

    #[test]
    fn mysql_create_table_keeps_auto_increment_and_on_update() {
        let my = DatabaseType::MySQL;
        let mut t = TableDef {
            name: "t".into(),
            primary_key: vec!["id".into()],
            ..Default::default()
        };
        t.columns.push(ColumnDef {
            nullable: false,
            auto_increment: true,
            ..mysql_col("id", "int")
        });
        t.columns.push(ColumnDef {
            default: Some("CURRENT_TIMESTAMP".into()),
            on_update: Some("CURRENT_TIMESTAMP".into()),
            ..mysql_col("updated", "timestamp")
        });
        t.columns.push(ColumnDef {
            default: Some("'active'".into()),
            ..mysql_col("status", "varchar(10)")
        });
        let diff = diff_of(
            my,
            vec![change(
                ObjectKind::Table,
                None,
                "t",
                ChangeKind::Create,
                Some(ObjectSnapshot::Table(t)),
                None,
            )],
        );
        let s = forward_script(&diff, &all_kinds(false));
        let sql = &s.statements[0];
        assert!(sql.contains("`id` int NOT NULL AUTO_INCREMENT"), "{sql}");
        assert!(
            sql.contains(
                "`updated` timestamp DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP"
            ),
            "{sql}"
        );
        assert!(
            sql.contains("`status` varchar(10) DEFAULT 'active'"),
            "{sql}"
        );
    }

    #[test]
    fn mysql_modify_column_keeps_default_and_attributes() {
        let my = DatabaseType::MySQL;
        let src = ColumnDef {
            nullable: false,
            default: Some("'active'".into()),
            ..mysql_col("status", "varchar(20)")
        };
        let dst = ColumnDef {
            data_type: "varchar(10)".into(),
            ..src.clone()
        };
        let id_src = ColumnDef {
            nullable: false,
            auto_increment: true,
            ..mysql_col("id", "bigint")
        };
        let id_dst = ColumnDef {
            data_type: "int".into(),
            ..id_src.clone()
        };
        let diff = diff_of(
            my,
            vec![
                change(
                    ObjectKind::Column,
                    Some("t"),
                    "status",
                    ChangeKind::Alter,
                    Some(ObjectSnapshot::Column(src)),
                    Some(ObjectSnapshot::Column(dst)),
                ),
                change(
                    ObjectKind::Column,
                    Some("t"),
                    "id",
                    ChangeKind::Alter,
                    Some(ObjectSnapshot::Column(id_src)),
                    Some(ObjectSnapshot::Column(id_dst)),
                ),
            ],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            s.statements,
            vec![
                "ALTER TABLE `t` MODIFY COLUMN `status` varchar(20) DEFAULT 'active' NOT NULL"
                    .to_string(),
                "ALTER TABLE `t` MODIFY COLUMN `id` bigint NOT NULL AUTO_INCREMENT".to_string(),
            ]
        );
    }

    fn pg_table_with(col: ColumnDef) -> SchemaDiff {
        let t = TableDef {
            name: "t".into(),
            primary_key: vec![col.name.clone()],
            columns: vec![col],
            ..Default::default()
        };
        diff_of(
            DatabaseType::PostgreSQL,
            vec![change(
                ObjectKind::Table,
                None,
                "t",
                ChangeKind::Create,
                Some(ObjectSnapshot::Table(t)),
                None,
            )],
        )
    }

    #[test]
    fn pg_sequence_default_becomes_serial() {
        for (ty, want) in [("integer", "serial"), ("bigint", "bigserial")] {
            let s = forward_script(
                &pg_table_with(ColumnDef {
                    nullable: false,
                    default: Some("nextval('t_id_seq'::regclass)".into()),
                    ..mysql_col("id", ty)
                }),
                &all_kinds(false),
            );
            let sql = &s.statements[0];
            assert!(sql.contains(&format!("\"id\" {want} NOT NULL")), "{sql}");
            assert!(!sql.contains("nextval"), "{sql}");
        }
    }

    #[test]
    fn pg_identity_column_is_generated() {
        let s = forward_script(
            &pg_table_with(ColumnDef {
                nullable: false,
                identity: Some("BY DEFAULT".into()),
                ..mysql_col("id", "integer")
            }),
            &all_kinds(false),
        );
        let sql = &s.statements[0];
        assert!(
            sql.contains("\"id\" integer GENERATED BY DEFAULT AS IDENTITY NOT NULL"),
            "{sql}"
        );
    }

    #[test]
    fn pg_default_change_to_sequence_is_manual() {
        let dst = mysql_col("id", "integer");
        let src = ColumnDef {
            default: Some("nextval('t_id_seq'::regclass)".into()),
            ..dst.clone()
        };
        let diff = diff_of(
            DatabaseType::PostgreSQL,
            vec![change(
                ObjectKind::Column,
                Some("t"),
                "id",
                ChangeKind::Alter,
                Some(ObjectSnapshot::Column(src)),
                Some(ObjectSnapshot::Column(dst)),
            )],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(s.manual.len(), 1, "{:?}", s.manual);
        assert!(s.manual[0].starts_with("-- manual:"), "{:?}", s.manual);
    }

    fn index_create(db: DatabaseType, ix: IndexDef) -> MigrationScript {
        forward_script(
            &diff_of(
                db,
                vec![change(
                    ObjectKind::Index,
                    Some("t"),
                    &ix.name.clone(),
                    ChangeKind::Create,
                    Some(ObjectSnapshot::Index(ix)),
                    None,
                )],
            ),
            &all_kinds(false),
        )
    }

    #[test]
    fn pg_partial_index_keeps_desc_include_and_predicate() {
        let s = index_create(
            DatabaseType::PostgreSQL,
            IndexDef {
                name: "ix".into(),
                columns: vec!["a".into()],
                column_options: vec![" DESC".into()],
                include: vec!["b".into()],
                predicate: Some("(a > 0)".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            s.statements,
            vec![r#"CREATE INDEX "ix" ON "t" ("a" DESC) INCLUDE ("b") WHERE (a > 0)"#.to_string()]
        );
    }

    #[test]
    fn mysql_fulltext_and_prefix_indexes() {
        let s = index_create(
            DatabaseType::MySQL,
            IndexDef {
                name: "ft".into(),
                columns: vec!["body".into()],
                kind: Some("FULLTEXT".into()),
                ..Default::default()
            },
        );
        assert_eq!(
            s.statements,
            vec!["CREATE FULLTEXT INDEX `ft` ON `t` (`body`)".to_string()]
        );
        let s = index_create(
            DatabaseType::MySQL,
            IndexDef {
                name: "ix".into(),
                columns: vec!["name".into(), "id".into()],
                column_options: vec!["(10)".into(), String::new()],
                unique: true,
                ..Default::default()
            },
        );
        assert_eq!(
            s.statements,
            vec!["CREATE UNIQUE INDEX `ix` ON `t` (`name`(10), `id`)".to_string()]
        );
    }

    #[test]
    fn unique_constraint_index_uses_constraint_ddl() {
        let old = IndexDef {
            name: "t_a_key".into(),
            columns: vec!["a".into()],
            unique: true,
            constraint: true,
            ..Default::default()
        };
        let new = IndexDef {
            columns: vec!["a".into(), "b".into()],
            ..old.clone()
        };
        let diff = diff_of(
            DatabaseType::PostgreSQL,
            vec![change(
                ObjectKind::Index,
                Some("t"),
                "t_a_key",
                ChangeKind::Alter,
                Some(ObjectSnapshot::Index(new)),
                Some(ObjectSnapshot::Index(old)),
            )],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            s.statements,
            vec![
                r#"ALTER TABLE "t" DROP CONSTRAINT "t_a_key""#.to_string(),
                r#"ALTER TABLE "t" ADD CONSTRAINT "t_a_key" UNIQUE ("a", "b")"#.to_string(),
            ]
        );
    }

    #[test]
    fn cross_engine_partial_or_fulltext_index_is_manual() {
        let ix = IndexDef {
            name: "ft".into(),
            columns: vec!["body".into()],
            kind: Some("FULLTEXT".into()),
            ..Default::default()
        };
        let mut diff = diff_of(
            DatabaseType::PostgreSQL,
            vec![change(
                ObjectKind::Index,
                Some("t"),
                "ft",
                ChangeKind::Create,
                Some(ObjectSnapshot::Index(ix)),
                None,
            )],
        );
        diff.source_db = DatabaseType::MySQL;
        let s = forward_script(&diff, &all_kinds(false));
        assert!(s.statements.is_empty(), "{:?}", s.statements);
        assert_eq!(s.manual.len(), 1, "{:?}", s.manual);
    }

    #[test]
    fn views_are_ordered_by_dependency() {
        let pg = DatabaseType::PostgreSQL;
        let top = view("a_top", "CREATE VIEW a_top AS SELECT * FROM z_base");
        let base = view("z_base", "CREATE VIEW z_base AS SELECT 1 AS x");
        let creates = diff_of(
            pg.clone(),
            vec![
                def_change(
                    ObjectKind::View,
                    "a_top",
                    ChangeKind::Create,
                    Some(top.clone()),
                    None,
                ),
                def_change(
                    ObjectKind::View,
                    "z_base",
                    ChangeKind::Create,
                    Some(base.clone()),
                    None,
                ),
            ],
        );
        let s = forward_script(&creates, &all_kinds(false));
        assert_eq!(
            first_words(&s),
            vec!["CREATE VIEW z_base", "CREATE VIEW a_top"],
            "{:#?}",
            s.statements
        );
        let drops = diff_of(
            pg,
            vec![
                def_change(ObjectKind::View, "a_top", ChangeKind::Drop, None, Some(top)),
                def_change(
                    ObjectKind::View,
                    "z_base",
                    ChangeKind::Drop,
                    None,
                    Some(base),
                ),
            ],
        );
        // Urutan drop: view yang bergantung dulu. Ubah urutan masukan agar
        // tes tidak lulus karena kebetulan urutan nama.
        let mut drops = drops;
        drops.changes.reverse();
        let s = forward_script(&drops, &all_kinds(true));
        assert!(s.statements[0].contains("a_top"), "{:#?}", s.statements);
        assert!(s.statements[1].contains("z_base"), "{:#?}", s.statements);
    }

    #[test]
    fn dependent_view_closure_is_transitive() {
        let pg = DatabaseType::PostgreSQL;
        let mut src = model(pg.clone(), vec![table("t", &[("id", "bigint")])]);
        src.views.insert(
            "v1".into(),
            view("v1", "CREATE VIEW v1 AS SELECT id FROM t"),
        );
        src.views.insert(
            "v2".into(),
            view("v2", "CREATE VIEW v2 AS SELECT id FROM v1"),
        );
        let mut dst = model(pg, vec![table("t", &[("id", "integer")])]);
        dst.views = src.views.clone();
        let diff = diff_schema(&src, &dst, &SchemaCompareOptions::default());
        let views: Vec<&str> = diff
            .changes
            .iter()
            .filter(|c| c.key.kind == ObjectKind::View)
            .map(|c| c.key.name.as_str())
            .collect();
        assert_eq!(views, vec!["v1", "v2"], "{:#?}", diff.changes);
        let s = forward_script(&diff, &all_kinds(false));
        let pos = |needle: &str| {
            s.statements
                .iter()
                .position(|st| st.starts_with(needle))
                .unwrap_or_else(|| panic!("{needle} missing: {:#?}", s.statements))
        };
        assert!(pos("DROP VIEW IF EXISTS \"v2\"") < pos("DROP VIEW IF EXISTS \"v1\""));
        assert!(pos("CREATE VIEW v1") < pos("CREATE VIEW v2"));
    }

    #[test]
    fn functions_are_created_before_views() {
        let pg = DatabaseType::PostgreSQL;
        let diff = diff_of(
            pg,
            vec![
                def_change(
                    ObjectKind::View,
                    "v",
                    ChangeKind::Create,
                    Some(view("v", "CREATE VIEW v AS SELECT f() AS x")),
                    None,
                ),
                def_change(
                    ObjectKind::Routine,
                    "f()",
                    ChangeKind::Create,
                    Some(routine(
                        "f()",
                        RoutineKind::Function,
                        "CREATE OR REPLACE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1'",
                    )),
                    None,
                ),
            ],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            first_words(&s),
            vec!["CREATE OR REPLACE", "CREATE VIEW v"],
            "{:#?}",
            s.statements
        );
    }

    #[test]
    fn mysql_definer_is_stripped_when_emitting() {
        let diff = diff_of(
            DatabaseType::MySQL,
            vec![def_change(
                ObjectKind::Routine,
                "p",
                ChangeKind::Create,
                Some(routine(
                    "p",
                    RoutineKind::Procedure,
                    "CREATE DEFINER=`root`@`%` PROCEDURE `p`() BEGIN SELECT 'DEFINER=x'; END",
                )),
                None,
            )],
        );
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            s.statements,
            vec!["CREATE PROCEDURE `p`() BEGIN SELECT 'DEFINER=x'; END".to_string()]
        );
    }

    #[test]
    fn drop_detection_ignores_drop_not_null_and_default() {
        for sql in [
            r#"ALTER TABLE "t" ALTER COLUMN "a" DROP NOT NULL"#,
            r#"ALTER TABLE "t" ALTER COLUMN "a" DROP DEFAULT"#,
            r#"ALTER TABLE "t" ALTER COLUMN "a" DROP IDENTITY IF EXISTS"#,
            "CREATE INDEX ix ON t (a)",
        ] {
            assert!(!is_drop_statement(sql), "{sql}");
        }
        for sql in [
            r#"ALTER TABLE "t" DROP COLUMN "a""#,
            "ALTER TABLE `t` DROP `a`",
            r#"ALTER TABLE "t" DROP CONSTRAINT "c""#,
            "DROP VIEW IF EXISTS v",
        ] {
            assert!(is_drop_statement(sql), "{sql}");
        }
    }

    #[test]
    fn any_type_change_not_provably_widening_warns() {
        let my = DatabaseType::MySQL;
        let warns = |src_ty: &str, dst_ty: &str| {
            let pair = script_pair(
                &model(my.clone(), vec![table("t", &[("c", src_ty)])]),
                &model(my.clone(), vec![table("t", &[("c", dst_ty)])]),
                &SchemaCompareOptions::default(),
                &ScriptOptions::default(),
            );
            pair.up.warnings.contains(&"Narrows type: t.c".to_string())
        };
        assert!(warns("int", "text"), "text -> int");
        assert!(warns("varchar(5)", "int"), "int -> varchar(5)");
        assert!(warns("date", "datetime"), "datetime -> date");
        assert!(warns("int", "bigint"), "bigint -> int");
        assert!(!warns("bigint", "int"), "int -> bigint widens");
        assert!(
            !warns("varchar(20)", "varchar(10)"),
            "longer varchar widens"
        );
        assert!(!warns("text", "varchar(10)"), "text widens");
        assert!(!warns("decimal(12,2)", "decimal(10,2)"), "wider decimal");
    }

    #[test]
    fn target_schema_qualifies_table_ddl_and_definitions_become_manual() {
        let pg = DatabaseType::PostgreSQL;
        let mut diff = diff_of(
            pg.clone(),
            vec![
                change(
                    ObjectKind::Column,
                    Some("orders"),
                    "note",
                    ChangeKind::Create,
                    Some(ObjectSnapshot::Column(mysql_col("note", "text"))),
                    None,
                ),
                change(
                    ObjectKind::Index,
                    Some("orders"),
                    "ix",
                    ChangeKind::Create,
                    Some(ObjectSnapshot::Index(IndexDef {
                        name: "ix".into(),
                        columns: vec!["note".into()],
                        ..Default::default()
                    })),
                    None,
                ),
                def_change(
                    ObjectKind::View,
                    "v",
                    ChangeKind::Create,
                    Some(view("v", "CREATE VIEW staging.v AS SELECT 1")),
                    None,
                ),
            ],
        );
        diff.source_schema = Some("staging".into());
        diff.target_schema = Some("prod".into());
        let s = forward_script(&diff, &all_kinds(false));
        assert_eq!(
            s.statements,
            vec![
                r#"ALTER TABLE "prod"."orders" ADD COLUMN "note" text"#.to_string(),
                r#"CREATE INDEX "ix" ON "prod"."orders" ("note")"#.to_string(),
            ]
        );
        assert_eq!(s.manual.len(), 1, "{:?}", s.manual);
        assert!(s.manual[0].contains("view v"), "{:?}", s.manual);
        // Schema bawaan tidak dikualifikasi.
        diff.source_schema = Some("public".into());
        diff.target_schema = Some("public".into());
        let s = forward_script(&diff, &all_kinds(false));
        assert!(
            s.statements[0].starts_with(r#"ALTER TABLE "orders""#),
            "{:?}",
            s.statements
        );
    }

    #[test]
    fn rollback_warns_about_narrowed_type() {
        let my = DatabaseType::MySQL;
        let src = model(my.clone(), vec![table("orders", &[("total", "int")])]);
        let dst = model(my, vec![table("orders", &[("total", "bigint")])]);
        let pair = script_pair(
            &src,
            &dst,
            &SchemaCompareOptions::default(),
            &ScriptOptions::default(),
        );
        assert!(
            pair.down
                .warnings
                .contains(&"orders.total was narrowed; values may have been truncated".to_string()),
            "{:?}",
            pair.down.warnings
        );
    }
}
