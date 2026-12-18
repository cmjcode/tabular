//! Model skema untuk Schema Compare: tabel beserta kolom, primary key, indeks,
//! foreign key dan check constraint, ditambah view, routine dan trigger
//! sebagai teks definisi. Murni data; tidak ada I/O.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::models::enums::DatabaseType;

/// Jenis objek skema. Urutan varian dipakai untuk mengurutkan perubahan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ObjectKind {
    Table,
    Column,
    PrimaryKey,
    Index,
    ForeignKey,
    Check,
    View,
    Routine,
    Trigger,
}

impl ObjectKind {
    pub const ALL: [ObjectKind; 9] = [
        ObjectKind::Table,
        ObjectKind::Column,
        ObjectKind::PrimaryKey,
        ObjectKind::Index,
        ObjectKind::ForeignKey,
        ObjectKind::Check,
        ObjectKind::View,
        ObjectKind::Routine,
        ObjectKind::Trigger,
    ];

    /// Label tampilan (bahasa Inggris, untuk UI).
    pub fn label(self) -> &'static str {
        match self {
            ObjectKind::Table => "Tables",
            ObjectKind::Column => "Columns",
            ObjectKind::PrimaryKey => "Primary keys",
            ObjectKind::Index => "Indexes",
            ObjectKind::ForeignKey => "Foreign keys",
            ObjectKind::Check => "Check constraints",
            ObjectKind::View => "Views",
            ObjectKind::Routine => "Routines",
            ObjectKind::Trigger => "Triggers",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColumnDef {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDef {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Metode indeks selain bawaan (mis. `gin`, `hash`); `None` untuk btree.
    pub method: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FkDef {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    /// Aksi `ON DELETE` dalam huruf besar (`CASCADE`, `SET NULL`, …); `None`
    /// untuk `NO ACTION`.
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckDef {
    pub name: String,
    pub expression: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableDef {
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Vec<String>,
    /// Indeks selain indeks primary key.
    pub indexes: Vec<IndexDef>,
    pub foreign_keys: Vec<FkDef>,
    pub checks: Vec<CheckDef>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RoutineKind {
    Procedure,
    Function,
}

/// View, routine atau trigger: nama plus teks `CREATE ...` lengkap.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinitionDef {
    pub name: String,
    /// Tabel pemilik (khusus trigger).
    pub table: Option<String>,
    pub routine_kind: Option<RoutineKind>,
    pub definition: String,
}

/// Seluruh skema satu sisi perbandingan. Kunci map adalah nama objek,
/// berkualifikasi schema hanya bila bukan schema default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaModel {
    pub db: DatabaseType,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub tables: BTreeMap<String, TableDef>,
    pub views: BTreeMap<String, DefinitionDef>,
    pub routines: BTreeMap<String, DefinitionDef>,
    pub triggers: BTreeMap<String, DefinitionDef>,
}

impl SchemaModel {
    /// Model kosong untuk engine `db`.
    pub fn empty(db: DatabaseType) -> Self {
        Self {
            db,
            database: None,
            schema: None,
            tables: BTreeMap::new(),
            views: BTreeMap::new(),
            routines: BTreeMap::new(),
            triggers: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_kind_order_follows_declaration() {
        let mut kinds = vec![ObjectKind::Trigger, ObjectKind::Table, ObjectKind::Index];
        kinds.sort();
        assert_eq!(
            kinds,
            vec![ObjectKind::Table, ObjectKind::Index, ObjectKind::Trigger]
        );
    }

    #[test]
    fn schema_model_round_trips_through_json() {
        let mut m = SchemaModel::empty(DatabaseType::SQLite);
        m.tables.insert(
            "t".into(),
            TableDef {
                name: "t".into(),
                ..Default::default()
            },
        );
        let json = serde_json::to_string(&m).expect("serialize");
        let back: SchemaModel = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, m);
    }
}
