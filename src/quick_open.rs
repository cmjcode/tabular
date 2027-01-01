use eframe::egui;
use log::info;
use std::collections::{HashMap, HashSet};

use crate::{
    directory, editor,
    models::{self, enums::NodeType, structs::ConnectionConfig},
    sidebar_query,
    window_egui::{self, Tabular},
};

/// Category / type of item searchable in Quick Open
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QuickOpenKind {
    Table,
    View,
    Procedure,
    Function,
    SavedQuery,
    History,
    Connection,
    Command,
    /// Request HTTP tersimpan di collection (workspace → folder → request).
    HttpRequest,
    /// Diagram ER satu database.
    Diagram,
    /// Repository Git (membuka Git Graph).
    GitRepo,
    /// Suite integration test.
    TestSuite,
    /// Multi-source comparison tersimpan.
    Comparison,
    /// Satu baris atau section di Preferences.
    Setting,
}

impl QuickOpenKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Table => "Table",
            Self::View => "View",
            Self::Procedure => "Procedure",
            Self::Function => "Function",
            Self::SavedQuery => "Saved Query",
            Self::History => "History",
            Self::Connection => "Connection",
            Self::Command => "Command",
            Self::HttpRequest => "HTTP API",
            Self::Diagram => "Diagram",
            Self::GitRepo => "Git Repository",
            Self::TestSuite => "Test Suite",
            Self::Comparison => "Comparison",
            Self::Setting => "Setting",
        }
    }

    pub fn icon(&self) -> &'static str {
        match self {
            Self::Table => egui_icons::icons::MDI_TABLE.codepoint,
            Self::View => egui_icons::icons::ICON_VISIBILITY.codepoint,
            Self::Procedure => egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint,
            Self::Function => egui_icons::icons::MDI_FUNCTION.codepoint,
            Self::SavedQuery => egui_icons::icons::ICON_DESCRIPTION.codepoint,
            Self::History => egui_icons::icons::ICON_HISTORY.codepoint,
            Self::Connection => egui_icons::icons::MDI_DATABASE.codepoint,
            Self::Command => egui_icons::icons::ICON_TERMINAL.codepoint,
            Self::HttpRequest => egui_icons::icons::ICON_API.codepoint,
            Self::Diagram => egui_icons::icons::ICON_SCHEMA.codepoint,
            Self::GitRepo => egui_icons::icons::ICON_SOURCE_BRANCH.codepoint,
            Self::TestSuite => egui_icons::icons::ICON_TEST_TUBE.codepoint,
            Self::Comparison => egui_icons::icons::ICON_DIFFERENCE.codepoint,
            Self::Setting => egui_icons::icons::ICON_SETTINGS.codepoint,
        }
    }

    pub fn badge_color(&self, dark_mode: bool) -> (egui::Color32, egui::Color32) {
        // (background_color, text_color)
        if dark_mode {
            match self {
                Self::Table => (
                    egui::Color32::from_rgb(22, 60, 42),
                    egui::Color32::from_rgb(74, 222, 128),
                ),
                Self::View => (
                    egui::Color32::from_rgb(18, 48, 68),
                    egui::Color32::from_rgb(56, 189, 248),
                ),
                Self::Procedure => (
                    egui::Color32::from_rgb(50, 25, 75),
                    egui::Color32::from_rgb(192, 132, 252),
                ),
                Self::Function => (
                    egui::Color32::from_rgb(60, 45, 20),
                    egui::Color32::from_rgb(251, 191, 36),
                ),
                Self::SavedQuery => (
                    egui::Color32::from_rgb(65, 40, 20),
                    egui::Color32::from_rgb(251, 146, 60),
                ),
                Self::History => (
                    egui::Color32::from_rgb(45, 45, 55),
                    egui::Color32::from_rgb(203, 213, 225),
                ),
                Self::Connection => (
                    egui::Color32::from_rgb(30, 40, 80),
                    egui::Color32::from_rgb(129, 140, 248),
                ),
                Self::Command => (
                    egui::Color32::from_rgb(60, 25, 45),
                    egui::Color32::from_rgb(244, 114, 182),
                ),
                Self::HttpRequest => (
                    egui::Color32::from_rgb(20, 55, 55),
                    egui::Color32::from_rgb(45, 212, 191),
                ),
                Self::Diagram
                | Self::GitRepo
                | Self::TestSuite
                | Self::Comparison
                | Self::Setting => (
                    egui::Color32::from_rgb(35, 50, 75),
                    egui::Color32::from_rgb(147, 197, 253),
                ),
            }
        } else {
            match self {
                Self::Table => (
                    egui::Color32::from_rgb(220, 252, 231),
                    egui::Color32::from_rgb(22, 101, 52),
                ),
                Self::View => (
                    egui::Color32::from_rgb(224, 242, 254),
                    egui::Color32::from_rgb(7, 89, 133),
                ),
                Self::Procedure => (
                    egui::Color32::from_rgb(243, 232, 255),
                    egui::Color32::from_rgb(107, 33, 168),
                ),
                Self::Function => (
                    egui::Color32::from_rgb(254, 243, 199),
                    egui::Color32::from_rgb(146, 64, 14),
                ),
                Self::SavedQuery => (
                    egui::Color32::from_rgb(255, 237, 213),
                    egui::Color32::from_rgb(154, 52, 18),
                ),
                Self::History => (
                    egui::Color32::from_rgb(241, 245, 249),
                    egui::Color32::from_rgb(71, 85, 105),
                ),
                Self::Connection => (
                    egui::Color32::from_rgb(224, 231, 255),
                    egui::Color32::from_rgb(55, 48, 163),
                ),
                Self::Command => (
                    egui::Color32::from_rgb(252, 231, 243),
                    egui::Color32::from_rgb(157, 23, 77),
                ),
                Self::HttpRequest => (
                    egui::Color32::from_rgb(204, 251, 241),
                    egui::Color32::from_rgb(17, 94, 89),
                ),
                Self::Diagram
                | Self::GitRepo
                | Self::TestSuite
                | Self::Comparison
                | Self::Setting => (
                    egui::Color32::from_rgb(219, 234, 254),
                    egui::Color32::from_rgb(30, 64, 175),
                ),
            }
        }
    }
}

/// A single item discoverable via Quick Open (with pre-lowercased cache for fast matching)
#[derive(Clone, Debug)]
pub struct QuickOpenItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub title_lower: String,
    pub subtitle_lower: String,
    pub kind: QuickOpenKind,
    pub connection_id: Option<i64>,
    pub connection_name: Option<String>,
    pub database_name: Option<String>,
    pub table_name: Option<String>,
    pub file_path: Option<String>,
    pub sql_content: Option<String>,
    pub shortcut: Option<String>,
    /// Id `SavedRequest` untuk item [`QuickOpenKind::HttpRequest`].
    pub request_id: Option<String>,
}

impl QuickOpenItem {
    pub fn new(
        id: String,
        title: String,
        subtitle: String,
        kind: QuickOpenKind,
        connection_id: Option<i64>,
        connection_name: Option<String>,
        database_name: Option<String>,
        table_name: Option<String>,
        file_path: Option<String>,
        sql_content: Option<String>,
        shortcut: Option<String>,
    ) -> Self {
        let title_lower = title.to_lowercase();
        let subtitle_lower = subtitle.to_lowercase();
        Self {
            id,
            title,
            subtitle,
            title_lower,
            subtitle_lower,
            kind,
            connection_id,
            connection_name,
            database_name,
            table_name,
            file_path,
            sql_content,
            shortcut,
            request_id: None,
        }
    }

    /// Item tabel bisa dibuka sebagai diagram fokus (tabel + relasinya).
    pub fn supports_focus(&self) -> bool {
        self.kind == QuickOpenKind::Table && self.connection_id.is_some()
    }
}

/// State for Quick Open modal
#[derive(Clone, Debug, Default)]
pub struct QuickOpenState {
    pub is_open: bool,
    pub query: String,
    pub selected_index: usize,
    pub active_category: Option<QuickOpenKind>,
    pub items: Vec<QuickOpenItem>,
    pub filtered_items: Vec<(usize, i32)>, // (item_idx, score)
    pub request_focus: bool,
    pub scroll_to_selected: bool,
    /// Pencarian semantik (indeks vektor) yang berjalan di latar.
    pub semantic: SemanticSearchState,
    /// `http_tests::suites_revision()` saat item suite terakhir dimuat.
    pub suites_rev: Option<u64>,
}

/// Jeda setelah ketikan terakhir sebelum pencarian vektor dijalankan.
const SEMANTIC_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(150);

/// Hasil pencarian vektor untuk satu query (`seq` = nomor urut query).
#[derive(Debug, Default)]
pub struct SemanticHits {
    seq: u64,
    history: Vec<(String, f32)>,
    tables: Vec<(i64, String, String, f32)>,
}

/// State pencarian semantik asinkron: hasil fuzzy tampil seketika, hit
/// vektor menyusul lewat channel dan digabung bila `seq`-nya masih berlaku.
#[derive(Default)]
pub struct SemanticSearchState {
    /// Nomor urut query terbaru; respons dengan nomor lain dibuang.
    seq: u64,
    /// Tenggat debounce pencarian yang belum dijalankan.
    due: Option<std::time::Instant>,
    channel: Option<(
        std::sync::mpsc::Sender<SemanticHits>,
        std::sync::mpsc::Receiver<SemanticHits>,
    )>,
}

impl SemanticSearchState {
    /// Batalkan pencarian tertunda dan jadikan respons yang sedang berjalan basi.
    fn invalidate(&mut self) {
        self.seq = self.seq.wrapping_add(1);
        self.due = None;
    }
}

// `QuickOpenState` harus `Clone`/`Debug`; channel tidak bisa disalin, jadi
// salinan memulai state pencarian baru (hasil yang tertunda diabaikan).
impl Clone for SemanticSearchState {
    fn clone(&self) -> Self {
        Self {
            seq: self.seq,
            due: None,
            channel: None,
        }
    }
}

impl std::fmt::Debug for SemanticSearchState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticSearchState")
            .field("seq", &self.seq)
            .field("due", &self.due)
            .finish_non_exhaustive()
    }
}

impl QuickOpenState {
    /// Invalidate items cache so next open will reload from database/tree
    pub fn invalidate(&mut self) {
        self.items.clear();
        self.filtered_items.clear();
        self.suites_rev = None;
    }

    /// Close the modal
    pub fn close(&mut self) {
        self.is_open = false;
        self.query.clear();
        self.selected_index = 0;
        self.filtered_items.clear();
        self.scroll_to_selected = false;
        self.semantic.invalidate();
    }

    /// Navigate up or down in filtered results
    pub fn navigate(&mut self, delta: i32) {
        if self.filtered_items.is_empty() {
            self.selected_index = 0;
            return;
        }
        let count = self.filtered_items.len() as i32;
        let new_idx = (self.selected_index as i32 + delta).rem_euclid(count);
        self.selected_index = new_idx as usize;
        self.scroll_to_selected = true;
    }

    /// Cycle active category filter
    pub fn cycle_category(&mut self) {
        let categories = [
            None,
            Some(QuickOpenKind::Table),
            Some(QuickOpenKind::View),
            Some(QuickOpenKind::Procedure),
            Some(QuickOpenKind::SavedQuery),
            Some(QuickOpenKind::History),
            Some(QuickOpenKind::Connection),
            Some(QuickOpenKind::HttpRequest),
            Some(QuickOpenKind::Diagram),
            Some(QuickOpenKind::Command),
        ];

        let current_pos = categories
            .iter()
            .position(|c| *c == self.active_category)
            .unwrap_or(0);
        let next_pos = (current_pos + 1) % categories.len();
        self.active_category = categories[next_pos];
        self.refilter();
    }

    /// Set category filter directly
    pub fn set_category(&mut self, category: Option<QuickOpenKind>) {
        if self.active_category == category {
            self.active_category = None; // toggle off
        } else {
            self.active_category = category;
        }
        self.refilter();
    }

    /// Recalculate filtered items with smart fuzzy matching and scoring
    pub fn refilter(&mut self) {
        // Daftar dihitung ulang: hit semantik untuk daftar lama tidak berlaku.
        self.semantic.invalidate();
        let raw_query = self.query.trim();

        // Check for quick prefix overrides e.g. "t:", "@table", ">", "h:", "c:", "q:"
        let (filter_kind, clean_query) = parse_query_prefix(raw_query);
        let effective_category = filter_kind.or(self.active_category);
        let clean_lower = clean_query.to_lowercase();
        let semantic = crate::search_match::SearchQuery::new(clean_query);

        let mut scored: Vec<(usize, i32)> = Vec::with_capacity(self.items.len().min(1024));

        for (idx, item) in self.items.iter().enumerate() {
            // Apply category filter if active
            if let Some(cat) = effective_category {
                if !category_includes(cat, item.kind) {
                    continue;
                }
            }

            if clean_lower.is_empty() {
                // Default priority score when query is empty
                let base_score = match item.kind {
                    QuickOpenKind::Connection => 800,
                    QuickOpenKind::Table => 700,
                    QuickOpenKind::View => 650,
                    QuickOpenKind::Procedure | QuickOpenKind::Function => 600,
                    QuickOpenKind::SavedQuery => 500,
                    QuickOpenKind::History => 400,
                    QuickOpenKind::Diagram => 550,
                    QuickOpenKind::GitRepo
                    | QuickOpenKind::TestSuite
                    | QuickOpenKind::Comparison
                    | QuickOpenKind::Setting => 420,
                    QuickOpenKind::HttpRequest => 450,
                    QuickOpenKind::Command => 300,
                };
                scored.push((idx, base_score));
            } else if let Some(score) = score_fuzzy_match_fast(&clean_lower, item) {
                scored.push((idx, score));
            } else if let Some(similarity) = item_similarity(&semantic, item) {
                scored.push((idx, semantic_score(similarity)));
            }
        }

        // Sort descending by score; if tied, sort by title length (shorter first)
        scored.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                let item_a = &self.items[a.0];
                let item_b = &self.items[b.0];
                item_a.title.len().cmp(&item_b.title.len())
            })
        });

        self.filtered_items = scored;
        if self.selected_index >= self.filtered_items.len() {
            self.selected_index = 0;
        }
    }
}

/// Apakah filter kategori `cat` menampilkan item berjenis `kind`. Function
/// ikut di bawah Procedure; tabel ikut di bawah Diagram (Enter = fokus).
fn category_includes(cat: QuickOpenKind, kind: QuickOpenKind) -> bool {
    kind == cat
        || (cat == QuickOpenKind::Procedure && kind == QuickOpenKind::Function)
        || (cat == QuickOpenKind::Diagram && kind == QuickOpenKind::Table)
}

/// Similarity terbaik item terhadap query (judul, nama tabel, atau isi SQL),
/// hanya bila melewati ambang [`crate::search_match::MIN_SIMILARITY`].
/// Id field pencarian Quick Open (dipakai juga oleh handler Enter global).
pub fn search_field_id() -> egui::Id {
    egui::Id::new("quick_open_search_field")
}

fn item_similarity(query: &crate::search_match::SearchQuery, item: &QuickOpenItem) -> Option<f32> {
    [
        Some(item.title.as_str()),
        item.table_name.as_deref(),
        item.sql_content.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter_map(|text| query.similarity(text))
    .filter(|s| *s >= crate::search_match::MIN_SIMILARITY)
    .reduce(f32::max)
}

/// Skor Quick Open untuk hasil kemiripan: 100..=300, sengaja di bawah semua
/// skor kecocokan teks literal (>= 800) agar hasil persis tetap di atas.
fn semantic_score(similarity: f32) -> i32 {
    100 + (similarity.clamp(0.0, 1.0) * 200.0) as i32
}

/// Parse search prefix shortcuts from input query
fn parse_query_prefix(query: &str) -> (Option<QuickOpenKind>, &str) {
    let lower = query.to_lowercase();
    let lower_str = lower.as_str();

    if let Some(rest) = lower_str
        .strip_prefix("t:")
        .or_else(|| lower_str.strip_prefix("@table "))
        .or_else(|| lower_str.strip_prefix("@t "))
    {
        return (
            Some(QuickOpenKind::Table),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str
        .strip_prefix("v:")
        .or_else(|| lower_str.strip_prefix("@view "))
        .or_else(|| lower_str.strip_prefix("@v "))
    {
        return (
            Some(QuickOpenKind::View),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str
        .strip_prefix("p:")
        .or_else(|| lower_str.strip_prefix("@proc "))
        .or_else(|| lower_str.strip_prefix("@p "))
    {
        return (
            Some(QuickOpenKind::Procedure),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str.strip_prefix("q:").or_else(|| {
        lower_str
            .strip_prefix("/")
            .or_else(|| lower_str.strip_prefix("@query "))
    }) {
        return (
            Some(QuickOpenKind::SavedQuery),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str.strip_prefix("h:").or_else(|| {
        lower_str
            .strip_prefix("?")
            .or_else(|| lower_str.strip_prefix("@hist "))
    }) {
        return (
            Some(QuickOpenKind::History),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str.strip_prefix("c:").or_else(|| {
        lower_str
            .strip_prefix("#")
            .or_else(|| lower_str.strip_prefix("@conn "))
    }) {
        return (
            Some(QuickOpenKind::Connection),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str
        .strip_prefix("a:")
        .or_else(|| lower_str.strip_prefix("@api "))
    {
        return (
            Some(QuickOpenKind::HttpRequest),
            query[query.len() - rest.len()..].trim(),
        );
    }
    if let Some(rest) = lower_str
        .strip_prefix("d:")
        .or_else(|| lower_str.strip_prefix("@diagram "))
    {
        return (
            Some(QuickOpenKind::Diagram),
            query[query.len() - rest.len()..].trim(),
        );
    }
    for (prefixes, kind) in [
        (["git:", "@git "], QuickOpenKind::GitRepo),
        (["test:", "@test "], QuickOpenKind::TestSuite),
        (["cmp:", "@cmp "], QuickOpenKind::Comparison),
        (["set:", "@settings "], QuickOpenKind::Setting),
    ] {
        if let Some(rest) = prefixes.iter().find_map(|p| lower_str.strip_prefix(p)) {
            return (Some(kind), query[query.len() - rest.len()..].trim());
        }
    }
    if let Some(rest) = lower_str.strip_prefix(">").or_else(|| {
        lower_str
            .strip_prefix("cmd:")
            .or_else(|| lower_str.strip_prefix("@cmd "))
    }) {
        return (
            Some(QuickOpenKind::Command),
            query[query.len() - rest.len()..].trim(),
        );
    }

    (None, query)
}

/// Fast fuzzy score for an item against pre-lowercased search query (no allocations)
fn score_fuzzy_match_fast(q_lower: &str, item: &QuickOpenItem) -> Option<i32> {
    if q_lower.is_empty() {
        return Some(0);
    }

    let title_lower = &item.title_lower;
    let subtitle_lower = &item.subtitle_lower;

    // Direct match against title
    if title_lower == q_lower {
        return Some(10000);
    }

    // Title starts with query
    if title_lower.starts_with(q_lower) {
        return Some(5000 - (item.title.len() as i32 * 5));
    }

    // Title contains exact substring
    if let Some(pos) = title_lower.find(q_lower) {
        let word_boundary_bonus = if pos == 0
            || title_lower
                .as_bytes()
                .get(pos.saturating_sub(1))
                .is_some_and(|&b| b == b'_' || b == b'.' || b == b' ')
        {
            1000
        } else {
            0
        };
        return Some(
            3000 + word_boundary_bonus - (pos as i32 * 20) - (item.title.len() as i32 * 2),
        );
    }

    // Subtitle contains exact substring
    if subtitle_lower.contains(q_lower) {
        return Some(1500 - (item.subtitle.len() as i32));
    }

    // Subsequence fuzzy match on title
    if let Some(sub_score) = subsequence_fuzzy_fast(q_lower, &item.title, title_lower) {
        return Some(sub_score);
    }

    // Fallback: check sql content for history
    if let Some(sql) = &item.sql_content {
        let sql_lower = sql.to_lowercase();
        if sql_lower.contains(q_lower) {
            return Some(800);
        }
    }

    None
}

/// Fast subsequence and CamelHump matcher
fn subsequence_fuzzy_fast(query_lower: &str, target_orig: &str, target_lower: &str) -> Option<i32> {
    let q_bytes = query_lower.as_bytes();
    let orig_bytes = target_orig.as_bytes();
    let lower_bytes = target_lower.as_bytes();

    if q_bytes.is_empty() {
        return Some(0);
    }

    let mut qi = 0usize;
    let mut score = 500i32;
    let mut prev_matched_idx: Option<usize> = None;

    for (idx, &ch) in lower_bytes.iter().enumerate() {
        if qi >= q_bytes.len() {
            break;
        }
        if ch == q_bytes[qi] {
            // Distance penalty
            if let Some(prev) = prev_matched_idx {
                let dist = idx.saturating_sub(prev);
                if dist == 1 {
                    score += 50; // consecutive match bonus
                } else {
                    score -= (dist as i32) * 5;
                }
            }

            // Word boundary & CamelCase bonus
            let is_boundary = idx == 0
                || orig_bytes
                    .get(idx.saturating_sub(1))
                    .is_some_and(|&c| c == b'_' || c == b'.' || c == b' ');
            let is_camel = orig_bytes.get(idx).is_some_and(|c| c.is_ascii_uppercase());
            if is_boundary || is_camel {
                score += 150;
            }

            prev_matched_idx = Some(idx);
            qi += 1;
        }
    }

    if qi == q_bytes.len() {
        Some(score.max(100))
    } else {
        None
    }
}

/// Load all searchable items from SQLite cache and RAM state
pub fn load_all_quick_open_items(tabular: &mut Tabular) -> Vec<QuickOpenItem> {
    let mut items = Vec::new();
    let mut seen_ids = HashSet::new();

    // Map connection ID -> ConnectionConfig for O(1) lookups
    let mut conn_map: HashMap<i64, ConnectionConfig> = HashMap::new();
    for conn in &tabular.connections {
        if let Some(id) = conn.id {
            conn_map.insert(id, conn.clone());
        }
    }

    // 1. CONNECTIONS
    for conn in &tabular.connections {
        let conn_id = conn.id.unwrap_or(0);
        let id = format!("conn_{}", conn_id);
        if seen_ids.insert(id.clone()) {
            let subtitle = format!(
                "{} • {}:{} • DB: {}",
                conn.connection_type.badge_label(),
                conn.host,
                conn.port,
                if conn.database.is_empty() {
                    "default"
                } else {
                    &conn.database
                }
            );
            items.push(QuickOpenItem::new(
                id,
                conn.name.clone(),
                subtitle,
                QuickOpenKind::Connection,
                Some(conn_id),
                Some(conn.name.clone()),
                Some(conn.database.clone()),
                None,
                None,
                None,
                Some("↵ Connect".to_string()),
            ));
        }
    }

    // 2. CACHED TABLES, VIEWS, PROCEDURES, FUNCTIONS FROM SQLITE
    if let Some(pool) = &tabular.db_pool {
        let pool_clone = pool.clone();
        let rt = tabular.get_runtime();
        let fetched = rt.block_on(async {
            sqlx::query_as::<_, (i64, String, String, String)>(
                "SELECT connection_id, database_name, table_name, table_type FROM table_cache ORDER BY table_name ASC"
            )
            .fetch_all(pool_clone.as_ref())
            .await
            .unwrap_or_default()
        });

        // Satu item diagram per (koneksi, database) yang punya tabel.
        let mut diagram_dbs: Vec<(i64, String)> = Vec::new();
        for (conn_id, db_name, tbl_name, tbl_type) in fetched {
            if tbl_type.eq_ignore_ascii_case("table")
                && conn_map
                    .get(&conn_id)
                    .is_some_and(|c| supports_diagram(&c.connection_type))
                && !diagram_dbs
                    .iter()
                    .any(|(c, d)| *c == conn_id && *d == db_name)
            {
                diagram_dbs.push((conn_id, db_name.clone()));
            }
            let kind = match tbl_type.to_lowercase().as_str() {
                "view" | "matview" => QuickOpenKind::View,
                "procedure" => QuickOpenKind::Procedure,
                "function" => QuickOpenKind::Function,
                // Trigger, event, dan tipe bukan relasi yang bisa dibuka sebagai tabel.
                "trigger" | "event" | "type" => continue,
                _ => QuickOpenKind::Table,
            };

            let id = format!("{}_{}_{}_{}", kind.label(), conn_id, db_name, tbl_name);
            if seen_ids.insert(id.clone()) {
                let conn_name = conn_map
                    .get(&conn_id)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| format!("Conn #{}", conn_id));

                let subtitle = format!("{} • {} • {}", kind.label(), db_name, conn_name);

                items.push(QuickOpenItem::new(
                    id,
                    tbl_name.clone(),
                    subtitle,
                    kind,
                    Some(conn_id),
                    Some(conn_name),
                    Some(db_name),
                    Some(tbl_name),
                    None,
                    None,
                    Some("↵ Open".to_string()),
                ));
            }
        }

        for (conn_id, db_name) in diagram_dbs {
            let conn_name = conn_map
                .get(&conn_id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| format!("Conn #{}", conn_id));
            items.push(diagram_item(conn_id, &conn_name, &db_name));
        }
    }

    // Fallback/Supplementary: Traverse tabular.items_tree in RAM for active session objects
    fn scan_tree_nodes(
        nodes: &[models::structs::TreeNode],
        items: &mut Vec<QuickOpenItem>,
        seen_ids: &mut HashSet<String>,
        conn_map: &HashMap<i64, ConnectionConfig>,
    ) {
        for node in nodes {
            let kind = match node.node_type {
                NodeType::Table => Some(QuickOpenKind::Table),
                NodeType::View => Some(QuickOpenKind::View),
                NodeType::StoredProcedure => Some(QuickOpenKind::Procedure),
                NodeType::UserFunction => Some(QuickOpenKind::Function),
                NodeType::Connection => Some(QuickOpenKind::Connection),
                _ => None,
            };

            if let Some(k) = kind {
                let conn_id = node.connection_id;
                let db_name = node.database_name.clone().unwrap_or_default();
                let id = format!("{}_{:?}_{}_{}", k.label(), conn_id, db_name, node.name);

                if seen_ids.insert(id.clone()) {
                    let conn_name = conn_id
                        .and_then(|cid| conn_map.get(&cid).map(|c| c.name.clone()))
                        .unwrap_or_else(|| "Database".to_string());

                    let subtitle = if db_name.is_empty() {
                        format!("{} • {}", k.label(), conn_name)
                    } else {
                        format!("{} • {} • {}", k.label(), db_name, conn_name)
                    };

                    items.push(QuickOpenItem::new(
                        id,
                        node.name.clone(),
                        subtitle,
                        k,
                        conn_id,
                        Some(conn_name),
                        if db_name.is_empty() {
                            None
                        } else {
                            Some(db_name)
                        },
                        Some(node.name.clone()),
                        node.file_path.clone(),
                        None,
                        Some("↵ Open".to_string()),
                    ));
                }
            }

            scan_tree_nodes(&node.children, items, seen_ids, conn_map);
        }
    }
    scan_tree_nodes(&tabular.items_tree, &mut items, &mut seen_ids, &conn_map);

    // 3. SAVED QUERIES (From query tree & directory)
    fn scan_query_nodes(
        nodes: &[models::structs::TreeNode],
        items: &mut Vec<QuickOpenItem>,
        seen_ids: &mut HashSet<String>,
    ) {
        for node in nodes {
            if node.node_type == NodeType::Query {
                let id = format!("query_{}", node.file_path.as_deref().unwrap_or(&node.name));
                if seen_ids.insert(id.clone()) {
                    let subtitle = node.file_path.as_deref().unwrap_or("Saved SQL Query");
                    items.push(QuickOpenItem::new(
                        id,
                        node.name.clone(),
                        format!("Saved Query • {}", subtitle),
                        QuickOpenKind::SavedQuery,
                        node.connection_id,
                        None,
                        node.database_name.clone(),
                        None,
                        node.file_path.clone(),
                        None,
                        Some("↵ Open Query".to_string()),
                    ));
                }
            }
            scan_query_nodes(&node.children, items, seen_ids);
        }
    }
    scan_query_nodes(&tabular.queries_tree, &mut items, &mut seen_ids);

    // Also scan queries directory directly if queries_tree is shallow
    let query_dir = directory::get_query_dir();
    if let Ok(entries) = std::fs::read_dir(&query_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "sql") {
                let file_name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("query.sql")
                    .to_string();
                let path_str = path.to_string_lossy().to_string();
                let id = format!("query_{}", path_str);
                if seen_ids.insert(id.clone()) {
                    items.push(QuickOpenItem::new(
                        id,
                        file_name,
                        format!("Saved Query • {}", path_str),
                        QuickOpenKind::SavedQuery,
                        None,
                        None,
                        None,
                        None,
                        Some(path_str),
                        None,
                        Some("↵ Open Query".to_string()),
                    ));
                }
            }
        }
    }

    // 4. QUERY HISTORY (From RAM or SQLite) — disaring sesuai project aktif.
    let active_project = crate::window_egui::project_ui::active(tabular).cloned();
    for hist in &tabular.history_items {
        if let Some(project) = active_project.as_ref()
            && !crate::window_egui::project_ui::history_item_in_project(
                tabular,
                project,
                hist.connection_id,
                &hist.connection_name,
            )
        {
            continue;
        }
        let clean_sql = hist
            .query
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let preview_title = if clean_sql.len() > 60 {
            format!("{}…", &clean_sql[..60])
        } else {
            clean_sql.clone()
        };

        let id = format!("hist_{}_{}", hist.connection_id, hist.executed_at);
        if seen_ids.insert(id.clone()) {
            let subtitle = format!("History • {} • {}", hist.connection_name, hist.executed_at);
            items.push(QuickOpenItem::new(
                id,
                preview_title,
                subtitle,
                QuickOpenKind::History,
                Some(hist.connection_id),
                Some(hist.connection_name.clone()),
                None,
                None,
                None,
                Some(hist.query.clone()),
                Some("↵ Run / Edit".to_string()),
            ));
        }
    }

    // If history in RAM is empty, try loading from SQLite
    if tabular.history_items.is_empty()
        && let Some(pool) = &tabular.db_pool
    {
        let pool_clone = pool.clone();
        let rt = tabular.get_runtime();
        let history_rows = rt.block_on(async {
            sqlx::query_as::<_, (i64, String, i64, String, String)>(
                "SELECT id, query_text, connection_id, connection_name, executed_at FROM query_history ORDER BY executed_at DESC LIMIT 60"
            )
            .fetch_all(pool_clone.as_ref())
            .await
            .unwrap_or_default()
        });

        for (_hid, q_text, conn_id, conn_name, exec_at) in history_rows {
            if let Some(project) = active_project.as_ref()
                && !crate::window_egui::project_ui::history_item_in_project(
                    tabular, project, conn_id, &conn_name,
                )
            {
                continue;
            }
            let clean_sql = q_text
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let preview_title = if clean_sql.len() > 60 {
                format!("{}…", &clean_sql[..60])
            } else {
                clean_sql.clone()
            };

            let id = format!("hist_{}_{}", conn_id, exec_at);
            if seen_ids.insert(id.clone()) {
                let subtitle = format!("History • {} • {}", conn_name, exec_at);
                items.push(QuickOpenItem::new(
                    id,
                    preview_title,
                    subtitle,
                    QuickOpenKind::History,
                    Some(conn_id),
                    Some(conn_name),
                    None,
                    None,
                    None,
                    Some(q_text),
                    Some("↵ Run / Edit".to_string()),
                ));
            }
        }
    }

    // 5. HTTP API REQUESTS (collection)
    for item in collect_http_items(&tabular.yaak_workspaces) {
        if seen_ids.insert(item.id.clone()) {
            items.push(item);
        }
    }

    // 5b. Repository Git, suite test, dan comparison ditambahkan oleh
    // `refresh_tool_items` setiap Quick Open dibuka.

    // 5c. Preferences (data statis, tanpa I/O).
    items.extend(setting_items());

    // 6. ACTIONS & COMMANDS
    let commands = [
        (
            "Query: Run",
            "Execute the current query or selection",
            "⌘ Enter",
        ),
        (
            "Query: Format SQL",
            "Format and beautify SQL query",
            "⌘ Shift+F",
        ),
        (
            "Query: Explain",
            "Inspect query execution plan",
            "⌘ Shift+E",
        ),
        (
            "Query: Stop Fetching",
            "Stop fetching and keep the rows already loaded",
            "⌘ Shift+.",
        ),
        ("Query: New Tab", "Open a new query editor tab", "⌘T"),
        ("Query: Close Tab", "Close current editor tab", "⌘W"),
        (
            "Editor: Edit SQL Snippets...",
            "Edit your own autocomplete snippets (snippets.json, $0 marks the cursor)",
            "",
        ),
        ("Query: Save Tab", "Save query to file", "⌘S"),
        (
            "Query: Open SQL File...",
            "Open .sql file, save to queries, and open in editor",
            "⌘O",
        ),
        (
            "File: Open File...",
            "View an image, PDF, Markdown, CSV/XLSX, or source code file",
            "",
        ),
        (
            "Editor: Go to Definition",
            "Navigate to symbol / table in tree",
            "F12",
        ),
        (
            "Editor: Rename Symbol",
            "Rename table/column across query",
            "F2",
        ),
        (
            "Editor: Next Problem",
            "Move to the next error or warning in the query",
            "F8",
        ),
        (
            "Editor: Previous Problem",
            "Move to the previous error or warning in the query",
            "",
        ),
        (
            "Editor: Quick Fix",
            "Apply the suggested fix at the cursor",
            "",
        ),
        (
            "Editor: Show Hover Info",
            "Explain the problem or name at the cursor in detail",
            "",
        ),
        (
            "Editor: Toggle Fold",
            "Fold or unfold the region at the cursor",
            "",
        ),
        (
            "Editor: Fold All",
            "Fold every statement, block and comment",
            "",
        ),
        ("Editor: Unfold All", "Show every folded region again", ""),
        (
            "Editor: Toggle Bookmark",
            "Bookmark the line at the cursor",
            "",
        ),
        (
            "Editor: Next Bookmark",
            "Jump to the next bookmarked line",
            "",
        ),
        (
            "Editor: Previous Bookmark",
            "Jump to the previous bookmarked line",
            "",
        ),
        (
            "Editor: Go to Bookmark...",
            "List this tab's bookmarks and jump to one",
            "",
        ),
        (
            "Editor: Toggle Lint Suggestions",
            "Show or hide style and performance suggestions while typing",
            "",
        ),
        (
            "Editor: Show Problems",
            "List the errors and warnings found in the query",
            "",
        ),
        (
            "Editor: Toggle Live Error Checking",
            "Turn error checking while typing on or off",
            "",
        ),
        (
            "Editor: Toggle Find & Replace",
            "Open search and replace toolbar",
            "⌘F",
        ),
        ("Editor: Toggle Word Wrap", "Wrap long SQL query lines", ""),
        (
            "Editor: Toggle Vim Mode",
            "Vim normal and insert modes in the SQL editor",
            "",
        ),
        (
            "Editor: Toggle Line Numbers",
            "Show or hide editor line numbers",
            "",
        ),
        ("Data: Export CSV", "Export current result set to CSV", ""),
        ("Data: Export JSON", "Export current result set to JSON", ""),
        (
            "Data: Export SQL Inserts",
            "Export data as SQL INSERT statements",
            "",
        ),
        (
            "Data: Export Markdown",
            "Export table results as Markdown",
            "",
        ),
        ("Data: Import CSV", "Import CSV data into table", ""),
        (
            "Data: Export with Options",
            "Export the result as HTML, XML, NDJSON, Parquet and more, with encoding and encryption",
            "",
        ),
        (
            "Data: Open Data File",
            "Open a CSV, JSON, Excel or Parquet file as a table without importing it",
            "",
        ),
        (
            "Data: Transfer Tables",
            "Copy tables between connections, also across database engines",
            "",
        ),
        (
            "Data: Compare Data",
            "Compare two tables row by row and generate a sync script",
            "",
        ),
        (
            "Data: Export Database Objects",
            "Export tables, views, routines, triggers and privileges as SQL",
            "",
        ),
        (
            "Data: Decrypt Exported File",
            "Decrypt an encrypted .enc export",
            "",
        ),
        (
            "Transaction: Begin / Toggle",
            "Toggle transactional execution mode",
            "⌘ Shift+T",
        ),
        (
            "Transaction: Commit",
            "Commit pending transaction changes",
            "",
        ),
        (
            "Transaction: Rollback",
            "Rollback pending transaction changes",
            "",
        ),
        (
            "DBA: Live Process Monitor",
            "Open real-time processlist monitor & kill queries",
            "",
        ),
        (
            "DBA: Server Dashboard",
            "Real-time QPS, connections, buffer hit ratio and slowest statements",
            "",
        ),
        (
            "Query: Insights (Most Run / Slowest)",
            "Most-run, slowest and increasingly slow queries, plus table load history",
            "",
        ),
        (
            "DBA: Deadlock & Lock Tree",
            "Inspect active lock dependencies and blocking hierarchy",
            "",
        ),
        (
            "DBA: Manage Users & Privileges",
            "Open User & Role Management and Object Grants GUI",
            "",
        ),
        (
            "DBA: Create New User",
            "Create database user account & assign permissions",
            "",
        ),
        (
            "Plugins: Extensibility & Wasm Automation",
            "Run Wasm plugins, export Parquet/DuckDB & generate ORM models",
            "",
        ),
        ("View: Refresh", "Refresh active database or table", "⌘R"),
        (
            "Preferences: Color Theme",
            "Change editor and UI color palette",
            "",
        ),
        (
            "Preferences: Settings",
            "Configure application settings",
            "⌘,",
        ),
        (
            "Preferences: Labs",
            "Turn experimental features on or off",
            "",
        ),
        (
            "Help: Keyboard Shortcuts",
            "View and customize keyboard shortcuts",
            "",
        ),
        (
            "Export All Data (ZIP)",
            "Export all connections, queries, HTTP APIs, and history to a ZIP file",
            "",
        ),
        (
            "Import All Data (ZIP)",
            "Restore all connections, queries, HTTP APIs, and history from a ZIP file",
            "",
        ),
    ];

    let menu_commands = crate::window_egui::app_menu::PALETTE_COMMANDS
        .iter()
        .map(|(title, sub)| (*title, *sub, ""))
        .filter(|(title, ..)| crate::window_egui::app_menu::command_available(title));
    for (cmd_title, cmd_sub, sc) in commands.into_iter().chain(menu_commands) {
        // Label shortcut diambil dari keymap agar selalu sesuai binding aktif.
        let bound = command_shortcut_action(cmd_title).map(|a| tabular.keymap.label(a));
        let sc = bound.as_deref().unwrap_or(sc);
        let id = format!("cmd_{}", cmd_title);
        if seen_ids.insert(id.clone()) {
            items.push(QuickOpenItem::new(
                id,
                cmd_title.to_string(),
                format!("Command • {}", cmd_sub),
                QuickOpenKind::Command,
                None,
                None,
                None,
                None,
                None,
                Some(cmd_title.to_string()),
                if sc.is_empty() {
                    None
                } else {
                    Some(sc.to_string())
                },
            ));
        }
    }

    items
}

/// Jenis database yang punya fitur diagram (sama dengan menu sidebar).
fn supports_diagram(db_type: &models::enums::DatabaseType) -> bool {
    matches!(
        db_type,
        models::enums::DatabaseType::MySQL
            | models::enums::DatabaseType::PostgreSQL
            | models::enums::DatabaseType::SQLite
            | models::enums::DatabaseType::MsSQL
    )
}

fn simple_item(id: String, title: String, subtitle: String, kind: QuickOpenKind) -> QuickOpenItem {
    QuickOpenItem::new(
        id,
        title,
        subtitle,
        kind,
        None,
        None,
        None,
        None,
        None,
        None,
        Some("↵ Open".to_string()),
    )
}

/// Item Quick Open untuk setiap entri indeks Preferences (`setting:<indeks>`).
fn setting_items() -> Vec<QuickOpenItem> {
    let visible = crate::window_egui::PrefTab::visible();
    crate::window_egui::settings_index::SETTINGS
        .iter()
        .enumerate()
        .filter(|(_, s)| visible.contains(&s.tab))
        .map(|(i, s)| {
            let title = if s.label.is_empty() {
                s.section
            } else {
                s.label
            };
            let mut item = simple_item(
                format!("setting:{i}"),
                title.to_string(),
                format!("{} / {}", s.tab.label(), s.section),
                QuickOpenKind::Setting,
            );
            if !s.keywords.is_empty() {
                item.title_lower = format!("{} {}", item.title_lower, s.keywords.to_lowercase());
            }
            item
        })
        .collect()
}

/// Perbarui item repo Git, suite test, dan comparison. Repo dan comparison
/// diambil dari RAM setiap kali; suite dibaca ulang dari disk hanya bila
/// revisinya berubah (simpan/hapus suite).
fn refresh_tool_items(tabular: &mut Tabular) {
    if !tabular.git.repos_loaded {
        crate::window_egui::git_jobs::reload_repos(tabular);
    }
    if !tabular.multi_compare.saved_loaded {
        crate::window_egui::multi_compare_jobs::reload_saved(tabular);
    }
    let repos = git_repo_items(&tabular.git.repos);
    let compares = comparison_items(&tabular.multi_compare.saved);
    let rev = crate::http_tests::suites_revision();
    let suites = (tabular.quick_open_state.suites_rev != Some(rev))
        .then(|| suite_items(&crate::http_tests::load_suites()));
    let state = &mut tabular.quick_open_state;
    state.items.retain(|it| {
        !matches!(it.kind, QuickOpenKind::GitRepo | QuickOpenKind::Comparison)
            && (suites.is_none() || it.kind != QuickOpenKind::TestSuite)
    });
    state.items.extend(repos);
    state.items.extend(compares);
    if let Some(suites) = suites {
        state.items.extend(suites);
        state.suites_rev = Some(rev);
    }
}

/// Repository Git yang punya folder lokal (dibuka sebagai Git Graph).
fn git_repo_items(repos: &[crate::git::repos::RepoEntry]) -> Vec<QuickOpenItem> {
    repos
        .iter()
        .filter(|r| r.path.is_some())
        .map(|r| {
            let path = r
                .path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            simple_item(
                format!("git:{}", r.key),
                r.name.clone(),
                format!("Git Repository • {path}"),
                QuickOpenKind::GitRepo,
            )
        })
        .collect()
}

fn suite_items(suites: &[crate::http_tests::HttpTestSuite]) -> Vec<QuickOpenItem> {
    suites
        .iter()
        .map(|s| {
            simple_item(
                format!("suite:{}", s.id),
                s.name.clone(),
                format!("Test Suite • {} step(s)", s.steps.len()),
                QuickOpenKind::TestSuite,
            )
        })
        .collect()
}

fn comparison_items(
    saved: &[crate::data_transfer::multi_compare_saved::SavedMultiCompare],
) -> Vec<QuickOpenItem> {
    saved
        .iter()
        .map(|c| {
            simple_item(
                format!("compare:{}", c.id),
                c.spec.name.clone(),
                format!("Comparison • {} source(s)", c.spec.entries.len()),
                QuickOpenKind::Comparison,
            )
        })
        .collect()
}

/// Item Quick Open untuk membuka diagram penuh satu database.
fn diagram_item(conn_id: i64, conn_name: &str, db_name: &str) -> QuickOpenItem {
    QuickOpenItem::new(
        format!("diagram_{}_{}", conn_id, db_name),
        format!("Diagram: {}", db_name),
        format!("Diagram • {} • {}", db_name, conn_name),
        QuickOpenKind::Diagram,
        Some(conn_id),
        Some(conn_name.to_string()),
        Some(db_name.to_string()),
        None,
        None,
        None,
        Some("↵ Open Diagram".to_string()),
    )
}

/// Semua request HTTP tersimpan di collection, termasuk yang ada di dalam
/// folder bersarang. Subjudul memuat method, jalur workspace/folder, dan URL.
pub fn collect_http_items(
    workspaces: &[crate::http_collection::HttpWorkspace],
) -> Vec<QuickOpenItem> {
    use crate::http_collection::{HttpFolder, SavedRequest};

    fn push_request(items: &mut Vec<QuickOpenItem>, req: &SavedRequest, path: &str) {
        let url = if req.url.trim().is_empty() {
            String::new()
        } else {
            format!(" • {}", req.url.trim())
        };
        let mut item = QuickOpenItem::new(
            format!("http_{}", req.id),
            req.display_name(),
            format!("{} • {}{}", req.method.label(), path, url),
            QuickOpenKind::HttpRequest,
            None,
            None,
            None,
            None,
            None,
            None,
            Some("↵ Open".to_string()),
        );
        item.request_id = Some(req.id.clone());
        items.push(item);
    }

    fn walk_folder(items: &mut Vec<QuickOpenItem>, folder: &HttpFolder, parent: &str) {
        let path = format!("{} / {}", parent, folder.name);
        for req in &folder.requests {
            push_request(items, req, &path);
        }
        for child in &folder.children {
            walk_folder(items, child, &path);
        }
    }

    let mut items = Vec::new();
    for ws in workspaces {
        for req in &ws.requests {
            push_request(&mut items, req, &ws.name);
        }
        for folder in &ws.folders {
            walk_folder(&mut items, folder, &ws.name);
        }
    }
    items
}

/// Cari `SavedRequest` berdasarkan id di seluruh workspace (rekursif).
fn find_saved_request<'a>(
    workspaces: &'a [crate::http_collection::HttpWorkspace],
    request_id: &str,
) -> Option<&'a crate::http_collection::SavedRequest> {
    fn in_folder<'a>(
        folder: &'a crate::http_collection::HttpFolder,
        id: &str,
    ) -> Option<&'a crate::http_collection::SavedRequest> {
        folder
            .requests
            .iter()
            .find(|r| r.id == id)
            .or_else(|| folder.children.iter().find_map(|c| in_folder(c, id)))
    }
    workspaces.iter().find_map(|ws| {
        ws.requests
            .iter()
            .find(|r| r.id == request_id)
            .or_else(|| ws.folders.iter().find_map(|f| in_folder(f, request_id)))
    })
}

/// Execute an item selected from Quick Open
pub fn execute_quick_open_item(tabular: &mut Tabular, item: &QuickOpenItem) {
    info!(
        "🚀 Executing Quick Open Item: [{:?}] {}",
        item.kind, item.title
    );

    match item.kind {
        QuickOpenKind::Table | QuickOpenKind::View => {
            let conn_id = item.connection_id.unwrap_or(0);
            let db_name = item.database_name.clone().unwrap_or_default();
            let table_name = item
                .table_name
                .clone()
                .unwrap_or_else(|| item.title.clone());
            let is_view = item.kind == QuickOpenKind::View;

            tabular.current_connection_id = Some(conn_id);
            if !is_view && tabular.table_bottom_view == models::structs::TableBottomView::Query {
                tabular.table_bottom_view = models::structs::TableBottomView::Data;
            }

            // Find connection info to generate appropriate query
            let conn_opt = tabular
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .cloned();

            if let Some(conn) = conn_opt {
                let tab_title = if is_view {
                    format!("View: {}", table_name)
                } else {
                    format!("Table: {}", table_name)
                };

                let query_content = match conn.connection_type {
                    models::enums::DatabaseType::MySQL => {
                        if !db_name.is_empty() {
                            format!(
                                "USE `{}`;\nSELECT * FROM `{}` LIMIT 100;",
                                db_name, table_name
                            )
                        } else {
                            format!("SELECT * FROM `{}` LIMIT 100;", table_name)
                        }
                    }
                    models::enums::DatabaseType::PostgreSQL => {
                        if !db_name.is_empty() {
                            format!(
                                "SELECT * FROM \"{}\".\"{}\" LIMIT 100;",
                                db_name, table_name
                            )
                        } else {
                            format!("SELECT * FROM \"{}\" LIMIT 100;", table_name)
                        }
                    }
                    models::enums::DatabaseType::MsSQL => {
                        crate::driver_mssql::build_mssql_select_query(
                            db_name.clone(),
                            table_name.clone(),
                        )
                    }
                    models::enums::DatabaseType::Redis => {
                        format!("SCAN 0 MATCH *{}* COUNT 100", table_name)
                    }
                    models::enums::DatabaseType::MongoDB => {
                        format!(
                            "// Sample collection {}\ndb.{}.find().limit(100)",
                            table_name, table_name
                        )
                    }
                    models::enums::DatabaseType::SQLite | models::enums::DatabaseType::ApiHttp => {
                        format!("SELECT * FROM `{}` LIMIT 100;", table_name)
                    }
                    models::enums::DatabaseType::Plugin(ref id) => {
                        crate::driver_api::query::preview_query(
                            &crate::driver_api::query::capabilities(id),
                            &db_name,
                            &table_name,
                            100,
                        )
                    }
                };

                // Create new tab or switch to existing
                if let Some(existing_idx) = editor::find_tab_for_target(
                    tabular,
                    &tab_title,
                    conn_id,
                    if db_name.is_empty() {
                        None
                    } else {
                        Some(&db_name)
                    },
                ) {
                    editor::switch_to_tab(tabular, existing_idx);
                } else {
                    editor::create_new_tab_with_connection_and_database(
                        tabular,
                        tab_title.clone(),
                        query_content.clone(),
                        Some(conn_id),
                        if db_name.is_empty() {
                            None
                        } else {
                            Some(db_name.clone())
                        },
                    );
                }

                // Jalankan query di latar belakang; hasil masuk ke tab ini lewat
                // pipeline hasil query standar sehingga UI tidak freeze.
                tabular.run_query_for_active_tab(conn_id, query_content);
            }
        }
        QuickOpenKind::Procedure | QuickOpenKind::Function => {
            let conn_id = item.connection_id.unwrap_or(0);
            let db_name = item.database_name.clone();
            let proc_name = item
                .table_name
                .clone()
                .unwrap_or_else(|| item.title.clone());

            tabular.current_connection_id = Some(conn_id);
            let conn_opt = tabular
                .connections
                .iter()
                .find(|c| c.id == Some(conn_id))
                .cloned();

            if let Some(conn) = conn_opt {
                // Source diambil async (tanpa memblokir UI) bila engine didukung.
                if let Some(ctx) = tabular.egui_ctx.clone()
                    && crate::schema_objects::catalog::routine_source_query(
                        &conn.connection_type,
                        crate::schema_objects::catalog::RoutineKind::Procedure,
                        &proc_name,
                    )
                    .is_some()
                {
                    crate::window_egui::schema_actions::queue_action(
                        &ctx,
                        crate::window_egui::schema_actions::SchemaAction::ViewSource {
                            conn_id,
                            database: db_name.clone(),
                            kind: crate::schema_objects::catalog::RoutineKind::Procedure,
                            name: proc_name.clone(),
                            export: false,
                        },
                    );
                    return;
                }
                let definition_opt = crate::connection::fetch_procedure_definition(
                    &conn,
                    db_name.as_deref(),
                    &proc_name,
                );
                let content = match definition_opt {
                    Some(sql) if !sql.trim().is_empty() => sql,
                    _ => format!(
                        "-- Stored Procedure: {}\n-- Database: {}\n-- Connection: {}\n\n",
                        proc_name,
                        db_name.as_deref().unwrap_or("default"),
                        conn.name
                    ),
                };

                let tab_title = format!("Proc: {}", proc_name);
                editor::create_new_tab_with_connection_and_database(
                    tabular,
                    tab_title,
                    content,
                    Some(conn_id),
                    db_name,
                );
            }
        }
        QuickOpenKind::SavedQuery => {
            if let Some(file_path) = &item.file_path {
                let _ = sidebar_query::open_query_file(tabular, file_path);
            }
        }
        QuickOpenKind::History => {
            let query_sql = item.sql_content.clone().unwrap_or_default();
            let conn_id = item.connection_id;
            let tab_title = format!("Hist-{}", chrono::Local::now().format("%m%d %H:%M"));

            editor::create_new_tab_with_connection_and_database(
                tabular,
                tab_title,
                query_sql,
                conn_id,
                item.database_name.clone(),
            );
        }
        QuickOpenKind::Connection => {
            if let Some(conn_id) = item.connection_id {
                tabular.current_connection_id = Some(conn_id);
                // Expand connection node in tree
                for node in &mut tabular.items_tree {
                    if node.connection_id == Some(conn_id) {
                        node.is_expanded = true;
                        break;
                    }
                }
            }
        }
        QuickOpenKind::Command => {
            if let Some(cmd) = &item.sql_content {
                editor::execute_command(tabular, cmd);
            }
        }
        QuickOpenKind::HttpRequest => {
            let saved = item
                .request_id
                .as_deref()
                .and_then(|id| find_saved_request(&tabular.yaak_workspaces, id))
                .cloned();
            match saved {
                Some(req) => {
                    crate::sidebar_collection::apply_collection_request_to_active_tab(tabular, &req)
                }
                None => tabular
                    .toasts
                    .warning(format!("Saved request '{}' no longer exists", item.title)),
            }
        }
        QuickOpenKind::Diagram => {
            if let (Some(conn_id), Some(db_name)) = (item.connection_id, item.database_name.clone())
            {
                tabular.show_database_diagram(conn_id, db_name);
            }
        }
        QuickOpenKind::GitRepo => {
            if let Some(key) = item.id.strip_prefix("git:") {
                crate::window_egui::git_graph_jobs::open_graph(tabular, key);
            }
        }
        QuickOpenKind::TestSuite => {
            if let Some(id) = item.id.strip_prefix("suite:") {
                crate::window_egui::integration_test_ui::open_suite(tabular, id);
            }
        }
        QuickOpenKind::Comparison => {
            if let Some(id) = item
                .id
                .strip_prefix("compare:")
                .and_then(|i| i.parse().ok())
            {
                crate::window_egui::multi_compare_ui::open_saved(tabular, id);
            }
        }
        QuickOpenKind::Setting => {
            let entry = item
                .id
                .strip_prefix("setting:")
                .and_then(|i| i.parse::<usize>().ok())
                .and_then(|i| crate::window_egui::settings_index::SETTINGS.get(i));
            if let Some(entry) = entry {
                crate::window_egui::settings_index::open_settings_at(tabular, entry);
            }
        }
    }
}

/// Buka diagram fokus untuk item tabel: tabel itu beserta semua tabel yang
/// berelasi dengannya, di tab baru. Item lain dieksekusi seperti biasa.
pub fn focus_quick_open_item(tabular: &mut Tabular, item: &QuickOpenItem) {
    let (Some(conn_id), true) = (item.connection_id, item.supports_focus()) else {
        execute_quick_open_item(tabular, item);
        return;
    };
    let table = item
        .table_name
        .clone()
        .unwrap_or_else(|| item.title.clone());
    info!("🚀 Quick Open focus diagram: {}", table);
    tabular.open_table_focus_diagram(
        conn_id,
        item.database_name.clone().unwrap_or_default(),
        table,
    );
}

/// Helper function to open Quick Open modal (instant cached load)
pub fn open_quick_open(tabular: &mut Tabular) {
    // Indeks tabel cukup diperbarui saat daftar item dimuat ulang.
    let sync_schema = tabular.quick_open_state.items.is_empty();
    if sync_schema {
        let items = load_all_quick_open_items(tabular);
        tabular.quick_open_state.items = items;
    } else {
        // Collection HTTP bisa berubah dari banyak jalur (simpan, rename,
        // import, sync); ambil ulang dari RAM agar selalu terbaru.
        let fresh = collect_http_items(&tabular.yaak_workspaces);
        let items = &mut tabular.quick_open_state.items;
        items.retain(|it| it.kind != QuickOpenKind::HttpRequest);
        items.extend(fresh);
    }
    refresh_tool_items(tabular);
    tabular.quick_open_state.is_open = true;
    tabular.quick_open_state.query.clear();
    tabular.quick_open_state.selected_index = 0;
    tabular.quick_open_state.active_category = None;
    tabular.quick_open_state.request_focus = true;
    tabular.quick_open_state.scroll_to_selected = true;
    tabular.quick_open_state.refilter();
    tabular.show_command_palette = false;
    spawn_index_sync(tabular, sync_schema);
}

/// Penanda sinkronisasi indeks vektor sedang berjalan (maksimal satu).
static INDEX_SYNC_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
/// Sinkronisasi skema diminta saat sinkronisasi lain masih berjalan.
static SCHEMA_SYNC_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Perbarui embedding history (hanya baris yang berubah) dan, bila
/// `sync_schema`, embedding tabel (nama + kolom) semua database di cache.
/// Berjalan di runtime latar supaya palette terbuka seketika; pencarian
/// pertama boleh memakai indeks lama.
fn spawn_index_sync(tabular: &mut Tabular, sync_schema: bool) {
    use std::sync::atomic::Ordering;
    let Some(pool) = tabular.db_pool.clone() else {
        return;
    };
    if sync_schema {
        SCHEMA_SYNC_PENDING.store(true, Ordering::SeqCst);
    }
    if INDEX_SYNC_IN_FLIGHT.swap(true, Ordering::SeqCst) {
        return;
    }
    /// Lepas penanda juga bila task panik atau dibatalkan.
    struct InFlightGuard;
    impl Drop for InFlightGuard {
        fn drop(&mut self) {
            INDEX_SYNC_IN_FLIGHT.store(false, Ordering::SeqCst);
        }
    }
    let rt = tabular.get_runtime();
    rt.spawn(async move {
        let _guard = InFlightGuard;
        if SCHEMA_SYNC_PENDING.swap(false, Ordering::SeqCst) {
            if let Err(e) = crate::vector_index::sync_all_schema_embeddings(&pool).await {
                log::debug!("[QUICK-OPEN] Schema vector index sync failed: {e}");
            }
        }
        if let Err(e) = crate::vector_index::sync_history_embeddings(&pool).await {
            log::debug!("[QUICK-OPEN] History vector index sync failed: {e}");
        }
    });
}

/// Jadwalkan pencarian semantik untuk query saat ini (debounce). Dipanggil
/// setelah `refilter()`, yang sudah membatalkan pencarian sebelumnya.
fn schedule_semantic_search(tabular: &mut Tabular, ctx: &egui::Context) {
    let state = &mut tabular.quick_open_state;
    let (_, clean_query) = parse_query_prefix(state.query.trim());
    if clean_query.chars().count() < 3 {
        return;
    }
    state.semantic.due = Some(std::time::Instant::now() + SEMANTIC_DEBOUNCE);
    ctx.request_repaint_after(SEMANTIC_DEBOUNCE);
}

/// Dipanggil tiap frame selama palette tampil: jalankan pencarian yang
/// tenggat debounce-nya lewat dan gabungkan hit yang sudah tiba.
fn poll_semantic_search(tabular: &mut Tabular, ctx: &egui::Context) {
    if let Some(due) = tabular.quick_open_state.semantic.due {
        let now = std::time::Instant::now();
        if now >= due {
            tabular.quick_open_state.semantic.due = None;
            spawn_semantic_search(tabular, ctx);
        } else {
            ctx.request_repaint_after(due - now);
        }
    }

    let state = &mut tabular.quick_open_state;
    let mut latest: Option<SemanticHits> = None;
    if let Some((_, rx)) = &state.semantic.channel {
        while let Ok(hits) = rx.try_recv() {
            if hits.seq == state.semantic.seq {
                latest = Some(hits);
            }
        }
    }
    if let Some(hits) = latest
        && state.is_open
    {
        merge_semantic_hits(state, hits);
    }
}

/// Cari history dan tabel yang isinya mirip dengan query (via indeks vektor)
/// di runtime latar; hasil dikirim lewat channel lalu digabung oleh
/// [`poll_semantic_search`].
fn spawn_semantic_search(tabular: &mut Tabular, ctx: &egui::Context) {
    let (filter_kind, clean_query) = parse_query_prefix(tabular.quick_open_state.query.trim());
    let category = filter_kind.or(tabular.quick_open_state.active_category);
    if clean_query.chars().count() < 3 {
        return;
    }
    let query = clean_query.to_string();
    let Some(pool) = tabular.db_pool.clone() else {
        return;
    };
    let want_history = matches!(category, None | Some(QuickOpenKind::History));
    let want_tables = matches!(
        category,
        None | Some(QuickOpenKind::Table) | Some(QuickOpenKind::Diagram)
    );
    if !want_history && !want_tables {
        return;
    }

    let semantic = &mut tabular.quick_open_state.semantic;
    let seq = semantic.seq;
    let tx = semantic
        .channel
        .get_or_insert_with(std::sync::mpsc::channel)
        .0
        .clone();
    let ctx = ctx.clone();
    let rt = tabular.get_runtime();
    rt.spawn(async move {
        let history = if want_history {
            crate::vector_index::search_history(
                &pool,
                &query,
                10,
                crate::vector_index::HISTORY_MAX_DISTANCE,
            )
            .await
        } else {
            Ok(Vec::new())
        };
        let tables = if want_tables {
            crate::vector_index::search_tables(
                &pool,
                &query,
                20,
                crate::vector_index::TABLE_MAX_DISTANCE,
            )
            .await
        } else {
            Ok(Vec::new())
        };
        let history = history.unwrap_or_else(|e| {
            log::debug!("[QUICK-OPEN] Semantic history search failed: {e}");
            Vec::new()
        });
        let tables = tables.unwrap_or_else(|e| {
            log::debug!("[QUICK-OPEN] Semantic table search failed: {e}");
            Vec::new()
        });
        if tx
            .send(SemanticHits {
                seq,
                history,
                tables,
            })
            .is_ok()
        {
            ctx.request_repaint();
        }
    });
}

/// Tambahkan hit semantik ke hasil filter, termasuk yang tidak cocok secara
/// fuzzy. Skornya sengaja di bawah kecocokan teks literal agar hasil persis
/// tetap di atas. Bila pengguna belum menavigasi (pilihan masih di baris
/// pertama) pilihan tetap di hasil teratas seperti sebelumnya; bila sudah,
/// item yang dipilihnya tetap terpilih setelah daftar diurutkan ulang.
fn merge_semantic_hits(state: &mut QuickOpenState, hits: SemanticHits) {
    let mut matched: Vec<(usize, i32)> = Vec::new();
    for (sql, distance) in hits.history {
        if let Some(idx) = state.items.iter().position(|it| {
            it.kind == QuickOpenKind::History && it.sql_content.as_deref() == Some(sql.as_str())
        }) {
            matched.push((idx, semantic_score(1.0 - distance)));
        }
    }
    for (conn_id, db_name, table, distance) in hits.tables {
        if let Some(idx) = state.items.iter().position(|it| {
            it.kind == QuickOpenKind::Table
                && it.connection_id == Some(conn_id)
                && it.database_name.as_deref() == Some(db_name.as_str())
                && it.table_name.as_deref() == Some(table.as_str())
        }) {
            matched.push((idx, semantic_score(1.0 - distance)));
        }
    }

    let selected_item = (state.selected_index > 0)
        .then(|| state.filtered_items.get(state.selected_index))
        .flatten()
        .map(|&(idx, _)| idx);
    let mut changed = false;
    for (idx, semantic_score) in matched {
        match state.filtered_items.iter_mut().find(|(i, _)| *i == idx) {
            Some(entry) if entry.1 < semantic_score => {
                entry.1 = semantic_score;
                changed = true;
            }
            Some(_) => {}
            None => {
                state.filtered_items.push((idx, semantic_score));
                changed = true;
            }
        }
    }

    if changed {
        let items = &state.items;
        state.filtered_items.sort_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| items[a.0].title.len().cmp(&items[b.0].title.len()))
        });
        // Hit datang belakangan: jangan pindahkan pilihan yang sudah dinavigasi.
        if let Some(sel) = selected_item
            && let Some(pos) = state.filtered_items.iter().position(|&(i, _)| i == sel)
        {
            state.selected_index = pos;
        }
    }
}

/// Helper function to navigate Quick Open modal
pub fn navigate_quick_open(tabular: &mut Tabular, delta: i32) {
    tabular.quick_open_state.navigate(delta);
}

/// Helper function to cycle filter categories
pub fn cycle_filter_category(tabular: &mut Tabular) {
    tabular.quick_open_state.cycle_category();
}

/// Filter Diagram aktif (chip atau prefix `d:`): Enter pada tabel = fokus.
fn diagram_filter_active(state: &QuickOpenState) -> bool {
    parse_query_prefix(state.query.trim())
        .0
        .or(state.active_category)
        == Some(QuickOpenKind::Diagram)
}

/// Jalankan aksi utama item; di bawah filter Diagram, tabel dibuka sebagai
/// diagram fokus.
fn run_item(tabular: &mut Tabular, item: &QuickOpenItem, focus: bool) {
    let focus = focus || diagram_filter_active(&tabular.quick_open_state);
    tabular.quick_open_state.close();
    if focus {
        focus_quick_open_item(tabular, item);
    } else {
        execute_quick_open_item(tabular, item);
    }
}

/// Shift+Enter: buka diagram fokus untuk tabel terpilih.
pub fn focus_selected_quick_open(tabular: &mut Tabular) {
    if let Some(item) = selected_item(&tabular.quick_open_state) {
        run_item(tabular, &item, true);
    }
}

fn selected_item(state: &QuickOpenState) -> Option<QuickOpenItem> {
    let &(item_idx, _) = state.filtered_items.get(state.selected_index)?;
    state.items.get(item_idx).cloned()
}

/// Helper function to execute selected item
pub fn execute_selected_quick_open(tabular: &mut Tabular) {
    if let Some(item) = selected_item(&tabular.quick_open_state) {
        run_item(tabular, &item, false);
    }
}

/// Render the Universal Quick Open Modal UI with 60 FPS Virtualized Scrolling
pub fn render_quick_open(tabular: &mut Tabular, ctx: &egui::Context) {
    let progress = window_egui::style::render_modal_backdrop(
        ctx,
        "quick_open_spotlight",
        tabular.quick_open_state.is_open,
    );
    if progress <= 0.01 {
        return;
    }
    poll_semantic_search(tabular, ctx);

    let screen_rect = ctx.content_rect();
    let modal_width = 680.0_f32.min(screen_rect.width() - 32.0);
    let modal_x = screen_rect.center().x - modal_width / 2.0;
    let (base_y, _) =
        window_egui::style::spotlight_metrics(ctx, (screen_rect.height() * 0.12).max(60.0));
    let animated_y = base_y + (1.0 - progress) * -25.0;

    let is_dark = ctx.global_style().visuals.dark_mode;
    let bg_color = if is_dark {
        egui::Color32::from_rgb(22, 24, 33)
    } else {
        egui::Color32::from_rgb(255, 255, 255)
    };
    let border_color = if is_dark {
        egui::Color32::from_rgb(48, 54, 72)
    } else {
        egui::Color32::from_rgb(215, 222, 235)
    };
    let accent_color = window_egui::style::theme_accent(ctx);

    egui::Area::new(egui::Id::new("universal_quick_open_area"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(modal_x, animated_y))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(bg_color)
                .stroke(egui::Stroke::new(1.0, border_color))
                .corner_radius(egui::CornerRadius::same(14u8))
                .shadow(egui::Shadow {
                    offset: [0, 16],
                    blur: 36,
                    spread: 0,
                    color: egui::Color32::from_black_alpha(150),
                })
                .inner_margin(egui::Margin::same(0))
                .show(ui, |ui| {
                    ui.set_width(modal_width);
                    ui.vertical(|ui| {
                        // ─── SEARCH INPUT ROW ───────────────────────────────────────
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(16, 14))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui_icons::icons::ICON_SEARCH.rich_text()
                                            .size(18.0)
                                            .color(accent_color),
                                    );
                                    ui.add_space(6.0);

                                    let search_id = search_field_id();
                                    let resp = crate::window_egui::style::commit_search_on_enter(
                                        ui,
                                        search_id,
                                        &mut tabular.quick_open_state.query,
                                        |ui, draft| {
                                            let text_edit = egui::TextEdit::singleline(draft)
                                                .id(search_id)
                                                .hint_text("Search tables, diagrams, HTTP APIs, queries, history, connections... (⌘P / ⌘K)")
                                                .frame(egui::Frame::NONE)
                                                .font(egui::FontId::proportional(16.0));
                                            ui.add_sized([modal_width - 130.0, 28.0], text_edit)
                                        },
                                    );

                                    if tabular.quick_open_state.request_focus {
                                        resp.request_focus();
                                        tabular.quick_open_state.request_focus = false;
                                    }

                                    if resp.changed() {
                                        tabular.quick_open_state.refilter();
                                        schedule_semantic_search(tabular, ctx);
                                        tabular.quick_open_state.selected_index = 0;
                                        tabular.quick_open_state.scroll_to_selected = true;
                                    }

                                    // Result count badge
                                    let count = tabular.quick_open_state.filtered_items.len();
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        let badge_bg = if is_dark {
                                            egui::Color32::from_rgb(36, 40, 56)
                                        } else {
                                            egui::Color32::from_rgb(235, 240, 250)
                                        };
                                        egui::Frame::new()
                                            .fill(badge_bg)
                                            .corner_radius(egui::CornerRadius::same(6u8))
                                            .inner_margin(egui::Margin::symmetric(8, 3))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!("{} found", count))
                                                        .size(11.0)
                                                        .color(ui.visuals().text_color().linear_multiply(0.7)),
                                                );
                                            });
                                    });
                                });
                            });

                        // ─── CATEGORY FILTER PILLS ──────────────────────────────────
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(14, 6))
                            .fill(if is_dark {
                                egui::Color32::from_rgb(22, 25, 36)
                            } else {
                                egui::Color32::from_rgb(240, 243, 250)
                            })
                            .show(ui, |ui| {
                                // Layar sempit: deretan chip digulir, bukan melebarkan kartu.
                                let max_w = if modal_width < 680.0 {
                                    modal_width - 28.0
                                } else {
                                    f32::INFINITY
                                };
                                egui::ScrollArea::horizontal()
                                    .id_salt("quick_open_categories")
                                    .max_width(max_w)
                                    .scroll_bar_visibility(
                                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                    )
                                    .show(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let categories: &[(Option<QuickOpenKind>, &str, &str)] = &[
                                        (None, "All", egui_icons::icons::ICON_SELECT_ALL.codepoint),
                                        (Some(QuickOpenKind::Table), "Tables", egui_icons::icons::MDI_TABLE.codepoint),
                                        (Some(QuickOpenKind::View), "Views", egui_icons::icons::ICON_VISIBILITY.codepoint),
                                        (Some(QuickOpenKind::Procedure), "Procedures", egui_icons::icons::MDI_PACKAGE_VARIANT.codepoint),
                                        (Some(QuickOpenKind::SavedQuery), "Saved Queries", egui_icons::icons::ICON_DESCRIPTION.codepoint),
                                        (Some(QuickOpenKind::History), "History", egui_icons::icons::ICON_HISTORY.codepoint),
                                        (Some(QuickOpenKind::Connection), "Connections", egui_icons::icons::MDI_DATABASE.codepoint),
                                        (Some(QuickOpenKind::HttpRequest), "HTTP API", egui_icons::icons::ICON_API.codepoint),
                                        (Some(QuickOpenKind::Diagram), "Diagram", egui_icons::icons::ICON_SCHEMA.codepoint),
                                        (Some(QuickOpenKind::GitRepo), "Git", egui_icons::icons::ICON_SOURCE_BRANCH.codepoint),
                                        (Some(QuickOpenKind::TestSuite), "Tests", egui_icons::icons::ICON_TEST_TUBE.codepoint),
                                        (Some(QuickOpenKind::Comparison), "Comparisons", egui_icons::icons::ICON_DIFFERENCE.codepoint),
                                        (Some(QuickOpenKind::Setting), "Settings", egui_icons::icons::ICON_SETTINGS.codepoint),
                                        (Some(QuickOpenKind::Command), "Commands", egui_icons::icons::ICON_TERMINAL.codepoint),
                                    ];

                                    for (cat, label, icon) in categories {
                                        let is_active = tabular.quick_open_state.active_category == *cat;
                                        let chip_bg = if is_active {
                                            accent_color
                                        } else if is_dark {
                                            egui::Color32::from_rgb(38, 42, 58)
                                        } else {
                                            egui::Color32::from_rgb(230, 235, 245)
                                        };

                                        let chip_text_color = if is_active {
                                            egui::Color32::WHITE
                                        } else if is_dark {
                                            egui::Color32::from_rgb(210, 215, 230)
                                        } else {
                                            egui::Color32::from_rgb(60, 70, 90)
                                        };

                                        let frame = egui::Frame::new()
                                            .fill(chip_bg)
                                            .corner_radius(egui::CornerRadius::same(12u8))
                                            .inner_margin(egui::Margin::symmetric(9, 4));

                                        let chip_resp = frame.show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(egui::RichText::new(*icon).size(11.5));
                                                ui.add_space(2.0);
                                                ui.label(
                                                    egui::RichText::new(*label)
                                                        .size(11.5)
                                                        .strong()
                                                        .color(chip_text_color),
                                                );
                                            });
                                        }).response;

                                        let chip_click = chip_resp.interact(egui::Sense::click());
                                        if chip_click.clicked() {
                                            tabular.quick_open_state.set_category(*cat);
                                        }
                                    }
                                });
                                });
                            });

                        // 1px Border line
                        let line_y = ui.cursor().min.y;
                        ui.painter().hline(
                            modal_x..=(modal_x + modal_width),
                            line_y,
                            egui::Stroke::new(1.0, border_color),
                        );
                        ui.add_space(2.0);

                        // ─── SEARCH RESULTS LIST (VIRTUALIZED WITH show_rows) ───────
                        // Ponsel lanskap: kolom cari, chip, dan footer memakan sekitar 190 pt.
                        let list_height = 360.0_f32
                            .min(screen_rect.height() * 0.5)
                            .min((screen_rect.height() - 190.0).max(90.0));
                        let row_height = 44.0_f32;
                        let total_count = tabular.quick_open_state.filtered_items.len();

                        // (item, buka sebagai diagram fokus?)
                        let mut item_to_execute: Option<(QuickOpenItem, bool)> = None;

                        egui::ScrollArea::vertical()
                            .max_height(list_height)
                            .auto_shrink([false, false])
                            .show_rows(ui, row_height, total_count, |ui, row_range| {
                                if total_count == 0 {
                                    ui.add_space(36.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            egui::RichText::new("No matching items found")
                                                .size(14.0)
                                                .color(ui.visuals().text_color().linear_multiply(0.5)),
                                        );
                                        ui.add_space(6.0);
                                        ui.label(
                                            egui::RichText::new("Tip: Try searching by table name, query text, or use prefix: t: (tables), v: (views), p: (procedures), q: (queries), h: (history), c: (connections), a: (HTTP API), d: (diagram)")
                                                .size(11.5)
                                                .color(ui.visuals().text_color().linear_multiply(0.4)),
                                        );
                                    });
                                    ui.add_space(36.0);
                                } else {
                                    // If keyboard navigation requested scrolling to the selected row
                                    if tabular.quick_open_state.scroll_to_selected {
                                        let sel_idx = tabular.quick_open_state.selected_index.min(total_count.saturating_sub(1));
                                        let target_y = ui.min_rect().min.y + (sel_idx as f32 * row_height);
                                        let target_rect = egui::Rect::from_min_size(
                                            egui::pos2(modal_x, target_y),
                                            egui::vec2(modal_width, row_height),
                                        );
                                        ui.scroll_to_rect(target_rect, Some(egui::Align::Center));
                                        tabular.quick_open_state.scroll_to_selected = false;
                                    }

                                    for filtered_idx in row_range {
                                        let &(item_idx, _score) = match tabular.quick_open_state.filtered_items.get(filtered_idx) {
                                            Some(pair) => pair,
                                            None => continue,
                                        };
                                        let item = match tabular.quick_open_state.items.get(item_idx) {
                                            Some(it) => it,
                                            None => continue,
                                        };

                                        let is_selected = filtered_idx == tabular.quick_open_state.selected_index;
                                        let (badge_bg, badge_fg) = item.kind.badge_color(is_dark);

                                        let row_bg = if is_selected {
                                            if is_dark {
                                                egui::Color32::from_rgb(42, 48, 68)
                                            } else {
                                                egui::Color32::from_rgb(228, 236, 250)
                                            }
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };

                                        let item_frame = egui::Frame::new()
                                            .fill(row_bg)
                                            .corner_radius(egui::CornerRadius::same(8u8))
                                            .inner_margin(egui::Margin::symmetric(12, 6));

                                        let mut focus_rect: Option<egui::Rect> = None;
                                        let row_resp = item_frame.show(ui, |ui| {
                                            ui.set_height(row_height - 12.0);
                                            ui.horizontal(|ui| {
                                                // Category Badge
                                                egui::Frame::new()
                                                    .fill(badge_bg)
                                                    .corner_radius(egui::CornerRadius::same(5u8))
                                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                                    .show(ui, |ui| {
                                                        ui.label(
                                                            egui::RichText::new(format!("{} {}", item.kind.icon(), item.kind.label()))
                                                                .size(10.5)
                                                                .strong()
                                                                .color(badge_fg),
                                                        );
                                                    });

                                                ui.add_space(6.0);

                                                // Title & Subtitle in vertical stack
                                                ui.vertical(|ui| {
                                                    let title_color = if is_selected {
                                                        if is_dark { egui::Color32::WHITE } else { egui::Color32::BLACK }
                                                    } else {
                                                        ui.visuals().text_color()
                                                    };

                                                    ui.label(
                                                        egui::RichText::new(&item.title)
                                                            .size(13.0)
                                                            .strong()
                                                            .color(title_color),
                                                    );

                                                    if !item.subtitle.is_empty() {
                                                        ui.label(
                                                            egui::RichText::new(&item.subtitle)
                                                                .size(10.5)
                                                                .color(ui.visuals().text_color().linear_multiply(0.6)),
                                                        );
                                                    }
                                                });

                                                // Shortcut / Action Hint on the far right
                                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                    if let Some(sc) = &item.shortcut {
                                                        window_egui::style::render_shortcut_badge(ui, sc);
                                                    }
                                                    if item.supports_focus() {
                                                        ui.add_space(4.0);
                                                        focus_rect = Some(render_focus_chip(ui, is_selected, accent_color));
                                                    }
                                                });
                                            });
                                        }).response;

                                        // Chip Focus tertutup respons baris (didaftarkan belakangan),
                                        // jadi klik dibedakan lewat posisi pointer.
                                        let row_click = row_resp.interact(egui::Sense::click());
                                        if row_click.clicked() {
                                            let on_focus = focus_rect.is_some_and(|r| {
                                                row_click.interact_pointer_pos().is_some_and(|p| r.contains(p))
                                            });
                                            tabular.quick_open_state.selected_index = filtered_idx;
                                            item_to_execute = Some((item.clone(), on_focus));
                                            break;
                                        }
                                    }
                                }
                            });

                        if let Some((item, focus)) = item_to_execute {
                            run_item(tabular, &item, focus);
                        }

                        // ─── FOOTER BAR ───────────────────────────────────────────
                        let footer_y = ui.cursor().min.y;
                        ui.painter().hline(
                            modal_x..=(modal_x + modal_width),
                            footer_y,
                            egui::Stroke::new(1.0, border_color),
                        );

                        egui::Frame::new()
                            .fill(if is_dark { egui::Color32::from_rgb(18, 20, 28) } else { egui::Color32::from_rgb(245, 247, 251) })
                            .corner_radius(egui::CornerRadius { nw: 0, ne: 0, sw: 14, se: 14 })
                            .inner_margin(egui::Margin::symmetric(16, 9))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new("Tabular Quick Open")
                                            .size(11.5)
                                            .strong()
                                            .color(accent_color),
                                    );

                                    // Petunjuk tombol keyboard tidak muat dan tidak berguna di ponsel.
                                    if modal_width < 500.0 {
                                        return;
                                    }
                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        window_egui::style::render_shortcut_badge(ui, "Esc");
                                        ui.label(egui::RichText::new("Close").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(8.0);

                                        window_egui::style::render_shortcut_badge(ui, "⇧↵");
                                        ui.label(egui::RichText::new("Focus Diagram").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(8.0);

                                        window_egui::style::render_shortcut_badge(ui, "Tab");
                                        ui.label(egui::RichText::new("Filter").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(8.0);

                                        window_egui::style::render_shortcut_badge(ui, "↵");
                                        ui.label(egui::RichText::new("Open / Execute").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                        ui.add_space(8.0);

                                        window_egui::style::render_shortcut_badge(ui, "↑↓");
                                        ui.label(egui::RichText::new("Navigate").size(11.0).color(ui.visuals().text_color().linear_multiply(0.6)));
                                    });
                                });
                            });
                    });
                });
        });
}

/// Chip "Focus" pada baris tabel: membuka tabel + relasinya sebagai diagram.
/// Mengembalikan rect chip untuk membedakan klik chip dari klik baris.
fn render_focus_chip(ui: &mut egui::Ui, is_selected: bool, accent: egui::Color32) -> egui::Rect {
    let fg = if is_selected {
        accent
    } else {
        ui.visuals().text_color().linear_multiply(0.75)
    };
    let resp = egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, fg.linear_multiply(0.5)))
        .corner_radius(egui::CornerRadius::same(5u8))
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(format!("{} Focus", egui_icons::icons::ICON_HUB.codepoint))
                    .size(11.0)
                    .color(fg),
            );
        })
        .response;
    resp.on_hover_text("Open this table and all related tables as a diagram (⇧↵)")
        .rect
}

/// Aksi keymap untuk judul command Quick Open (jika punya shortcut).
fn command_shortcut_action(title: &str) -> Option<crate::keymap::Action> {
    use crate::keymap::Action;
    Some(match title {
        "Query: Run" => Action::RunQuery,
        "Query: Format SQL" => Action::FormatSql,
        "Query: Explain" => Action::ExplainQuery,
        "Query: Stop Fetching" => Action::StopQuery,
        "Query: New Tab" => Action::NewTab,
        "Query: Close Tab" => Action::CloseTab,
        "Tabs: Reopen Closed Tab" => Action::ReopenClosedTab,
        "Tabs: Next Tab" => Action::NextTab,
        "Tabs: Previous Tab" => Action::PrevTab,
        "Query: Save Tab" => Action::SaveTab,
        "Query: Open SQL File..." => Action::OpenFile,
        "Editor: Go to Definition" => Action::GoToDefinition,
        "Editor: Rename Symbol" => Action::RenameSymbol,
        "Editor: Next Problem" => Action::NextProblem,
        "Editor: Previous Problem" => Action::PrevProblem,
        "Editor: Quick Fix" => Action::QuickFix,
        "Editor: Show Hover Info" => Action::ShowHover,
        "Editor: Toggle Fold" => Action::ToggleFold,
        "Editor: Fold All" => Action::FoldAll,
        "Editor: Unfold All" => Action::UnfoldAll,
        "Editor: Toggle Bookmark" => Action::ToggleBookmark,
        "Editor: Next Bookmark" => Action::NextBookmark,
        "Editor: Previous Bookmark" => Action::PrevBookmark,
        "Editor: Toggle Find & Replace" => Action::FindReplace,
        "Transaction: Begin / Toggle" => Action::ToggleTransactionMode,
        "View: Refresh" => Action::Refresh,
        "Preferences: Settings" => Action::OpenSettings,
        "Help: Keyboard Shortcuts" => Action::ShowShortcuts,
        _ => return None,
    })
}

#[cfg(test)]
// Test lebih mudah dibaca dengan pola Default lalu set field satu per satu.
#[allow(clippy::field_reassign_with_default)]
mod tests {
    use super::*;

    #[test]
    fn setting_items_cover_index() {
        let items = setting_items();
        let visible = crate::window_egui::PrefTab::visible();
        let expected = crate::window_egui::settings_index::SETTINGS
            .iter()
            .filter(|s| visible.contains(&s.tab))
            .count();
        assert_eq!(items.len(), expected);
        assert!(items.iter().all(|i| i.id.starts_with("setting:")));
        assert!(items.iter().all(|i| i.kind == QuickOpenKind::Setting));
        // Kata kunci ikut dicari.
        assert!(
            items
                .iter()
                .any(|i| i.title == "Interface scale" && i.title_lower.contains("zoom"))
        );
    }

    #[test]
    fn prefix_filters_settings() {
        assert_eq!(
            parse_query_prefix("set: scale"),
            (Some(QuickOpenKind::Setting), "scale")
        );
        assert_eq!(
            parse_query_prefix("@settings theme"),
            (Some(QuickOpenKind::Setting), "theme")
        );
    }

    #[test]
    fn test_parse_query_prefix() {
        assert_eq!(
            parse_query_prefix("t:users"),
            (Some(QuickOpenKind::Table), "users")
        );
        assert_eq!(
            parse_query_prefix("@table orders"),
            (Some(QuickOpenKind::Table), "orders")
        );
        assert_eq!(
            parse_query_prefix("v:active_users"),
            (Some(QuickOpenKind::View), "active_users")
        );
        assert_eq!(
            parse_query_prefix("p:get_balance"),
            (Some(QuickOpenKind::Procedure), "get_balance")
        );
        assert_eq!(
            parse_query_prefix("q:monthly_report"),
            (Some(QuickOpenKind::SavedQuery), "monthly_report")
        );
        assert_eq!(
            parse_query_prefix("/monthly_report"),
            (Some(QuickOpenKind::SavedQuery), "monthly_report")
        );
        assert_eq!(
            parse_query_prefix("h:select *"),
            (Some(QuickOpenKind::History), "select *")
        );
        assert_eq!(
            parse_query_prefix("?select *"),
            (Some(QuickOpenKind::History), "select *")
        );
        assert_eq!(
            parse_query_prefix("c:prod_db"),
            (Some(QuickOpenKind::Connection), "prod_db")
        );
        assert_eq!(
            parse_query_prefix("#prod_db"),
            (Some(QuickOpenKind::Connection), "prod_db")
        );
        assert_eq!(
            parse_query_prefix(">format"),
            (Some(QuickOpenKind::Command), "format")
        );
        assert_eq!(
            parse_query_prefix("a:login"),
            (Some(QuickOpenKind::HttpRequest), "login")
        );
        assert_eq!(
            parse_query_prefix("@api users"),
            (Some(QuickOpenKind::HttpRequest), "users")
        );
        assert_eq!(
            parse_query_prefix("d:orders"),
            (Some(QuickOpenKind::Diagram), "orders")
        );
        assert_eq!(
            parse_query_prefix("test: login"),
            (Some(QuickOpenKind::TestSuite), "login")
        );
        assert_eq!(
            parse_query_prefix("git:shop"),
            (Some(QuickOpenKind::GitRepo), "shop")
        );
        assert_eq!(
            parse_query_prefix("cmp:orders"),
            (Some(QuickOpenKind::Comparison), "orders")
        );
        assert_eq!(
            parse_query_prefix("@diagram shop"),
            (Some(QuickOpenKind::Diagram), "shop")
        );
        assert_eq!(parse_query_prefix("users"), (None, "users"));
    }

    fn saved(id: &str, name: &str, url: &str) -> crate::http_collection::SavedRequest {
        crate::http_collection::SavedRequest {
            id: id.to_string(),
            name: name.to_string(),
            url: url.to_string(),
            ..Default::default()
        }
    }

    fn workspaces_fixture() -> Vec<crate::http_collection::HttpWorkspace> {
        use crate::http_collection::{HttpFolder, HttpWorkspace};
        vec![HttpWorkspace {
            id: "ws".to_string(),
            name: "Shop".to_string(),
            requests: vec![saved("r1", "Health", "https://api.test/health")],
            folders: vec![HttpFolder {
                id: "f1".to_string(),
                name: "Auth".to_string(),
                requests: vec![saved("r2", "Login", "https://api.test/login")],
                children: vec![HttpFolder {
                    id: "f2".to_string(),
                    name: "Admin".to_string(),
                    requests: vec![saved("r3", "", "https://api.test/admin/users")],
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }]
    }

    #[test]
    fn collect_http_items_walks_nested_folders() {
        let items = collect_http_items(&workspaces_fixture());
        let ids: Vec<_> = items
            .iter()
            .filter_map(|i| i.request_id.as_deref())
            .collect();
        assert_eq!(ids, ["r1", "r2", "r3"]);
        assert!(items.iter().all(|i| i.kind == QuickOpenKind::HttpRequest));
        assert_eq!(
            items[1].subtitle,
            "GET • Shop / Auth • https://api.test/login"
        );
        // Request tanpa nama memakai path endpoint sebagai judul.
        assert_eq!(items[2].title, "/admin/users");
        assert!(items[2].subtitle.contains("Shop / Auth / Admin"));
    }

    #[test]
    fn find_saved_request_searches_nested_folders() {
        let ws = workspaces_fixture();
        assert_eq!(
            find_saved_request(&ws, "r3").map(|r| r.id.as_str()),
            Some("r3")
        );
        assert_eq!(
            find_saved_request(&ws, "r1").map(|r| r.id.as_str()),
            Some("r1")
        );
        assert!(find_saved_request(&ws, "nope").is_none());
    }

    #[test]
    fn diagram_filter_includes_tables_for_focus() {
        let mut state = QuickOpenState::default();
        state.items = vec![
            diagram_item(1, "Local", "shop"),
            QuickOpenItem::new(
                "t".to_string(),
                "orders".to_string(),
                "Table".to_string(),
                QuickOpenKind::Table,
                Some(1),
                None,
                Some("shop".to_string()),
                Some("orders".to_string()),
                None,
                None,
                None,
            ),
            QuickOpenItem::new(
                "v".to_string(),
                "order_view".to_string(),
                "View".to_string(),
                QuickOpenKind::View,
                Some(1),
                None,
                None,
                None,
                None,
                None,
                None,
            ),
        ];
        state.set_category(Some(QuickOpenKind::Diagram));
        let kinds: Vec<_> = state
            .filtered_items
            .iter()
            .map(|(i, _)| state.items[*i].kind)
            .collect();
        assert_eq!(kinds.len(), 2);
        assert!(kinds.contains(&QuickOpenKind::Diagram));
        assert!(kinds.contains(&QuickOpenKind::Table));
        assert!(diagram_filter_active(&state));
        assert!(state.items[1].supports_focus());
        assert!(!state.items[0].supports_focus());

        state.set_category(None);
        state.query = "d:orders".to_string();
        assert!(diagram_filter_active(&state));
    }

    #[test]
    fn test_fuzzy_scoring() {
        let item = QuickOpenItem::new(
            "tbl_1".to_string(),
            "customer_orders".to_string(),
            "Table • ecommerce • Postgres".to_string(),
            QuickOpenKind::Table,
            Some(1),
            Some("Postgres".to_string()),
            Some("ecommerce".to_string()),
            Some("customer_orders".to_string()),
            None,
            None,
            None,
        );

        // Exact match
        let exact_score = score_fuzzy_match_fast("customer_orders", &item);
        assert!(exact_score.is_some());
        assert!(exact_score.unwrap() >= 10000);

        // Prefix match
        let prefix_score = score_fuzzy_match_fast("cust", &item);
        assert!(prefix_score.is_some());
        assert!(prefix_score.unwrap() >= 4000);

        // Word boundary / substring match
        let word_score = score_fuzzy_match_fast("orders", &item);
        assert!(word_score.is_some());
        assert!(word_score.unwrap() >= 3000);

        // Subsequence match (CamelCase / acronym)
        let sub_score = score_fuzzy_match_fast("cord", &item);
        assert!(sub_score.is_some());

        // Non-matching
        let no_score = score_fuzzy_match_fast("xyz999", &item);
        assert!(no_score.is_none());
    }

    #[test]
    fn test_quick_open_state_navigation_and_filtering() {
        let mut state = QuickOpenState::default();
        state.items = vec![
            QuickOpenItem::new(
                "1".to_string(),
                "users".to_string(),
                "Table".to_string(),
                QuickOpenKind::Table,
                Some(1),
                None,
                None,
                Some("users".to_string()),
                None,
                None,
                None,
            ),
            QuickOpenItem::new(
                "2".to_string(),
                "orders".to_string(),
                "Table".to_string(),
                QuickOpenKind::Table,
                Some(1),
                None,
                None,
                Some("orders".to_string()),
                None,
                None,
                None,
            ),
            QuickOpenItem::new(
                "3".to_string(),
                "user_view".to_string(),
                "View".to_string(),
                QuickOpenKind::View,
                Some(1),
                None,
                None,
                Some("user_view".to_string()),
                None,
                None,
                None,
            ),
        ];

        state.refilter();
        assert_eq!(state.filtered_items.len(), 3);

        // Query filter
        state.query = "user".to_string();
        state.refilter();
        assert_eq!(state.filtered_items.len(), 2);
        assert_eq!(state.selected_index, 0);

        // Navigation
        state.navigate(1);
        assert_eq!(state.selected_index, 1);
        state.navigate(1);
        assert_eq!(state.selected_index, 0); // circular wrapping
        state.navigate(-1);
        assert_eq!(state.selected_index, 1);

        // Category filter
        state.set_category(Some(QuickOpenKind::View));
        assert_eq!(state.filtered_items.len(), 1);
        assert_eq!(state.items[state.filtered_items[0].0].title, "user_view");
    }

    fn semantic_item(title: &str, kind: QuickOpenKind, sql: Option<&str>) -> QuickOpenItem {
        QuickOpenItem::new(
            title.to_string(),
            title.to_string(),
            String::new(),
            kind,
            Some(1),
            None,
            Some("db".to_string()),
            (kind == QuickOpenKind::Table).then(|| title.to_string()),
            None,
            sql.map(str::to_string),
            None,
        )
    }

    #[test]
    fn merge_semantic_hits_adds_hits_and_keeps_selection() {
        let mut state = QuickOpenState::default();
        state.items = vec![
            semantic_item("orders", QuickOpenKind::Table, None),
            semantic_item("customers", QuickOpenKind::Table, None),
            semantic_item("h1", QuickOpenKind::History, Some("SELECT 1")),
        ];
        // Hasil fuzzy: hanya "orders" (skor rendah), dan sedang dipilih.
        state.filtered_items = vec![(0, 50)];
        state.selected_index = 0;

        merge_semantic_hits(
            &mut state,
            SemanticHits {
                seq: 0,
                history: vec![("SELECT 1".to_string(), 0.5)],
                tables: vec![
                    (1, "db".to_string(), "customers".to_string(), 0.0),
                    (1, "db".to_string(), "missing".to_string(), 0.0),
                ],
            },
        );

        let order: Vec<usize> = state.filtered_items.iter().map(|&(i, _)| i).collect();
        assert_eq!(order, vec![1, 2, 0]);
        // Belum dinavigasi: pilihan tetap di hasil teratas.
        assert_eq!(state.selected_index, 0);

        // Sudah dinavigasi ke item lain: item itu tetap terpilih setelah hit
        // baru masuk dan daftar diurutkan ulang.
        state.filtered_items = vec![(2, 60), (0, 50)];
        state.selected_index = 1;
        merge_semantic_hits(
            &mut state,
            SemanticHits {
                seq: 0,
                history: Vec::new(),
                tables: vec![(1, "db".to_string(), "customers".to_string(), 0.0)],
            },
        );
        let order: Vec<usize> = state.filtered_items.iter().map(|&(i, _)| i).collect();
        assert_eq!(order, vec![1, 2, 0]);
        assert_eq!(state.filtered_items[state.selected_index].0, 0);
    }

    #[test]
    fn refilter_and_close_invalidate_pending_semantic_search() {
        let mut state = QuickOpenState::default();
        state.semantic.due = Some(std::time::Instant::now());
        let seq = state.semantic.seq;
        state.refilter();
        assert_ne!(state.semantic.seq, seq);
        assert!(state.semantic.due.is_none());
        let seq = state.semantic.seq;
        state.close();
        assert_ne!(state.semantic.seq, seq);
    }

    /// Comparison/repo yang dibuat atau diganti nama setelah Quick Open pertama
    /// kali dibuka harus ikut terbaru saat dibuka lagi.
    #[test]
    fn tool_items_refresh_on_reopen() {
        use crate::data_transfer::multi_compare_saved::SavedMultiCompare;
        let mut t = crate::window_egui::Tabular::new();
        t.git.repos.clear();
        t.git.repos_loaded = true;
        t.multi_compare.saved_loaded = true;
        let mut old = SavedMultiCompare {
            id: 9,
            ..Default::default()
        };
        old.spec.name = "Old name".into();
        t.quick_open_state.items = comparison_items(&[old.clone()]);
        old.spec.name = "Orders vs ledger".into();
        t.multi_compare.saved = vec![old];
        refresh_tool_items(&mut t);
        let titles: Vec<_> = t
            .quick_open_state
            .items
            .iter()
            .filter(|i| i.kind == QuickOpenKind::Comparison)
            .map(|i| i.title.clone())
            .collect();
        assert_eq!(titles, vec!["Orders vs ledger".to_string()]);
    }

    #[test]
    fn suite_items_are_searchable_by_name() {
        let suites = vec![
            crate::http_tests::HttpTestSuite {
                id: "s1".into(),
                name: "Checkout Flow".into(),
                ..Default::default()
            },
            crate::http_tests::HttpTestSuite {
                id: "s2".into(),
                name: "Login".into(),
                ..Default::default()
            },
        ];
        let items = suite_items(&suites);
        assert_eq!(items.len(), 2);
        assert!(items.iter().all(|i| i.kind == QuickOpenKind::TestSuite));
        assert_eq!(items[0].id, "suite:s1");
        assert!(items[0].title_lower.contains("checkout flow"));
    }
}
