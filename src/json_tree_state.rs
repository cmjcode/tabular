//! State pohon JSON (lipatan, pencarian, batas render) dan pilihan tampilan body
//! respons. Dipegang `HttpClientState`; widget-nya di `data_table::json_tree`.

use std::collections::HashSet;
use std::sync::Arc;

/// Status lipatan dan pencarian satu pohon.
#[derive(Clone, Debug, Default)]
pub struct JsonTreeState {
    /// Path node object/array yang terbuka (`$` = root).
    pub expanded: HashSet<String>,
    pub search: String,
    /// Banyak baris yang dirender pada frame terakhir.
    pub rows_rendered: usize,
    /// (query lowercase, path object/array yang memuat hasil pencarian).
    #[doc(hidden)]
    pub match_cache: Option<(String, Arc<HashSet<String>>)>,
}

impl JsonTreeState {
    /// Status awal: hanya root yang terbuka.
    pub fn root_open() -> Self {
        Self {
            expanded: ["$".to_string()].into(),
            ..Default::default()
        }
    }
}

/// Kedalaman maksimal yang dirender; lebih dalam tampil "…".
pub const MAX_TREE_DEPTH: usize = 64;
/// Body di atas ukuran ini tidak ditawarkan tampilan pohon.
pub const MAX_TREE_BYTES: usize = 10 * 1024 * 1024;
/// Anak per object/array yang dirender; sisanya diringkas.
pub const MAX_CHILDREN: usize = 1000;
/// Baris maksimal per frame.
pub const ROW_BUDGET: usize = 5_000;
/// Panjang tampilan nilai daun (karakter).
pub const MAX_LEAF_CHARS: usize = 300;

/// Tampilan body respons.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResponseView {
    #[default]
    Text,
    Tree,
    Preview,
}
