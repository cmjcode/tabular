//! Generator data uji: mengisi tabel dengan baris palsu yang menghormati tipe
//! kolom, NOT NULL, kunci unik, dan foreign key. Headless; UI ada di
//! `window_egui/test_data_ui.rs`.
//!
//! Alur: [`meta::fetch_schemas`] membaca metadata live (read-only) →
//! [`plan::build_plan`] mengurutkan tabel induk dulu → [`sample`] membaca
//! nilai kunci yang sudah ada → [`run::generate`] membuat baris dengan seed →
//! [`run::statements`] merender SQL → [`run::execute`] menjalankan semuanya
//! dalam satu transaksi lewat `connection_safety::assess`.

pub mod meta;
pub mod plan;
pub mod run;
pub mod sample;
pub mod sql;
pub mod values;
pub mod words;

/// Batas baris per tabel per run (D4).
pub const MAX_ROWS: usize = 100_000;
/// Baris per statement `INSERT` (D4). MsSQL dibatasi lagi ke 1000 oleh [`sql`].
pub const BATCH_ROWS: usize = 500;

/// Satu kolom tabel tujuan beserta metadata yang dibutuhkan generator.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnSchema {
    pub name: String,
    /// Tipe lengkap dari server, mis. `varchar(40)`, `enum('a','b')`, `integer`.
    pub data_type: String,
    pub nullable: bool,
    pub primary_key: bool,
    /// Identity / auto_increment / serial / alias rowid SQLite.
    pub auto: bool,
    pub has_default: bool,
    /// Kolom tunggal dari indeks unik (bukan primary key).
    pub unique: bool,
    /// Kolom generated/computed/rowversion: tidak boleh diisi.
    pub generated: bool,
    /// Nilai ENUM/SET MySQL atau enum PostgreSQL.
    pub enum_values: Vec<String>,
    /// Panjang maksimum untuk tipe teks bila diketahui.
    pub max_len: Option<usize>,
}

/// Satu constraint foreign key (bisa komposit), kolom berpasangan urut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FkRef {
    pub name: String,
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
}

/// Skema satu tabel.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TableSchema {
    pub name: String,
    pub columns: Vec<ColumnSchema>,
    pub fks: Vec<FkRef>,
}

impl TableSchema {
    pub fn column(&self, name: &str) -> Option<&ColumnSchema> {
        self.columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// FK boleh dikosongkan saat insert bila semua kolomnya nullable.
    pub fn fk_nullable(&self, fk: &FkRef) -> bool {
        !fk.columns.is_empty()
            && fk
                .columns
                .iter()
                .all(|c| self.column(c).is_none_or(|col| col.nullable))
    }

    /// Kolom primary key, urut sesuai definisi tabel.
    pub fn primary_key(&self) -> Vec<&ColumnSchema> {
        self.columns.iter().filter(|c| c.primary_key).collect()
    }
}

/// Kunci pembanding nama tabel: tanpa kutip, huruf kecil.
pub fn table_key(name: &str) -> String {
    let (schema, bare) = crate::schema_objects::sql::split_qualified(name, "");
    if schema.is_empty() {
        bare.to_lowercase()
    } else {
        format!("{}.{}", schema.to_lowercase(), bare.to_lowercase())
    }
}

/// Nama tabel tanpa schema, huruf kecil.
pub fn bare_key(name: &str) -> String {
    crate::schema_objects::sql::split_qualified(name, "")
        .1
        .to_lowercase()
}

/// Cocokkan nama tabel: persis (tanpa kutip, tanpa beda huruf), lalu nama
/// tanpa schema bila salah satu sisi tidak berkualifikasi.
pub fn same_table(a: &str, b: &str) -> bool {
    let (ka, kb) = (table_key(a), table_key(b));
    if ka == kb {
        return true;
    }
    let qualified = |k: &str| k.contains('.');
    (!qualified(&ka) || !qualified(&kb)) && bare_key(a) == bare_key(b)
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    pub fn col(name: &str, ty: &str) -> ColumnSchema {
        ColumnSchema {
            name: name.into(),
            data_type: ty.into(),
            nullable: false,
            ..Default::default()
        }
    }

    pub fn pk(name: &str) -> ColumnSchema {
        ColumnSchema {
            primary_key: true,
            auto: true,
            ..col(name, "integer")
        }
    }

    pub fn nullable(mut c: ColumnSchema) -> ColumnSchema {
        c.nullable = true;
        c
    }

    pub fn fk(column: &str, table: &str, ref_column: &str) -> FkRef {
        FkRef {
            name: format!("fk_{column}"),
            columns: vec![column.into()],
            ref_table: table.into(),
            ref_columns: vec![ref_column.into()],
        }
    }

    pub fn table(name: &str, columns: Vec<ColumnSchema>, fks: Vec<FkRef>) -> TableSchema {
        TableSchema {
            name: name.into(),
            columns,
            fks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_names_match_with_or_without_schema() {
        assert!(same_table("public.Users", "\"public\".\"users\""));
        assert!(same_table("users", "public.users"));
        assert!(!same_table("a.users", "b.users"));
        assert!(!same_table("users", "orders"));
    }
}
