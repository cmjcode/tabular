//! Skrip migrasi dari [`SchemaDiff`]: satu statement DDL per entri, dalam
//! urutan dependensi (lihat [`forward_script`]). Murni; tidak ada I/O.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::diff::{ChangeKind, ObjectKey, ObjectSnapshot, SchemaChange, SchemaDiff};
use super::diff::{SchemaCompareOptions, diff_schema};
use super::model::*;
use crate::data_transfer::compare_structure::{
    ColumnAttribute, ColumnDiff, ColumnDiffKind, StructureResult, StructureSyncParts,
    structure_sync_statements, types_match,
};
use crate::data_transfer::types::{Logical, SourceColumn, map_type, parse_type};
use crate::models::enums::DatabaseType;
use crate::schema_objects::sql::{
    ConstraintKind, ForeignKeyDraft, add_check_sql, add_foreign_key_sql, create_index_sql,
    drop_constraint_sql, drop_foreign_key_sql, drop_index_sql, drop_routine_sql, drop_trigger_sql,
    drop_view_sql, quote_ident, quote_qualified,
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
pub(crate) fn is_body_statement(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    if !(upper.starts_with("CREATE") || upper.starts_with("ALTER")) {
        return false;
    }
    let head: String = upper
        .split(|c: char| c == '(' || c == '\n')
        .next()
        .unwrap_or("")
        .to_string();
    head.split_whitespace()
        .take_while(|w| *w != "AS")
        .any(|w| matches!(w, "PROCEDURE" | "FUNCTION" | "TRIGGER" | "VIEW"))
}

/// Statement yang menghapus objek atau kolom.
pub(crate) fn is_drop_statement(sql: &str) -> bool {
    let upper = sql.trim_start().to_ascii_uppercase();
    upper.starts_with("DROP ")
        || (upper.starts_with("ALTER TABLE") && upper.split_whitespace().any(|w| w == "DROP"))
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
    Views,
    Routines,
    Triggers,
}

const PHASES: usize = Phase::Triggers as usize + 1;

struct Builder<'a> {
    src: &'a DatabaseType,
    dst: &'a DatabaseType,
    phases: Vec<Vec<String>>,
    manual: Vec<String>,
    sqlite_rebuild: BTreeSet<(String, &'static str)>,
}

impl Builder<'_> {
    fn push(&mut self, phase: Phase, sql: String) {
        let sql = sql.trim();
        if sql.starts_with("--") {
            self.manual.push(sql.trim_end_matches(';').to_string());
            return;
        }
        let sql = sql.trim_end_matches(';').trim_end().to_string();
        if !sql.is_empty() {
            self.phases[phase as usize].push(sql);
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
        quote_qualified(self.dst, t)
    }
}

/// Susun skrip maju dari `diff`. Urutan: drop trigger → drop view → drop
/// routine → drop FK/check → drop indeks → buat/ubah/drop tabel → indeks →
/// FK → check → view → routine → trigger.
pub fn forward_script(diff: &SchemaDiff, opts: &ScriptOptions) -> MigrationScript {
    let mut b = Builder {
        src: &diff.source_db,
        dst: &diff.target_db,
        phases: vec![Vec::new(); PHASES],
        manual: Vec::new(),
        sqlite_rebuild: BTreeSet::new(),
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
    MigrationScript {
        statements: b.phases.into_iter().flatten().collect(),
        warnings: Vec::new(),
        manual: b.manual,
    }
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
                let sql = drop_foreign_key_sql(b.dst, &table, &d.name);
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
                match drop_constraint_sql(b.dst, &table, ConstraintKind::Check, &d.name) {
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

fn create_index(b: &mut Builder, phase: Phase, table: &str, s: &IndexDef) {
    // Autoindex SQLite (constraint UNIQUE) dibuat ulang sebagai indeks unik bernama.
    let name = if s.name.starts_with("sqlite_autoindex_") {
        let bare = table.rsplit('.').next().unwrap_or(table);
        format!("{bare}_{}_key", s.columns.join("_"))
    } else {
        s.name.clone()
    };
    let method = if b.same_engine() {
        s.method.as_deref()
    } else {
        None
    };
    let sql = create_index_sql(b.dst, table, &name, &s.columns, s.unique, method);
    b.push(phase, sql);
}

fn drop_index(b: &mut Builder, table: &str, d: &IndexDef) {
    if d.name.starts_with("sqlite_autoindex_") {
        b.sqlite_rebuild
            .insert((table.to_string(), "unique constraints"));
        return;
    }
    let sql = drop_index_sql(b.dst, table, &d.name);
    b.push(Phase::DropIndexes, sql);
}

fn add_fk(b: &mut Builder, table: &str, s: &FkDef) {
    let draft = ForeignKeyDraft {
        name: s.name.clone(),
        columns: s.columns.join(", "),
        ref_table: s.ref_table.clone(),
        ref_columns: s.ref_columns.join(", "),
        on_delete: s.on_delete.clone().unwrap_or_default(),
        on_update: s.on_update.clone().unwrap_or_default(),
    };
    match add_foreign_key_sql(b.dst, table, &draft) {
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
    match add_check_sql(b.dst, table, &s.name, &s.expression) {
        Ok(sql) => b.push(Phase::Checks, sql),
        Err(e) => b.manual(format!("-- manual: {e} ({table}.{})", s.name)),
    }
}

/// Definisi kolom untuk `CREATE TABLE` / `ADD COLUMN`.
fn column_def_sql(b: &Builder, c: &ColumnDef, primary_key: bool) -> String {
    let mut sql = format!(
        "{} {}",
        quote_ident(b.dst, &c.name),
        map_type(b.src, b.dst, &c.data_type, primary_key)
    );
    if b.same_engine()
        && let Some(d) = c
            .default
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
    {
        sql.push_str(&format!(" DEFAULT {d}"));
    }
    if !c.nullable || primary_key {
        sql.push_str(" NOT NULL");
    }
    sql
}

fn script_table(b: &mut Builder, c: &SchemaChange) {
    match (c.kind, &c.source, &c.target) {
        (ChangeKind::Create, Some(ObjectSnapshot::Table(t)), _) => {
            let mut defs: Vec<String> = t
                .columns
                .iter()
                .map(|col| {
                    format!(
                        "  {}",
                        column_def_sql(b, col, t.primary_key.contains(&col.name))
                    )
                })
                .collect();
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
                        quote_qualified(b.dst, &fk.ref_table),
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
            let sql = format!(
                "ALTER TABLE {table_q} {add} {}",
                column_def_sql(b, s, false)
            );
            b.push(Phase::Columns, sql);
        }
        (ChangeKind::Drop, _, Some(ObjectSnapshot::Column(d))) => {
            let sql = format!(
                "ALTER TABLE {table_q} DROP COLUMN {}",
                quote_ident(b.dst, &d.name)
            );
            b.push(Phase::Columns, sql);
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
            if b.same_engine() && s.default != d.default {
                let col = quote_ident(b.dst, &d.name);
                match (b.dst, s.default.as_deref()) {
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

fn script_definition(b: &mut Builder, c: &SchemaChange) {
    let key: &ObjectKey = &c.key;
    if !b.same_engine() {
        let what = match c.kind {
            ChangeKind::Create => "create",
            ChangeKind::Drop => "drop",
            ChangeKind::Alter => "update",
        };
        b.manual(format!(
            "-- manual: {what} {} {} by hand ({} definitions are not translated to {})",
            kind_word(key.kind),
            key.display(),
            b.src.as_db_str(),
            b.dst.as_db_str()
        ));
        return;
    }
    let def = |snap: &Option<ObjectSnapshot>| match snap {
        Some(ObjectSnapshot::Definition(d)) => Some(d.clone()),
        _ => None,
    };
    let (src, dst) = (def(&c.source), def(&c.target));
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
                let sql = drop_view_sql(b.dst, &d.name, false);
                b.push(Phase::DropViews, sql);
            }
            ObjectKind::Routine => {
                let kind = d.routine_kind.unwrap_or(RoutineKind::Function);
                let sql = drop_routine_sql(b.dst, &d.name, kind);
                b.push(Phase::DropRoutines, sql);
            }
            _ => {
                let table = d.table.clone().unwrap_or_default();
                let sql = drop_trigger_sql(b.dst, &table, &d.name);
                b.push(Phase::DropTriggers, sql);
            }
        }
    }
    if let Some(s) = &src
        && c.kind != ChangeKind::Drop
    {
        let phase = match key.kind {
            ObjectKind::View => Phase::Views,
            ObjectKind::Routine => Phase::Routines,
            _ => Phase::Triggers,
        };
        b.push(phase, s.definition.clone());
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
                    && narrower(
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

/// `new` menampung lebih sedikit nilai daripada `old`.
fn narrower(new: &Logical, old: &Logical) -> bool {
    use Logical::*;
    let int_rank = |l: &Logical| match l {
        Bool => Some(0),
        SmallInt => Some(1),
        Int => Some(2),
        BigInt => Some(3),
        _ => None,
    };
    let text_len = |l: &Logical| match l {
        Char(n) | Varchar(n) => Some(n.unwrap_or(u32::MAX)),
        Text => Some(u32::MAX),
        _ => None,
    };
    if let (Some(a), Some(b)) = (int_rank(new), int_rank(old)) {
        return a < b;
    }
    if let (Some(a), Some(b)) = (text_len(new), text_len(old)) {
        return a < b;
    }
    match (new, old) {
        (Decimal(Some((p, s))), Decimal(Some((p2, s2)))) => p < p2 || s < s2,
        (Float, Double) => true,
        (n, Decimal(_) | Float | Double) if int_rank(n).is_some() => true,
        (Float, Decimal(_)) => true,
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
