//! Forward engineering: operasi design tabel di diagram (headless).
//!
//! Design disimpan terpisah dari kolom live (`DiagramNode::design`) karena
//! `merge_schema` menimpa `columns`/`column_meta` setiap sinkron skema. Kolom
//! live tetap kebenaran untuk gambar dan relasi; design adalah target skrip
//! DDL (`diagram_forward`). Tabel baru adalah node `detached` dengan design
//! yang kolomnya dicerminkan ke `columns`/`column_meta` supaya tergambar.
//!
//! Perbandingan design vs live memakai mesin Schema Compare
//! (`schema_compare::diff_schema`), jadi aturan tipe sama dengan skrip.

use std::collections::HashMap;

use crate::models::enums::DatabaseType;
use crate::models::structs::{
    DesignForeignKey, DiagramColumn, DiagramNode, DiagramState, ForeignKey, TableDesign,
};
use crate::schema_compare::{
    ColumnDef, FkDef, ObjectKind, SchemaCompareOptions, SchemaModel, TableDef, diff_schema,
};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DesignError {
    #[error("Enter a table name")]
    EmptyName,
    #[error("Enter a name for every column")]
    EmptyColumnName,
    #[error("A table named {0} already exists in this diagram")]
    DuplicateTable(String),
    #[error("Column {0} appears twice")]
    DuplicateColumn(String),
    #[error("Add at least one column")]
    NoColumns,
    #[error("Column {0} has no type")]
    MissingType(String),
    #[error("{0} does not exist in this diagram")]
    UnknownReference(String),
    #[error("Tables from a linked database cannot be designed here")]
    Linked,
}

/// Jenis perubahan satu kolom design terhadap kolom live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Removed,
    /// Rincian dari Schema Compare (mis. "Type: int -> bigint").
    Changed(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ColumnChange {
    pub column: String,
    pub kind: ChangeKind,
}

/// Nama constraint FK design: `fk_{child}_{column}`, dipotong 63 karakter
/// (batas identifier PostgreSQL).
pub fn fk_name(child: &str, column: &str) -> String {
    format!("fk_{child}_{column}").chars().take(63).collect()
}

/// Nullability kolom untuk model Schema Compare; `None` (tidak diketahui)
/// dianggap nullable kecuali PK, sama di kedua sisi.
fn nullable_of(c: &DiagramColumn) -> bool {
    c.nullable.unwrap_or(!c.is_pk)
}

fn column_def(c: &DiagramColumn) -> ColumnDef {
    ColumnDef {
        name: c.name.clone(),
        data_type: c.type_name.trim().to_string(),
        nullable: nullable_of(c),
        ..Default::default()
    }
}

fn table_def(name: &str, columns: &[DiagramColumn], fks: Vec<FkDef>) -> TableDef {
    TableDef {
        name: name.to_string(),
        columns: columns.iter().map(column_def).collect(),
        primary_key: columns
            .iter()
            .filter(|c| c.is_pk)
            .map(|c| c.name.clone())
            .collect(),
        foreign_keys: fks,
        ..Default::default()
    }
}

/// `TableDef` dari design (sisi source skrip).
pub fn design_table_def(node: &DiagramNode, design: &TableDesign) -> TableDef {
    let fks = design
        .foreign_keys
        .iter()
        .map(|fk| FkDef {
            name: fk_name(&node.id, &fk.column),
            columns: vec![fk.column.clone()],
            ref_table: fk.ref_table.clone(),
            ref_columns: vec![fk.ref_column.clone()],
            on_delete: None,
            on_update: None,
        })
        .collect();
    table_def(&node.id, &design.columns, fks)
}

/// Kolom live sebagai `DiagramColumn` (tipe kosong bila metadata tidak ada).
pub fn live_columns(node: &DiagramNode) -> Vec<DiagramColumn> {
    node.columns
        .iter()
        .map(|name| match node.column_info(name) {
            Some(meta) => meta.clone(),
            None => DiagramColumn {
                name: name.clone(),
                ..Default::default()
            },
        })
        .collect()
}

/// `TableDef` dari kolom dan FK live (sisi target skrip).
pub fn live_table_def(node: &DiagramNode) -> TableDef {
    let fks = node
        .foreign_keys
        .iter()
        .filter(|fk| fk.table_name == node.id)
        .map(|fk| FkDef {
            name: fk.constraint_name.clone(),
            columns: vec![fk.column_name.clone()],
            ref_table: fk.referenced_table_name.clone(),
            ref_columns: vec![fk.referenced_column_name.clone()],
            on_delete: None,
            on_update: None,
        })
        .collect();
    table_def(&node.id, &live_columns(node), fks)
}

fn model_of(db: &DatabaseType, table: Option<TableDef>) -> SchemaModel {
    let mut m = SchemaModel::empty(db.clone());
    if let Some(t) = table {
        m.tables.insert(t.name.clone(), t);
    }
    m
}

/// Tabel yang dibuat editor design dan belum ada di database. Node impor
/// (DBML/DDL/Mermaid) juga `detached`, tetapi tidak boleh ikut dihapus.
fn is_new(node: &DiagramNode) -> bool {
    node.detached && node.design.as_ref().is_some_and(|d| d.created_here)
}

fn find<'a>(state: &'a DiagramState, id: &str) -> Option<&'a DiagramNode> {
    state.nodes.iter().find(|n| n.id == id)
}

/// Tabel baru (detached) di `pos` dengan kolom id; kolom/column_meta dicerminkan dari design.
pub fn new_table(
    state: &mut DiagramState,
    name: &str,
    pos: emath::Pos2,
    id_type: &str,
) -> Result<(), DesignError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(DesignError::EmptyName);
    }
    if state.nodes.iter().any(|n| n.id.eq_ignore_ascii_case(name)) {
        return Err(DesignError::DuplicateTable(name.to_string()));
    }
    let id_type = match id_type.trim() {
        "" => "integer",
        t => t,
    };
    let design = TableDesign {
        columns: vec![DiagramColumn {
            name: "id".into(),
            type_name: id_type.to_string(),
            is_pk: true,
            nullable: Some(false),
        }],
        foreign_keys: Vec::new(),
        created_here: true,
    };
    let mut node = DiagramNode {
        id: name.to_string(),
        title: name.to_string(),
        pos,
        detached: true,
        ..Default::default()
    };
    mirror(&mut node, &design);
    node.design = Some(design);
    state.nodes.push(node);
    state.save_requested = true;
    Ok(())
}

/// Cerminkan design ke kolom/FK yang digambar (hanya untuk tabel baru).
fn mirror(node: &mut DiagramNode, design: &TableDesign) {
    node.columns = design.columns.iter().map(|c| c.name.clone()).collect();
    node.column_meta = design.columns.clone();
    node.foreign_keys = design
        .foreign_keys
        .iter()
        .map(|fk| ForeignKey {
            constraint_name: fk_name(&node.id, &fk.column),
            table_name: node.id.clone(),
            column_name: fk.column.clone(),
            referenced_table_name: fk.ref_table.clone(),
            referenced_column_name: fk.ref_column.clone(),
        })
        .collect();
}

/// Mulai design dari kolom + FK live (bila belum ada).
pub fn begin(node: &mut DiagramNode) -> Result<&mut TableDesign, DesignError> {
    if crate::diagram_links::is_linked_id(&node.id) {
        return Err(DesignError::Linked);
    }
    if node.design.is_none() {
        let foreign_keys = node
            .foreign_keys
            .iter()
            .filter(|fk| fk.table_name == node.id)
            .map(|fk| DesignForeignKey {
                column: fk.column_name.clone(),
                ref_table: fk.referenced_table_name.clone(),
                ref_column: fk.referenced_column_name.clone(),
            })
            .collect();
        node.design = Some(TableDesign {
            columns: live_columns(node),
            foreign_keys,
            created_here: false,
        });
    }
    Ok(node.design.as_mut().expect("design was just set"))
}

/// Kolom yang bisa dirujuk FK di tabel `id`: kolom live plus kolom design.
fn referable_columns(
    state: &DiagramState,
    id: &str,
    pending: Option<(&str, &TableDesign)>,
) -> Option<Vec<String>> {
    if let Some((_, design)) = pending.filter(|(t, _)| *t == id) {
        return Some(design.columns.iter().map(|c| c.name.clone()).collect());
    }
    let node = find(state, id).filter(|n| !crate::diagram_links::is_linked_id(&n.id))?;
    let mut cols = node.columns.clone();
    if let Some(d) = &node.design {
        cols.extend(d.columns.iter().map(|c| c.name.clone()));
    }
    Some(cols)
}

/// Validasi design (kolom, tipe, referensi FK) tanpa mengubah state.
pub fn validate(
    state: &DiagramState,
    table: &str,
    design: &TableDesign,
) -> Result<(), DesignError> {
    let node =
        find(state, table).ok_or_else(|| DesignError::UnknownReference(table.to_string()))?;
    if crate::diagram_links::is_linked_id(&node.id) {
        return Err(DesignError::Linked);
    }
    if design.columns.is_empty() {
        return Err(DesignError::NoColumns);
    }
    let mut seen: Vec<String> = Vec::new();
    for c in &design.columns {
        let name = c.name.trim();
        if name.is_empty() {
            return Err(DesignError::EmptyColumnName);
        }
        let lower = name.to_lowercase();
        if seen.contains(&lower) {
            return Err(DesignError::DuplicateColumn(name.to_string()));
        }
        seen.push(lower);
        if c.type_name.trim().is_empty() {
            return Err(DesignError::MissingType(name.to_string()));
        }
    }
    for fk in &design.foreign_keys {
        if !design.columns.iter().any(|c| c.name == fk.column) {
            return Err(DesignError::UnknownReference(format!(
                "{table}.{}",
                fk.column
            )));
        }
        let cols = referable_columns(state, &fk.ref_table, Some((table, design)))
            .ok_or_else(|| DesignError::UnknownReference(fk.ref_table.clone()))?;
        if !cols.contains(&fk.ref_column) {
            return Err(DesignError::UnknownReference(format!(
                "{}.{}",
                fk.ref_table, fk.ref_column
            )));
        }
    }
    Ok(())
}

/// Simpan design hasil editor (validasi semua aturan di atas; referensi FK harus
/// tabel/kolom diagram atau kolom design tabel baru).
pub fn set_design(
    state: &mut DiagramState,
    table: &str,
    mut design: TableDesign,
) -> Result<(), DesignError> {
    for c in design.columns.iter_mut() {
        c.name = c.name.trim().to_string();
        c.type_name = c.type_name.trim().to_string();
    }
    validate(state, table, &design)?;
    let node = state
        .nodes
        .iter_mut()
        .find(|n| n.id == table)
        .ok_or_else(|| DesignError::UnknownReference(table.to_string()))?;
    // Penanda asal tabel ikut design lama; draft editor tidak membawanya.
    design.created_here = node.design.as_ref().is_some_and(|d| d.created_here);
    if node.detached {
        mirror(node, &design);
    }
    node.design = Some(design);
    state.save_requested = true;
    Ok(())
}

/// Buang design; tabel yang dibuat editor design ikut dihapus beserta relasi
/// virtualnya. Tabel lain (termasuk tabel impor yang `detached`) hanya
/// kehilangan design-nya.
pub fn discard(state: &mut DiagramState, table: &str) {
    let Some(idx) = state.nodes.iter().position(|n| n.id == table) else {
        return;
    };
    if is_new(&state.nodes[idx]) {
        state.nodes.remove(idx);
        state
            .virtual_relations
            .retain(|v| v.child != table && v.parent != table);
        state.selected_nodes.retain(|id| id != table);
        // FK design tabel lain yang menunjuk tabel ini tidak lagi valid.
        for node in state.nodes.iter_mut() {
            if let Some(d) = node.design.as_mut() {
                d.foreign_keys.retain(|fk| fk.ref_table != table);
            }
            if node.detached {
                node.foreign_keys
                    .retain(|fk| fk.referenced_table_name != table);
            }
        }
    } else {
        state.nodes[idx].design = None;
    }
    state.save_requested = true;
}

/// Buang semua design (tabel baru ikut dihapus). Mengembalikan jumlahnya.
pub fn discard_all(state: &mut DiagramState) -> usize {
    let tables: Vec<String> = state
        .nodes
        .iter()
        .filter(|n| n.design.is_some())
        .map(|n| n.id.clone())
        .collect();
    for t in &tables {
        discard(state, t);
    }
    tables.len()
}

/// Perbedaan kolom design vs kolom live lewat `diff_schema` (`db` di kedua sisi).
pub fn changes(node: &DiagramNode, db: &DatabaseType) -> Vec<ColumnChange> {
    let Some(design) = &node.design else {
        return Vec::new();
    };
    if node.detached {
        return design
            .columns
            .iter()
            .map(|c| ColumnChange {
                column: c.name.clone(),
                kind: ChangeKind::Added,
            })
            .collect();
    }
    let source = model_of(db, Some(design_table_def(node, design)));
    let target = model_of(db, Some(live_table_def(node)));
    let diff = diff_schema(&source, &target, &SchemaCompareOptions::default());
    diff.changes
        .iter()
        .filter(|c| c.key.kind == ObjectKind::Column)
        .map(|c| ColumnChange {
            column: c.key.name.clone(),
            kind: match c.kind {
                crate::schema_compare::diff::ChangeKind::Create => ChangeKind::Added,
                crate::schema_compare::diff::ChangeKind::Drop => ChangeKind::Removed,
                crate::schema_compare::diff::ChangeKind::Alter => {
                    ChangeKind::Changed(c.details.clone())
                }
            },
        })
        .collect()
}

/// Design sudah sama dengan database: kolom, PK dan FK tidak berbeda.
fn design_applied(node: &DiagramNode, db: &DatabaseType) -> bool {
    let Some(design) = &node.design else {
        return false;
    };
    if node.detached {
        return false;
    }
    let source = model_of(db, Some(design_table_def(node, design)));
    let target = model_of(db, Some(live_table_def(node)));
    diff_schema(&source, &target, &SchemaCompareOptions::default())
        .changes
        .iter()
        .all(|c| {
            !matches!(
                c.key.kind,
                ObjectKind::Column | ObjectKind::PrimaryKey | ObjectKind::ForeignKey
            )
        })
}

/// Hapus design yang sudah diterapkan ke database (dipanggil setelah sinkron
/// skema). Design yang baru sebagian diterapkan tetap ada dengan sisa diff.
pub fn reconcile(state: &mut DiagramState, db: &DatabaseType) -> usize {
    let mut cleared = 0;
    for node in state.nodes.iter_mut() {
        if design_applied(node, db) {
            node.design = None;
            cleared += 1;
        }
    }
    if cleared > 0 {
        state.save_requested = true;
    }
    cleared
}

/// Tipe kolom yang sudah dipakai di diagram, paling sering dulu (saran combo box).
pub fn type_suggestions(state: &DiagramState) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for node in &state.nodes {
        let design_cols = node.design.iter().flat_map(|d| d.columns.iter());
        for c in node.column_meta.iter().chain(design_cols) {
            let t = c.type_name.trim();
            if !t.is_empty() {
                *counts.entry(t.to_string()).or_default() += 1;
            }
        }
    }
    let mut out: Vec<(String, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out.into_iter().map(|(t, _)| t).collect()
}

/// Tipe PK yang paling sering di diagram, atau "integer".
pub fn default_id_type(state: &DiagramState) -> String {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for node in &state.nodes {
        for c in node.column_meta.iter().filter(|c| c.is_pk) {
            let t = c.type_name.trim();
            if !t.is_empty() {
                *counts.entry(t).or_default() += 1;
            }
        }
    }
    let mut best: Vec<(&str, usize)> = counts.into_iter().collect();
    best.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    best.first()
        .map(|(t, _)| t.to_string())
        .unwrap_or_else(|| "integer".to_string())
}

pub fn has_designs(state: &DiagramState) -> bool {
    state.nodes.iter().any(|n| n.design.is_some())
}

/// Draft editor design satu tabel (`DiagramState::design_editor`).
#[derive(Clone, Debug, PartialEq)]
pub struct DesignDraft {
    /// Id node; bisa diubah hanya untuk tabel baru.
    pub table: String,
    pub is_new: bool,
    /// Posisi tabel baru (koordinat diagram).
    pub pos: emath::Pos2,
    pub columns: Vec<DiagramColumn>,
    pub foreign_keys: Vec<DesignForeignKey>,
    pub error: Option<String>,
    pub confirm_discard: bool,
}

impl DesignDraft {
    /// Draft tabel baru: nama "new_table" (unik), kolom id bertipe PK yang paling sering.
    pub fn for_new(state: &DiagramState, pos: emath::Pos2) -> Self {
        let mut table = "new_table".to_string();
        let mut n = 2;
        while state
            .nodes
            .iter()
            .any(|x| x.id.eq_ignore_ascii_case(&table))
        {
            table = format!("new_table_{n}");
            n += 1;
        }
        Self {
            table,
            is_new: true,
            pos,
            columns: vec![DiagramColumn {
                name: "id".into(),
                type_name: default_id_type(state),
                is_pk: true,
                nullable: Some(false),
            }],
            foreign_keys: Vec::new(),
            error: None,
            confirm_discard: false,
        }
    }

    /// Draft tabel yang ada: dari design yang tersimpan atau kolom/FK live.
    pub fn for_existing(state: &DiagramState, table: &str) -> Option<Self> {
        let node = state.nodes.iter().find(|n| n.id == table)?;
        if crate::diagram_links::is_linked_id(&node.id) {
            return None;
        }
        let mut probe = node.clone();
        let design = begin(&mut probe).ok()?.clone();
        Some(Self {
            table: node.id.clone(),
            is_new: false,
            pos: node.pos,
            columns: design.columns,
            foreign_keys: design.foreign_keys,
            error: None,
            confirm_discard: false,
        })
    }

    fn design(&self) -> TableDesign {
        TableDesign {
            columns: self.columns.clone(),
            foreign_keys: self
                .foreign_keys
                .iter()
                .filter(|fk| !fk.column.is_empty() && !fk.ref_table.is_empty())
                .cloned()
                .collect(),
            // Diisi `set_design` dari design yang tersimpan.
            created_here: false,
        }
    }
}

/// Terapkan draft: new_table/set_design; error masuk ke `draft.error` dan modal tetap terbuka.
pub fn commit(state: &mut DiagramState, draft: &mut DesignDraft) -> bool {
    let design = draft.design();
    if draft.is_new {
        let name = draft.table.trim().to_string();
        // Validasi dulu supaya tabel tidak tertinggal bila design ditolak.
        if let Err(e) = new_table(state, &name, draft.pos, "integer") {
            draft.error = Some(e.to_string());
            return false;
        }
        if let Err(e) = set_design(state, &name, design) {
            // Tabel baru yang ditolak dibuang lagi.
            discard(state, &name);
            draft.error = Some(e.to_string());
            return false;
        }
        draft.table = name;
        draft.is_new = false;
    } else if let Err(e) = set_design(state, &draft.table, design) {
        draft.error = Some(e.to_string());
        return false;
    }
    draft.error = None;
    state.save_requested = true;
    true
}

pub(crate) fn change_summary(state: &DiagramState, table: &str, db: &DatabaseType) -> Vec<String> {
    let Some(node) = state.nodes.iter().find(|n| n.id == table) else {
        return Vec::new();
    };
    changes(node, db)
        .into_iter()
        .map(|c| match c.kind {
            ChangeKind::Added => format!("+ {}", c.column),
            ChangeKind::Removed => format!("- {} (dropped)", c.column),
            ChangeKind::Changed(details) => format!("~ {}: {}", c.column, details.join(", ")),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::{RelationOrigin, VirtualRelation};

    pub(crate) fn col(name: &str, ty: &str, pk: bool, nullable: bool) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            type_name: ty.into(),
            is_pk: pk,
            nullable: Some(nullable),
        }
    }

    pub(crate) fn live(id: &str, cols: &[DiagramColumn]) -> DiagramNode {
        DiagramNode {
            id: id.into(),
            title: id.into(),
            columns: cols.iter().map(|c| c.name.clone()).collect(),
            column_meta: cols.to_vec(),
            ..Default::default()
        }
    }

    pub(crate) fn shop() -> DiagramState {
        let users = live(
            "users",
            &[
                col("id", "integer", true, false),
                col("email", "text", false, false),
            ],
        );
        let mut orders = live(
            "orders",
            &[
                col("id", "integer", true, false),
                col("user_id", "integer", false, true),
                col("legacy", "text", false, true),
            ],
        );
        orders.foreign_keys.push(ForeignKey {
            constraint_name: "orders_user_id_fkey".into(),
            table_name: "orders".into(),
            column_name: "user_id".into(),
            referenced_table_name: "users".into(),
            referenced_column_name: "id".into(),
        });
        DiagramState {
            nodes: vec![users, orders],
            ..Default::default()
        }
    }

    fn pg() -> DatabaseType {
        DatabaseType::PostgreSQL
    }

    #[test]
    fn new_table_is_detached_with_id_column() {
        let mut s = shop();
        new_table(&mut s, " invoices ", emath::pos2(10.0, 20.0), "bigint").expect("new");
        let n = s.nodes.last().expect("node");
        assert_eq!(n.id, "invoices");
        assert!(n.detached);
        assert_eq!(n.pos, emath::pos2(10.0, 20.0));
        let d = n.design.as_ref().expect("design");
        assert_eq!(d.columns, [col("id", "bigint", true, false)]);
        assert_eq!(n.columns, ["id"]);
        assert_eq!(n.column_meta, d.columns);
        assert!(s.save_requested);
    }

    #[test]
    fn new_table_rejects_duplicate_and_empty_name() {
        let mut s = shop();
        assert_eq!(
            new_table(&mut s, "  ", emath::Pos2::ZERO, "int"),
            Err(DesignError::EmptyName)
        );
        assert_eq!(
            new_table(&mut s, "Users", emath::Pos2::ZERO, "int"),
            Err(DesignError::DuplicateTable("Users".into()))
        );
        assert_eq!(s.nodes.len(), 2);
    }

    #[test]
    fn begin_copies_live_columns_and_fks() {
        let mut s = shop();
        let d = begin(&mut s.nodes[1]).expect("begin").clone();
        assert_eq!(d.columns.len(), 3);
        assert_eq!(d.columns[1], col("user_id", "integer", false, true));
        assert_eq!(
            d.foreign_keys,
            [DesignForeignKey {
                column: "user_id".into(),
                ref_table: "users".into(),
                ref_column: "id".into(),
            }]
        );
        // Kedua kali: design yang sudah ada tidak ditimpa.
        s.nodes[1].design.as_mut().expect("d").columns.pop();
        assert_eq!(begin(&mut s.nodes[1]).expect("again").columns.len(), 2);
    }

    #[test]
    fn set_design_validates_columns_and_references() {
        let mut s = shop();
        let base = begin(&mut s.nodes[1]).expect("begin").clone();
        s.nodes[1].design = None;
        let with = |f: &dyn Fn(&mut TableDesign)| {
            let mut d = base.clone();
            f(&mut d);
            d
        };
        let cases = [
            (with(&|d| d.columns.clear()), DesignError::NoColumns),
            (
                with(&|d| d.columns.push(col("ID", "int", false, true))),
                DesignError::DuplicateColumn("ID".into()),
            ),
            (
                with(&|d| d.columns[2].type_name = " ".into()),
                DesignError::MissingType("legacy".into()),
            ),
            (
                with(&|d| d.columns[2].name = "".into()),
                DesignError::EmptyColumnName,
            ),
            (
                with(&|d| d.foreign_keys[0].ref_table = "nope".into()),
                DesignError::UnknownReference("nope".into()),
            ),
            (
                with(&|d| d.foreign_keys[0].ref_column = "missing".into()),
                DesignError::UnknownReference("users.missing".into()),
            ),
            (
                with(&|d| d.foreign_keys[0].column = "ghost".into()),
                DesignError::UnknownReference("orders.ghost".into()),
            ),
        ];
        for (design, err) in cases {
            assert_eq!(set_design(&mut s, "orders", design), Err(err));
        }
        assert!(s.nodes[1].design.is_none(), "failed saves change nothing");
        assert!(set_design(&mut s, "orders", base).is_ok());
        assert!(s.nodes[1].design.is_some());
    }

    #[test]
    fn set_design_mirrors_columns_for_new_tables() {
        let mut s = shop();
        new_table(&mut s, "invoices", emath::Pos2::ZERO, "integer").expect("new");
        let design = TableDesign {
            columns: vec![
                col("id", "integer", true, false),
                col("order_id", "integer", false, false),
            ],
            foreign_keys: vec![DesignForeignKey {
                column: "order_id".into(),
                ref_table: "orders".into(),
                ref_column: "id".into(),
            }],
            created_here: false,
        };
        set_design(&mut s, "invoices", design).expect("set");
        let n = s.nodes.last().expect("node");
        assert_eq!(n.columns, ["id", "order_id"]);
        assert_eq!(n.foreign_keys.len(), 1);
        assert_eq!(n.foreign_keys[0].referenced_table_name, "orders");
        // Tabel live: kolom live tidak diganti.
        let mut d = begin(&mut s.nodes[0]).expect("begin").clone();
        d.columns.push(col("name", "text", false, true));
        set_design(&mut s, "users", d).expect("set users");
        assert_eq!(s.nodes[0].columns, ["id", "email"]);
    }

    #[test]
    fn discard_removes_new_table_and_its_relations() {
        let mut s = shop();
        new_table(&mut s, "invoices", emath::Pos2::ZERO, "integer").expect("new");
        s.virtual_relations.push(VirtualRelation {
            child: "invoices".into(),
            child_column: "id".into(),
            parent: "orders".into(),
            parent_column: "id".into(),
            origin: RelationOrigin::Manual,
        });
        let mut d = begin(&mut s.nodes[1]).expect("begin").clone();
        d.columns.push(col("invoice_id", "integer", false, true));
        d.foreign_keys.push(DesignForeignKey {
            column: "invoice_id".into(),
            ref_table: "invoices".into(),
            ref_column: "id".into(),
        });
        set_design(&mut s, "orders", d).expect("set");
        discard(&mut s, "invoices");
        assert!(s.nodes.iter().all(|n| n.id != "invoices"));
        assert!(s.virtual_relations.is_empty());
        let fks = &s.nodes[1]
            .design
            .as_ref()
            .expect("orders design")
            .foreign_keys;
        assert!(fks.iter().all(|fk| fk.ref_table != "invoices"));
    }

    #[test]
    fn discard_keeps_imported_detached_table() {
        // Tabel hasil impor DBML/DDL/Mermaid juga `detached`, tetapi bukan
        // buatan editor design: membuang design tidak boleh menghapusnya.
        let mut s = shop();
        let mut imported = live("invoices", &[col("id", "integer", true, false)]);
        imported.detached = true;
        s.nodes.push(imported);
        s.virtual_relations.push(VirtualRelation {
            child: "invoices".into(),
            child_column: "id".into(),
            parent: "orders".into(),
            parent_column: "id".into(),
            origin: RelationOrigin::Imported,
        });
        let last = s.nodes.len() - 1;
        let mut d = begin(&mut s.nodes[last]).expect("begin").clone();
        assert!(!d.created_here);
        d.columns.push(col("total", "integer", false, true));
        set_design(&mut s, "invoices", d).expect("set");
        discard(&mut s, "invoices");
        let n = s.nodes.iter().find(|n| n.id == "invoices").expect("kept");
        assert!(n.design.is_none());
        assert_eq!(s.virtual_relations.len(), 1);
        // Discard All juga hanya membuang design.
        let last = s.nodes.len() - 1;
        begin(&mut s.nodes[last]).expect("begin again");
        assert_eq!(discard_all(&mut s), 1);
        assert!(s.nodes.iter().any(|n| n.id == "invoices"));
        assert_eq!(s.virtual_relations.len(), 1);
    }

    #[test]
    fn created_here_survives_editor_save_and_old_files_load() {
        let mut s = shop();
        new_table(&mut s, "invoices", emath::Pos2::ZERO, "integer").expect("new");
        let draft = TableDesign {
            columns: vec![col("id", "integer", true, false)],
            foreign_keys: Vec::new(),
            created_here: false,
        };
        set_design(&mut s, "invoices", draft).expect("set");
        let n = s.nodes.last().expect("node");
        assert!(n.design.as_ref().is_some_and(|d| d.created_here));
        // Berkas lama tanpa field tetap terbaca (default false).
        let old: TableDesign = serde_json::from_str(r#"{"columns":[]}"#).expect("old design json");
        assert!(!old.created_here);
    }

    #[test]
    fn discard_keeps_existing_table() {
        let mut s = shop();
        begin(&mut s.nodes[0]).expect("begin");
        discard(&mut s, "users");
        assert_eq!(s.nodes.len(), 2);
        assert!(s.nodes[0].design.is_none());
        assert_eq!(s.nodes[0].columns, ["id", "email"]);
    }

    #[test]
    fn changes_lists_added_removed_changed() {
        let mut s = shop();
        let d = begin(&mut s.nodes[1]).expect("begin");
        d.columns.retain(|c| c.name != "legacy");
        d.columns[1].type_name = "bigint".into();
        d.columns.push(col("total", "numeric(10,2)", false, false));
        let ch = changes(&s.nodes[1], &pg());
        let find = |name: &str| ch.iter().find(|c| c.column == name).map(|c| c.kind.clone());
        assert_eq!(find("total"), Some(ChangeKind::Added));
        assert_eq!(find("legacy"), Some(ChangeKind::Removed));
        assert!(
            matches!(find("user_id"), Some(ChangeKind::Changed(_))),
            "{ch:?}"
        );
        assert_eq!(find("id"), None);
        assert!(changes(&s.nodes[0], &pg()).is_empty(), "no design");
    }

    #[test]
    fn linked_tables_cannot_be_designed() {
        let mut s = shop();
        let id = crate::diagram_links::namespaced("lnk_abcd", "accounts");
        s.nodes.push(live(&id, &[col("id", "int", true, false)]));
        let last = s.nodes.len() - 1;
        assert_eq!(begin(&mut s.nodes[last]).err(), Some(DesignError::Linked));
        let design = TableDesign {
            columns: vec![col("id", "int", true, false)],
            foreign_keys: Vec::new(),
            created_here: false,
        };
        assert_eq!(set_design(&mut s, &id, design), Err(DesignError::Linked));
    }

    fn snapshot(state: &DiagramState) -> crate::diagram_schema::SchemaSnapshot {
        let columns = state
            .nodes
            .iter()
            .filter(|n| !n.detached)
            .map(|n| (n.id.clone(), n.column_meta.clone()))
            .collect();
        let fks = state
            .nodes
            .iter()
            .flat_map(|n| n.foreign_keys.iter().cloned())
            .collect();
        crate::diagram_schema::SchemaSnapshot {
            tables: Some(
                state
                    .nodes
                    .iter()
                    .filter(|n| !n.detached)
                    .map(|n| n.id.clone())
                    .collect(),
            ),
            columns: Some(columns),
            foreign_keys: Some(fks),
            ..Default::default()
        }
    }

    #[test]
    fn schema_merge_keeps_design() {
        let mut s = shop();
        begin(&mut s.nodes[1])
            .expect("begin")
            .columns
            .push(col("total", "integer", false, true));
        let snap = snapshot(&shop());
        crate::diagram_schema::merge_schema(&mut s, &snap, 1, "shop", None);
        let orders = s.nodes.iter().find(|n| n.id == "orders").expect("orders");
        assert_eq!(orders.design.as_ref().expect("kept").columns.len(), 4);
        assert_eq!(reconcile(&mut s, &pg()), 0, "not applied yet");
    }

    #[test]
    fn applied_design_is_cleared_partial_stays() {
        let mut s = shop();
        begin(&mut s.nodes[0])
            .expect("begin users")
            .columns
            .push(col("name", "text", false, true));
        {
            let d = begin(&mut s.nodes[1]).expect("begin orders");
            d.columns.push(col("total", "integer", false, true));
            d.columns.push(col("note", "text", false, true));
        }
        // Database sekarang punya users.name dan orders.total (belum orders.note).
        let mut applied = shop();
        applied.nodes[0].columns.push("name".into());
        applied.nodes[0]
            .column_meta
            .push(col("name", "text", false, true));
        applied.nodes[1].columns.push("total".into());
        applied.nodes[1]
            .column_meta
            .push(col("total", "integer", false, true));
        crate::diagram_schema::merge_schema(&mut s, &snapshot(&applied), 1, "shop", None);
        assert_eq!(reconcile(&mut s, &pg()), 1);
        let users = s.nodes.iter().find(|n| n.id == "users").expect("users");
        assert!(users.design.is_none());
        let orders = s.nodes.iter().find(|n| n.id == "orders").expect("orders");
        let left = changes(orders, &pg());
        assert_eq!(
            left,
            [ColumnChange {
                column: "note".into(),
                kind: ChangeKind::Added,
            }]
        );
    }

    #[test]
    fn new_table_becomes_live_and_design_clears() {
        let mut s = shop();
        new_table(&mut s, "invoices", emath::Pos2::ZERO, "integer").expect("new");
        assert_eq!(reconcile(&mut s, &pg()), 0, "still detached");
        let mut live_db = shop();
        live_db
            .nodes
            .push(live("invoices", &[col("id", "integer", true, false)]));
        crate::diagram_schema::merge_schema(&mut s, &snapshot(&live_db), 1, "shop", None);
        let inv = s
            .nodes
            .iter()
            .find(|n| n.id == "invoices")
            .expect("invoices");
        assert!(!inv.detached, "merge_schema marks it live");
        assert_eq!(reconcile(&mut s, &pg()), 1);
        assert!(s.nodes.iter().all(|n| n.design.is_none()));
    }

    #[test]
    fn type_suggestions_by_frequency() {
        let s = shop();
        assert_eq!(type_suggestions(&s), ["integer", "text"]);
        assert_eq!(default_id_type(&s), "integer");
        assert_eq!(default_id_type(&DiagramState::default()), "integer");
        assert!(!has_designs(&s));
    }
}
