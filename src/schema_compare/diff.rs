//! Perbandingan murni dua [`SchemaModel`]: daftar perubahan per objek yang
//! membuat target sama dengan source. Definisi view/routine/trigger
//! dinormalisasi dulu agar format dari engine tidak dianggap perubahan.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::fetch::strip_outer_parens;
use super::model::*;
use crate::data_transfer::compare_structure::{
    ColumnAttribute, ColumnDiffKind, StructureOptions, diff_structure,
};
use crate::data_transfer::types::SourceColumn;
use crate::models::enums::DatabaseType;

/// Opsi perbandingan skema.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SchemaCompareOptions {
    pub case_insensitive_names: bool,
    /// Abaikan perbedaan spasi pada definisi (bawaan: ya).
    pub ignore_whitespace: bool,
    /// Bandingkan NULL / NOT NULL (bawaan: ya).
    pub compare_nullability: bool,
    /// Cocokkan indeks lewat kolom dan keunikan, bukan nama.
    pub ignore_index_names: bool,
    /// Nama kolom yang tidak dibandingkan.
    pub ignore_columns: Vec<String>,
}

impl Default for SchemaCompareOptions {
    fn default() -> Self {
        Self {
            case_insensitive_names: false,
            ignore_whitespace: true,
            compare_nullability: true,
            ignore_index_names: false,
            ignore_columns: Vec::new(),
        }
    }
}

/// Apa yang harus terjadi pada target agar sama dengan source.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ChangeKind {
    Create,
    Drop,
    Alter,
}

impl ChangeKind {
    pub fn label(self) -> &'static str {
        match self {
            ChangeKind::Create => "Create",
            ChangeKind::Drop => "Drop",
            ChangeKind::Alter => "Alter",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObjectKey {
    pub kind: ObjectKind,
    /// Tabel pemilik untuk kolom, indeks, FK, check, PK dan trigger.
    pub table: Option<String>,
    pub name: String,
}

impl ObjectKey {
    /// `tabel.nama` atau `nama`.
    pub fn display(&self) -> String {
        match &self.table {
            Some(t) if self.kind != ObjectKind::Table => format!("{t}.{}", self.name),
            _ => self.name.clone(),
        }
    }
}

/// Snapshot objek di satu sisi, cukup untuk menyusun DDL-nya.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ObjectSnapshot {
    Table(TableDef),
    Column(ColumnDef),
    Index(IndexDef),
    ForeignKey(FkDef),
    Check(CheckDef),
    Definition(DefinitionDef),
    PrimaryKey(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaChange {
    pub key: ObjectKey,
    pub kind: ChangeKind,
    /// Rincian perubahan dalam bahasa Inggris (ditampilkan di UI).
    pub details: Vec<String>,
    pub source: Option<ObjectSnapshot>,
    pub target: Option<ObjectSnapshot>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDiff {
    pub source_db: DatabaseType,
    pub target_db: DatabaseType,
    pub changes: Vec<SchemaChange>,
    /// Schema yang dipilih di sisi source (kunci objek relatif terhadapnya).
    #[serde(default)]
    pub source_schema: Option<String>,
    /// Schema yang dipilih di sisi target; DDL tabel dikualifikasi dengannya.
    #[serde(default)]
    pub target_schema: Option<String>,
}

impl SchemaDiff {
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    pub fn count(&self, kind: ObjectKind) -> usize {
        self.changes.iter().filter(|c| c.key.kind == kind).count()
    }
}

struct Ctx<'a> {
    opts: &'a SchemaCompareOptions,
    src_db: &'a DatabaseType,
    dst_db: &'a DatabaseType,
    out: Vec<SchemaChange>,
}

impl Ctx<'_> {
    fn name_key(&self, s: &str) -> String {
        if self.opts.case_insensitive_names {
            s.to_lowercase()
        } else {
            s.to_string()
        }
    }

    fn names_key(&self, v: &[String]) -> Vec<String> {
        v.iter().map(|s| self.name_key(s)).collect()
    }

    fn push(
        &mut self,
        kind: ObjectKind,
        table: Option<&str>,
        name: &str,
        change: ChangeKind,
        details: Vec<String>,
        source: Option<ObjectSnapshot>,
        target: Option<ObjectSnapshot>,
    ) {
        self.out.push(SchemaChange {
            key: ObjectKey {
                kind,
                table: table.map(str::to_string),
                name: name.to_string(),
            },
            kind: change,
            details,
            source,
            target,
        });
    }
}

/// Bandingkan `source` dengan `target`. Perubahan diurutkan menurut
/// (jenis objek, tabel, nama) agar UI dan tes deterministik.
pub fn diff_schema(
    source: &SchemaModel,
    target: &SchemaModel,
    opts: &SchemaCompareOptions,
) -> SchemaDiff {
    let mut cx = Ctx {
        opts,
        src_db: &source.db,
        dst_db: &target.db,
        out: Vec::new(),
    };

    let (pairs, only_src, only_dst) = pair_by_name(&cx, &source.tables, &target.tables);
    for t in only_src {
        cx.push(
            ObjectKind::Table,
            None,
            &t.name,
            ChangeKind::Create,
            vec!["Missing in target".into()],
            Some(ObjectSnapshot::Table(t.clone())),
            None,
        );
    }
    for t in only_dst {
        cx.push(
            ObjectKind::Table,
            None,
            &t.name,
            ChangeKind::Drop,
            vec!["Only in target".into()],
            None,
            Some(ObjectSnapshot::Table(t.clone())),
        );
    }
    for (s, d) in pairs {
        diff_table(&mut cx, s, d);
    }

    recreate_dependent_views(&mut cx, source, target);

    for (kind, src, dst) in [
        (ObjectKind::View, &source.views, &target.views),
        (ObjectKind::Routine, &source.routines, &target.routines),
        (ObjectKind::Trigger, &source.triggers, &target.triggers),
    ] {
        diff_definitions(&mut cx, kind, src, dst);
    }

    let mut changes = cx.out;
    changes.sort_by(|a, b| {
        (a.key.kind, &a.key.table, &a.key.name, a.kind).cmp(&(
            b.key.kind,
            &b.key.table,
            &b.key.name,
            b.kind,
        ))
    });
    SchemaDiff {
        source_db: source.db.clone(),
        target_db: target.db.clone(),
        changes,
        source_schema: source.schema.clone(),
        target_schema: target.schema.clone(),
    }
}

type Pairing<'a, T> = (Vec<(&'a T, &'a T)>, Vec<&'a T>, Vec<&'a T>);

fn pair_by_name<'a, T>(
    cx: &Ctx,
    src: &'a BTreeMap<String, T>,
    dst: &'a BTreeMap<String, T>,
) -> Pairing<'a, T> {
    let dst_by: BTreeMap<String, &T> = dst.iter().map(|(k, v)| (cx.name_key(k), v)).collect();
    let src_keys: std::collections::BTreeSet<String> = src.keys().map(|k| cx.name_key(k)).collect();
    let mut pairs = Vec::new();
    let mut only_src = Vec::new();
    for (k, v) in src {
        match dst_by.get(&cx.name_key(k)) {
            Some(d) => pairs.push((v, *d)),
            None => only_src.push(v),
        }
    }
    let only_dst = dst
        .iter()
        .filter(|(k, _)| !src_keys.contains(&cx.name_key(k)))
        .map(|(_, v)| v)
        .collect();
    (pairs, only_src, only_dst)
}

fn yes_no(b: bool) -> &'static str {
    if b { "yes" } else { "no" }
}

fn to_source_columns(t: &TableDef) -> Vec<SourceColumn> {
    t.columns
        .iter()
        .map(|c| SourceColumn {
            name: c.name.clone(),
            data_type: c.data_type.clone(),
            nullable: c.nullable,
            primary_key: t.primary_key.iter().any(|p| p == &c.name),
        })
        .collect()
}

fn diff_table(cx: &mut Ctx, s: &TableDef, d: &TableDef) {
    let table = d.name.as_str();

    // Kolom: pakai pembanding struktur yang sudah ada.
    let sopts = StructureOptions {
        ignore_columns: cx.opts.ignore_columns.clone(),
        case_insensitive_names: cx.opts.case_insensitive_names,
        compare_nullability: cx.opts.compare_nullability,
    };
    let result = diff_structure(
        &to_source_columns(s),
        &to_source_columns(d),
        cx.src_db,
        cx.dst_db,
        &sopts,
    );
    let find = |cols: &[ColumnDef], name: &str| cols.iter().find(|c| c.name == name).cloned();
    let mut altered: Vec<String> = Vec::new();
    for diff in &result.diffs {
        match diff.kind {
            ColumnDiffKind::OnlyInSource => {
                let c = find(&s.columns, &diff.name);
                cx.push(
                    ObjectKind::Column,
                    Some(table),
                    &diff.name,
                    ChangeKind::Create,
                    vec!["Missing in target".into()],
                    c.map(ObjectSnapshot::Column),
                    None,
                );
            }
            ColumnDiffKind::OnlyInTarget => {
                let c = find(&d.columns, &diff.name);
                cx.push(
                    ObjectKind::Column,
                    Some(table),
                    &diff.name,
                    ChangeKind::Drop,
                    vec!["Only in target".into()],
                    None,
                    c.map(ObjectSnapshot::Column),
                );
            }
            ColumnDiffKind::Changed => {
                let (Some(sc), Some(dc)) = (&diff.source, &diff.target) else {
                    continue;
                };
                let mut details = Vec::new();
                for attr in &diff.changed {
                    match attr {
                        ColumnAttribute::Type => {
                            details.push(format!("Type: {} -> {}", dc.data_type, sc.data_type))
                        }
                        ColumnAttribute::Nullable => details.push(format!(
                            "Nullable: {} -> {}",
                            yes_no(dc.nullable),
                            yes_no(sc.nullable)
                        )),
                        // Primary key dibandingkan sebagai objek tersendiri.
                        ColumnAttribute::PrimaryKey => {}
                    }
                }
                altered.push(dc.name.clone());
                push_column_alter(cx, s, d, &sc.name, &dc.name, details);
            }
        }
    }
    // Default kolom hanya dibandingkan pada engine yang sama (format berbeda per engine).
    if cx.src_db == cx.dst_db {
        for sc in &s.columns {
            let Some(dc) = d
                .columns
                .iter()
                .find(|c| cx.name_key(&c.name) == cx.name_key(&sc.name))
            else {
                continue;
            };
            if altered.contains(&dc.name) {
                continue;
            }
            if cx
                .opts
                .ignore_columns
                .iter()
                .any(|i| i.trim().eq_ignore_ascii_case(&sc.name))
            {
                continue;
            }
            if norm_default(&sc.default) != norm_default(&dc.default) || !column_attrs_match(sc, dc)
            {
                push_column_alter(cx, s, d, &sc.name, &dc.name, Vec::new());
            }
        }
    }

    // Primary key.
    if cx.names_key(&s.primary_key) != cx.names_key(&d.primary_key) {
        let kind = match (s.primary_key.is_empty(), d.primary_key.is_empty()) {
            (false, true) => ChangeKind::Create,
            (true, false) => ChangeKind::Drop,
            _ => ChangeKind::Alter,
        };
        cx.push(
            ObjectKind::PrimaryKey,
            Some(table),
            "PRIMARY KEY",
            kind,
            vec![format!(
                "Columns: ({}) -> ({})",
                d.primary_key.join(", "),
                s.primary_key.join(", ")
            )],
            Some(ObjectSnapshot::PrimaryKey(s.primary_key.clone())),
            Some(ObjectSnapshot::PrimaryKey(d.primary_key.clone())),
        );
    }

    diff_indexes(cx, table, &s.indexes, &d.indexes);
    diff_fks(cx, table, &s.foreign_keys, &d.foreign_keys);
    diff_checks(cx, table, &s.checks, &d.checks);
}

/// `AUTO_INCREMENT`, `ON UPDATE` dan identity sama.
fn column_attrs_match(a: &ColumnDef, b: &ColumnDef) -> bool {
    a.auto_increment == b.auto_increment
        && a.on_update.as_deref().map(str::to_ascii_lowercase)
            == b.on_update.as_deref().map(str::to_ascii_lowercase)
        && a.identity == b.identity
}

fn norm_default(d: &Option<String>) -> Option<String> {
    d.as_deref()
        .map(|v| strip_outer_parens(v).trim().to_string())
        .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("null"))
}

fn push_column_alter(
    cx: &mut Ctx,
    s: &TableDef,
    d: &TableDef,
    src_name: &str,
    dst_name: &str,
    mut details: Vec<String>,
) {
    let sc = s.columns.iter().find(|c| c.name == src_name).cloned();
    let dc = d.columns.iter().find(|c| c.name == dst_name).cloned();
    if cx.src_db == cx.dst_db
        && let (Some(a), Some(b)) = (&sc, &dc)
        && norm_default(&a.default) != norm_default(&b.default)
    {
        details.push(format!(
            "Default: {} -> {}",
            b.default.as_deref().unwrap_or("none"),
            a.default.as_deref().unwrap_or("none")
        ));
    }
    if cx.src_db == cx.dst_db
        && let (Some(a), Some(b)) = (&sc, &dc)
    {
        if a.auto_increment != b.auto_increment {
            details.push(format!(
                "Auto increment: {} -> {}",
                yes_no(b.auto_increment),
                yes_no(a.auto_increment)
            ));
        }
        if a.on_update.as_deref().map(str::to_ascii_lowercase)
            != b.on_update.as_deref().map(str::to_ascii_lowercase)
        {
            details.push(format!(
                "On update: {} -> {}",
                b.on_update.as_deref().unwrap_or("none"),
                a.on_update.as_deref().unwrap_or("none")
            ));
        }
        if a.identity != b.identity {
            details.push(format!(
                "Identity: {} -> {}",
                b.identity.as_deref().unwrap_or("none"),
                a.identity.as_deref().unwrap_or("none")
            ));
        }
    }
    if details.is_empty() {
        return;
    }
    cx.push(
        ObjectKind::Column,
        Some(&d.name),
        dst_name,
        ChangeKind::Alter,
        details,
        sc.map(ObjectSnapshot::Column),
        dc.map(ObjectSnapshot::Column),
    );
}

/// Indeks autoindex SQLite tidak bisa dinamai ulang; dicocokkan lewat kolom.
fn is_auto_index(name: &str) -> bool {
    name.starts_with("sqlite_autoindex_")
}

fn method_key(cx: &Ctx, m: &Option<String>) -> Option<String> {
    if cx.src_db == cx.dst_db {
        m.as_ref().map(|m| m.to_lowercase())
    } else {
        None
    }
}

fn diff_indexes(cx: &mut Ctx, table: &str, src: &[IndexDef], dst: &[IndexDef]) {
    let by_shape = |cx: &Ctx, a: &IndexDef, b: &IndexDef| {
        cx.names_key(&a.columns) == cx.names_key(&b.columns) && a.unique == b.unique
    };
    let mut used = vec![false; dst.len()];
    let mut unmatched_src = Vec::new();
    for s in src {
        let shape_only = cx.opts.ignore_index_names || is_auto_index(&s.name);
        let hit = dst.iter().enumerate().position(|(i, d)| {
            !used[i]
                && if shape_only || is_auto_index(&d.name) {
                    by_shape(cx, s, d)
                } else {
                    cx.name_key(&s.name) == cx.name_key(&d.name)
                }
        });
        match hit {
            Some(i) => {
                used[i] = true;
                let d = &dst[i];
                let mut details = Vec::new();
                if cx.names_key(&s.columns) != cx.names_key(&d.columns) {
                    details.push(format!(
                        "Columns: ({}) -> ({})",
                        d.columns.join(", "),
                        s.columns.join(", ")
                    ));
                }
                if s.unique != d.unique {
                    details.push(format!(
                        "Unique: {} -> {}",
                        yes_no(d.unique),
                        yes_no(s.unique)
                    ));
                }
                if method_key(cx, &s.method) != method_key(cx, &d.method) {
                    details.push(format!(
                        "Method: {} -> {}",
                        d.method.as_deref().unwrap_or("btree"),
                        s.method.as_deref().unwrap_or("btree")
                    ));
                }
                if cx.src_db == cx.dst_db {
                    let opt = |v: &Option<String>| v.clone().unwrap_or_else(|| "none".into());
                    if s.kind != d.kind {
                        details.push(format!("Kind: {} -> {}", opt(&d.kind), opt(&s.kind)));
                    }
                    if s.predicate.as_deref().map(str::trim)
                        != d.predicate.as_deref().map(str::trim)
                    {
                        details.push(format!(
                            "Where: {} -> {}",
                            opt(&d.predicate),
                            opt(&s.predicate)
                        ));
                    }
                    if cx.names_key(&s.include) != cx.names_key(&d.include) {
                        details.push(format!(
                            "Include: ({}) -> ({})",
                            d.include.join(", "),
                            s.include.join(", ")
                        ));
                    }
                    let options = |ix: &IndexDef| {
                        (0..ix.columns.len())
                            .map(|i| ix.column_option(i).trim().to_ascii_uppercase())
                            .collect::<Vec<_>>()
                    };
                    if options(s) != options(d) {
                        details.push("Column order or prefix length differs".into());
                    }
                    if s.constraint != d.constraint {
                        details.push(format!(
                            "Unique constraint: {} -> {}",
                            yes_no(d.constraint),
                            yes_no(s.constraint)
                        ));
                    }
                }
                if !details.is_empty() {
                    cx.push(
                        ObjectKind::Index,
                        Some(table),
                        &d.name,
                        ChangeKind::Alter,
                        details,
                        Some(ObjectSnapshot::Index(s.clone())),
                        Some(ObjectSnapshot::Index(d.clone())),
                    );
                }
            }
            None => unmatched_src.push(s),
        }
    }
    for s in unmatched_src {
        cx.push(
            ObjectKind::Index,
            Some(table),
            &s.name,
            ChangeKind::Create,
            vec![format!("Missing in target: ({})", s.columns.join(", "))],
            Some(ObjectSnapshot::Index(s.clone())),
            None,
        );
    }
    for (i, d) in dst.iter().enumerate() {
        if !used[i] {
            cx.push(
                ObjectKind::Index,
                Some(table),
                &d.name,
                ChangeKind::Drop,
                vec![format!("Only in target: ({})", d.columns.join(", "))],
                None,
                Some(ObjectSnapshot::Index(d.clone())),
            );
        }
    }
}

fn diff_fks(cx: &mut Ctx, table: &str, src: &[FkDef], dst: &[FkDef]) {
    let shape = |cx: &Ctx, f: &FkDef| {
        (
            cx.names_key(&f.columns),
            cx.name_key(&f.ref_table),
            cx.names_key(&f.ref_columns),
        )
    };
    let mut used = vec![false; dst.len()];
    for s in src {
        let key = shape(cx, s);
        let hit = dst
            .iter()
            .enumerate()
            .position(|(i, d)| !used[i] && shape(cx, d) == key);
        match hit {
            Some(i) => {
                used[i] = true;
                let d = &dst[i];
                let mut details = Vec::new();
                for (label, a, b) in [
                    ("On delete", &s.on_delete, &d.on_delete),
                    ("On update", &s.on_update, &d.on_update),
                ] {
                    if a != b {
                        details.push(format!(
                            "{label}: {} -> {}",
                            b.as_deref().unwrap_or("NO ACTION"),
                            a.as_deref().unwrap_or("NO ACTION")
                        ));
                    }
                }
                if !details.is_empty() {
                    cx.push(
                        ObjectKind::ForeignKey,
                        Some(table),
                        &d.name,
                        ChangeKind::Alter,
                        details,
                        Some(ObjectSnapshot::ForeignKey(s.clone())),
                        Some(ObjectSnapshot::ForeignKey(d.clone())),
                    );
                }
            }
            None => cx.push(
                ObjectKind::ForeignKey,
                Some(table),
                &s.name,
                ChangeKind::Create,
                vec![format!(
                    "Missing in target: ({}) -> {} ({})",
                    s.columns.join(", "),
                    s.ref_table,
                    s.ref_columns.join(", ")
                )],
                Some(ObjectSnapshot::ForeignKey(s.clone())),
                None,
            ),
        }
    }
    for (i, d) in dst.iter().enumerate() {
        if !used[i] {
            cx.push(
                ObjectKind::ForeignKey,
                Some(table),
                &d.name,
                ChangeKind::Drop,
                vec![format!(
                    "Only in target: ({}) -> {} ({})",
                    d.columns.join(", "),
                    d.ref_table,
                    d.ref_columns.join(", ")
                )],
                None,
                Some(ObjectSnapshot::ForeignKey(d.clone())),
            );
        }
    }
}

fn diff_checks(cx: &mut Ctx, table: &str, src: &[CheckDef], dst: &[CheckDef]) {
    let norm = |cx: &Ctx, db: &DatabaseType, c: &CheckDef| {
        normalize_definition(
            db,
            &strip_outer_parens(&c.expression),
            cx.opts.ignore_whitespace,
        )
    };
    let mut used = vec![false; dst.len()];
    let mut rest = Vec::new();
    // Langkah 1: ekspresi sama = check yang sama, apa pun namanya.
    for s in src {
        let key = norm(cx, cx.src_db, s);
        match dst
            .iter()
            .enumerate()
            .position(|(i, d)| !used[i] && norm(cx, cx.dst_db, d) == key)
        {
            Some(i) => used[i] = true,
            None => rest.push(s),
        }
    }
    // Langkah 2: nama sama, ekspresi beda = Alter.
    for s in rest {
        let hit = dst
            .iter()
            .enumerate()
            .position(|(i, d)| !used[i] && cx.name_key(&d.name) == cx.name_key(&s.name));
        match hit {
            Some(i) => {
                used[i] = true;
                let d = &dst[i];
                cx.push(
                    ObjectKind::Check,
                    Some(table),
                    &d.name,
                    ChangeKind::Alter,
                    vec![format!("Expression: {} -> {}", d.expression, s.expression)],
                    Some(ObjectSnapshot::Check(s.clone())),
                    Some(ObjectSnapshot::Check(d.clone())),
                );
            }
            None => cx.push(
                ObjectKind::Check,
                Some(table),
                &s.name,
                ChangeKind::Create,
                vec![format!("Missing in target: {}", s.expression)],
                Some(ObjectSnapshot::Check(s.clone())),
                None,
            ),
        }
    }
    for (i, d) in dst.iter().enumerate() {
        if !used[i] {
            cx.push(
                ObjectKind::Check,
                Some(table),
                &d.name,
                ChangeKind::Drop,
                vec![format!("Only in target: {}", d.expression)],
                None,
                Some(ObjectSnapshot::Check(d.clone())),
            );
        }
    }
}

/// Identifier (tanpa kutip, huruf kecil) yang muncul di teks definisi.
pub(crate) fn definition_identifiers(text: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut cur = String::new();
    let mut in_literal = false;
    for c in text.chars() {
        if in_literal {
            if c == '\'' {
                in_literal = false;
            }
            continue;
        }
        if c == '\'' {
            in_literal = true;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            cur.extend(c.to_lowercase());
        } else if !cur.is_empty() {
            out.insert(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.insert(cur);
    }
    out
}

/// View yang sama di kedua sisi tetapi membaca tabel yang kolomnya diubah
/// atau di-drop harus di-drop lalu dibuat ulang di sekitar perubahan itu.
fn recreate_dependent_views(cx: &mut Ctx, source: &SchemaModel, target: &SchemaModel) {
    if cx.src_db != cx.dst_db {
        return;
    }
    let bare = |n: &str| n.rsplit('.').next().unwrap_or(n).to_lowercase();
    // Objek yang di-drop/diubah di target: nama bare -> alasan.
    let mut changed: BTreeMap<String, String> = cx
        .out
        .iter()
        .filter(|c| {
            c.key.kind == ObjectKind::Column
                && matches!(c.kind, ChangeKind::Alter | ChangeKind::Drop)
        })
        .filter_map(|c| c.key.table.clone())
        .map(|t| (bare(&t), format!("columns of {t} change")))
        .collect();
    let same_def = |cx: &Ctx, a: &DefinitionDef, b: &DefinitionDef| {
        normalize_definition(cx.src_db, &a.definition, cx.opts.ignore_whitespace)
            == normalize_definition(cx.dst_db, &b.definition, cx.opts.ignore_whitespace)
    };
    let find = |cx: &Ctx, map: &BTreeMap<String, DefinitionDef>, name: &str| {
        map.iter()
            .find(|(k, _)| cx.name_key(k) == cx.name_key(name))
            .map(|(_, v)| v.clone())
    };
    // View target yang di-drop atau didefinisikan ulang juga memaksa view
    // yang membacanya dibuat ulang.
    for (name, d) in &target.views {
        match find(cx, &source.views, name) {
            Some(s) if same_def(cx, &s, d) => {}
            _ => {
                changed.insert(bare(name), format!("{name} is recreated"));
            }
        }
    }
    if changed.is_empty() {
        return;
    }
    let mut recreated: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    // Tutup transitif: view di atas view yang dibuat ulang ikut dibuat ulang.
    loop {
        let mut progressed = false;
        for (name, s) in &source.views {
            if recreated.contains(name) {
                continue;
            }
            let Some(d) = find(cx, &target.views, name) else {
                continue;
            };
            if !same_def(cx, s, &d) {
                continue; // Alter biasa dari diff_definitions.
            }
            let own = bare(name);
            let idents = definition_identifiers(&d.definition);
            let Some(reason) = changed
                .iter()
                .find(|(k, _)| **k != own && idents.contains(*k))
                .map(|(_, r)| r.clone())
            else {
                continue;
            };
            cx.push(
                ObjectKind::View,
                None,
                &d.name,
                ChangeKind::Alter,
                vec![format!("Recreated because {reason}")],
                Some(ObjectSnapshot::Definition(s.clone())),
                Some(ObjectSnapshot::Definition(d.clone())),
            );
            recreated.insert(name.clone());
            changed.insert(own, format!("{name} is recreated"));
            progressed = true;
        }
        if !progressed {
            break;
        }
    }
}

fn diff_definitions(
    cx: &mut Ctx,
    kind: ObjectKind,
    src: &BTreeMap<String, DefinitionDef>,
    dst: &BTreeMap<String, DefinitionDef>,
) {
    let (pairs, only_src, only_dst) = pair_by_name(cx, src, dst);
    for s in only_src {
        cx.push(
            kind,
            s.table.as_deref(),
            &s.name,
            ChangeKind::Create,
            vec!["Missing in target".into()],
            Some(ObjectSnapshot::Definition(s.clone())),
            None,
        );
    }
    for d in only_dst {
        cx.push(
            kind,
            d.table.as_deref(),
            &d.name,
            ChangeKind::Drop,
            vec!["Only in target".into()],
            None,
            Some(ObjectSnapshot::Definition(d.clone())),
        );
    }
    for (s, d) in pairs {
        let a = normalize_definition(cx.src_db, &s.definition, cx.opts.ignore_whitespace);
        let b = normalize_definition(cx.dst_db, &d.definition, cx.opts.ignore_whitespace);
        if a != b {
            cx.push(
                kind,
                d.table.as_deref(),
                &d.name,
                ChangeKind::Alter,
                vec!["Definition differs".into()],
                Some(ObjectSnapshot::Definition(s.clone())),
                Some(ObjectSnapshot::Definition(d.clone())),
            );
        }
    }
}

/// Normalisasi teks definisi untuk perbandingan: spasi dirapatkan di luar
/// kutip (bila `ignore_whitespace`), `;` di akhir dibuang, `DEFINER=`,
/// `SQL SECURITY DEFINER` dan `ALGORITHM=UNDEFINED` MySQL dibuang,
/// `CREATE OR REPLACE` disamakan dengan `CREATE`, dan huruf di luar kutip
/// dikecilkan. Isi literal string tidak diubah.
pub fn normalize_definition(db: &DatabaseType, text: &str, ignore_whitespace: bool) -> String {
    let _ = db;
    // Tokenisasi kasar: potongan dalam kutip dibiarkan utuh.
    let mut out = String::with_capacity(text.len());
    let mut chars = text.trim().chars().peekable();
    let mut pending_space = false;
    while let Some(c) = chars.next() {
        if c == '\'' || c == '"' || c == '`' {
            if pending_space && !out.is_empty() {
                out.push(' ');
            }
            pending_space = false;
            out.push(c);
            while let Some(n) = chars.next() {
                out.push(n);
                if n == c {
                    // Kutip ganda di dalam literal (`''`) tetap bagian literal.
                    if chars.peek() == Some(&c) {
                        out.push(chars.next().unwrap_or(c));
                        continue;
                    }
                    break;
                }
            }
            continue;
        }
        if c.is_whitespace() {
            if ignore_whitespace {
                pending_space = true;
            } else {
                out.push(c);
            }
            continue;
        }
        if pending_space && !out.is_empty() {
            out.push(' ');
        }
        pending_space = false;
        out.extend(c.to_lowercase());
    }
    let mut s = out;
    // Klausa MySQL yang tidak mengubah isi objek.
    s = strip_definer(&s);
    for noise in [
        "algorithm=undefined ",
        "sql security definer ",
        "sql security invoker ",
    ] {
        s = s.replace(noise, "");
    }
    if let Some(rest) = s.strip_prefix("create or replace ") {
        s = format!("create {rest}");
    }
    s.trim_end().trim_end_matches(';').trim_end().to_string()
}

/// Buang `definer=<user>@<host> ` (dengan atau tanpa kutip).
fn strip_definer(s: &str) -> String {
    let mut out = s.to_string();
    while let Some(pos) = out.find("definer=") {
        let rest = &out[pos + "definer=".len()..];
        // Sampai spasi pertama di luar kutip.
        let mut end = rest.len();
        let mut quote: Option<char> = None;
        for (i, c) in rest.char_indices() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if c == '`' || c == '\'' || c == '"' => quote = Some(c),
                None if c == ' ' => {
                    end = i + 1;
                    break;
                }
                None => {}
            }
        }
        out = format!("{}{}", &out[..pos], &rest[end.min(rest.len())..]);
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;

    pub(crate) fn col(name: &str, ty: &str) -> ColumnDef {
        ColumnDef {
            name: name.into(),
            data_type: ty.into(),
            nullable: true,
            ..Default::default()
        }
    }

    pub(crate) fn table(name: &str, cols: &[(&str, &str)]) -> TableDef {
        TableDef {
            name: name.into(),
            columns: cols.iter().map(|(n, t)| col(n, t)).collect(),
            primary_key: Vec::new(),
            indexes: Vec::new(),
            foreign_keys: Vec::new(),
            checks: Vec::new(),
        }
    }

    pub(crate) fn model(db: DatabaseType, tables: Vec<TableDef>) -> SchemaModel {
        let mut m = SchemaModel::empty(db);
        for t in tables {
            m.tables.insert(t.name.clone(), t);
        }
        m
    }

    #[test]
    fn same_named_triggers_on_different_tables_stay_separate() {
        use crate::schema_compare::fetch::trigger_key;
        let pg = DatabaseType::PostgreSQL;
        let trg = |table: &str, body: &str| DefinitionDef {
            name: "trg".into(),
            table: Some(table.into()),
            routine_kind: None,
            definition: format!("CREATE TRIGGER trg AFTER INSERT ON {table} {body}"),
        };
        let mut src = model(pg.clone(), vec![]);
        let mut dst = model(pg, vec![]);
        for (m, body2) in [
            (&mut src, "EXECUTE FUNCTION f2()"),
            (&mut dst, "EXECUTE FUNCTION old()"),
        ] {
            m.triggers
                .insert(trigger_key("t1", "trg"), trg("t1", "EXECUTE FUNCTION f()"));
            m.triggers
                .insert(trigger_key("t2", "trg"), trg("t2", body2));
        }
        assert_eq!(src.triggers.len(), 2);
        let diff = diff_schema(&src, &dst, &SchemaCompareOptions::default());
        assert_eq!(diff.changes.len(), 1, "{:#?}", diff.changes);
        assert_eq!(diff.changes[0].key.table.as_deref(), Some("t2"));
        assert_eq!(diff.changes[0].kind, ChangeKind::Alter);
    }

    #[test]
    fn index_option_and_column_attribute_changes_are_detected() {
        let my = DatabaseType::MySQL;
        let mut s = table("t", &[("id", "int")]);
        let mut d = s.clone();
        s.columns[0].auto_increment = true;
        s.indexes.push(IndexDef {
            name: "ix".into(),
            columns: vec!["name".into()],
            column_options: vec!["(10)".into()],
            ..Default::default()
        });
        d.indexes.push(IndexDef {
            name: "ix".into(),
            columns: vec!["name".into()],
            ..Default::default()
        });
        let diff = diff_schema(
            &model(my.clone(), vec![s]),
            &model(my, vec![d]),
            &SchemaCompareOptions::default(),
        );
        let kinds: Vec<ObjectKind> = diff.changes.iter().map(|c| c.key.kind).collect();
        assert_eq!(
            kinds,
            vec![ObjectKind::Column, ObjectKind::Index],
            "{:#?}",
            diff.changes
        );
    }

    fn idx(name: &str, cols: &[&str], unique: bool) -> IndexDef {
        IndexDef {
            name: name.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            unique,
            ..Default::default()
        }
    }

    fn fk(name: &str, cols: &[&str], rt: &str, rc: &[&str]) -> FkDef {
        FkDef {
            name: name.into(),
            columns: cols.iter().map(|c| c.to_string()).collect(),
            ref_table: rt.into(),
            ref_columns: rc.iter().map(|c| c.to_string()).collect(),
            on_delete: None,
            on_update: None,
        }
    }

    fn summary(d: &SchemaDiff) -> Vec<(ObjectKind, ChangeKind, String)> {
        d.changes
            .iter()
            .map(|c| (c.key.kind, c.kind, c.key.name.clone()))
            .collect()
    }

    fn pg() -> DatabaseType {
        DatabaseType::PostgreSQL
    }

    #[test]
    fn identical_models_have_no_changes() {
        let mut t = table("orders", &[("id", "integer"), ("note", "text")]);
        t.primary_key = vec!["id".into()];
        t.indexes.push(idx("ix", &["note"], false));
        let a = model(pg(), vec![t.clone()]);
        let d = diff_schema(&a, &a.clone(), &SchemaCompareOptions::default());
        assert!(d.is_empty(), "{:?}", d.changes);
    }

    #[test]
    fn detects_index_fk_check_changes() {
        let mut src = table("orders", &[("id", "integer"), ("total", "integer")]);
        src.indexes.push(idx("ix_total", &["total"], false));
        src.checks.push(CheckDef {
            name: "total_pos".into(),
            expression: "total >= 0".into(),
        });
        let mut dst = src.clone();
        dst.indexes.clear();
        dst.foreign_keys.push(fk("fk_x", &["id"], "users", &["id"]));
        dst.checks[0].expression = "total > 0".into();
        let d = diff_schema(
            &model(pg(), vec![src]),
            &model(pg(), vec![dst]),
            &SchemaCompareOptions::default(),
        );
        assert_eq!(
            summary(&d),
            vec![
                (ObjectKind::Index, ChangeKind::Create, "ix_total".into()),
                (ObjectKind::ForeignKey, ChangeKind::Drop, "fk_x".into()),
                (ObjectKind::Check, ChangeKind::Alter, "total_pos".into()),
            ]
        );
        assert_eq!(d.count(ObjectKind::Index), 1);
    }

    #[test]
    fn fk_rename_is_not_a_change() {
        let mut src = table("orders", &[("user_id", "integer")]);
        src.foreign_keys
            .push(fk("orders_user_fk", &["user_id"], "users", &["id"]));
        let mut dst = src.clone();
        dst.foreign_keys[0].name = "fk_1".into();
        let d = diff_schema(
            &model(pg(), vec![src]),
            &model(pg(), vec![dst]),
            &SchemaCompareOptions::default(),
        );
        assert!(d.is_empty(), "{:?}", d.changes);
    }

    #[test]
    fn fk_action_change_is_alter() {
        let mut src = table("orders", &[("user_id", "integer")]);
        src.foreign_keys
            .push(fk("f", &["user_id"], "users", &["id"]));
        let mut dst = src.clone();
        dst.foreign_keys[0].on_delete = Some("CASCADE".into());
        let d = diff_schema(
            &model(pg(), vec![src]),
            &model(pg(), vec![dst]),
            &SchemaCompareOptions::default(),
        );
        assert_eq!(
            summary(&d),
            vec![(ObjectKind::ForeignKey, ChangeKind::Alter, "f".into())]
        );
    }

    #[test]
    fn ignore_index_names_matches_by_columns() {
        let mut src = table("t", &[("a", "integer")]);
        src.indexes.push(idx("ix_a", &["a"], true));
        let mut dst = src.clone();
        dst.indexes[0].name = "t_a_key".into();
        let opts = SchemaCompareOptions::default();
        let d = diff_schema(
            &model(pg(), vec![src.clone()]),
            &model(pg(), vec![dst.clone()]),
            &opts,
        );
        assert_eq!(d.count(ObjectKind::Index), 2, "by name: drop + create");
        let opts = SchemaCompareOptions {
            ignore_index_names: true,
            ..Default::default()
        };
        let d = diff_schema(&model(pg(), vec![src]), &model(pg(), vec![dst]), &opts);
        assert!(d.is_empty(), "{:?}", d.changes);
    }

    #[test]
    fn definition_normalization_ignores_formatting() {
        let my = DatabaseType::MySQL;
        assert_eq!(
            normalize_definition(
                &my,
                "CREATE ALGORITHM=UNDEFINED DEFINER=`root`@`%` SQL SECURITY DEFINER VIEW v AS select 1;",
                true
            ),
            normalize_definition(&my, "CREATE VIEW v AS SELECT 1", true)
        );
        let f1 = "CREATE OR REPLACE FUNCTION f() RETURNS int AS $$\nBEGIN\n    RETURN 1;\nEND\n$$ LANGUAGE plpgsql";
        let f2 = "CREATE FUNCTION f() RETURNS int AS $$ BEGIN RETURN 1; END $$ LANGUAGE plpgsql";
        assert_eq!(
            normalize_definition(&pg(), f1, true),
            normalize_definition(&pg(), f2, true)
        );
        assert_ne!(
            normalize_definition(&pg(), "CREATE VIEW v AS SELECT 'a'", true),
            normalize_definition(&pg(), "CREATE VIEW v AS SELECT 'b'", true)
        );
        assert_ne!(
            normalize_definition(&pg(), "CREATE VIEW v AS SELECT 'A'", true),
            normalize_definition(&pg(), "CREATE VIEW v AS SELECT 'a'", true)
        );
    }

    #[test]
    fn reformatted_views_are_not_changes() {
        let mut a = model(pg(), vec![]);
        a.views.insert(
            "v".into(),
            DefinitionDef {
                name: "v".into(),
                table: None,
                routine_kind: None,
                definition: "CREATE VIEW v AS\n  SELECT id\n  FROM t;".into(),
            },
        );
        let mut b = a.clone();
        b.views.get_mut("v").unwrap().definition =
            "create or replace view v as select id from t".into();
        let d = diff_schema(&a, &b, &SchemaCompareOptions::default());
        assert!(d.is_empty(), "{:?}", d.changes);
        b.views.get_mut("v").unwrap().definition = "create view v as select id, x from t".into();
        let d = diff_schema(&a, &b, &SchemaCompareOptions::default());
        assert_eq!(
            summary(&d),
            vec![(ObjectKind::View, ChangeKind::Alter, "v".into())]
        );
    }

    #[test]
    fn column_changes_reuse_structure_diff() {
        let src = table("t", &[("a", "bigint")]);
        let dst = table("t", &[("a", "int")]);
        let d = diff_schema(
            &model(DatabaseType::MySQL, vec![src]),
            &model(DatabaseType::MySQL, vec![dst]),
            &SchemaCompareOptions::default(),
        );
        assert_eq!(d.changes.len(), 1, "{:?}", d.changes);
        let c = &d.changes[0];
        assert_eq!(
            (c.key.kind, c.kind),
            (ObjectKind::Column, ChangeKind::Alter)
        );
        assert_eq!(c.key.table.as_deref(), Some("t"));
        assert_eq!(c.details, vec!["Type: int -> bigint".to_string()]);
    }

    #[test]
    fn missing_and_extra_tables() {
        let a = model(pg(), vec![table("only_src", &[("a", "int")])]);
        let b = model(pg(), vec![table("only_dst", &[("a", "int")])]);
        let d = diff_schema(&a, &b, &SchemaCompareOptions::default());
        assert_eq!(
            summary(&d),
            vec![
                (ObjectKind::Table, ChangeKind::Drop, "only_dst".into()),
                (ObjectKind::Table, ChangeKind::Create, "only_src".into()),
            ]
        );
    }
}
