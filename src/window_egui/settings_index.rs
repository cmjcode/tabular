//! Indeks pencarian Preferences: setiap judul section dan label baris di
//! halaman Preferences, supaya pengguna bisa mencari lalu melompat ke barisnya.
//!
//! Tes `settings_index_covers_every_pref_label` memindai sumber halaman
//! Preferences; label baru yang belum masuk indeks membuat tes gagal.

use eframe::egui;

use super::{PrefTab, Tabular};

pub(crate) struct SettingEntry {
    pub tab: PrefTab,
    /// Judul section persis seperti di `section(ui, "...")`.
    pub section: &'static str,
    /// Label baris persis; "" = seluruh section.
    pub label: &'static str,
    /// Sinonim, Inggris, dipisah spasi.
    pub keywords: &'static str,
}

const fn e(
    tab: PrefTab,
    section: &'static str,
    label: &'static str,
    keywords: &'static str,
) -> SettingEntry {
    SettingEntry {
        tab,
        section,
        label,
        keywords,
    }
}

pub(crate) const SETTINGS: &[SettingEntry] = &[
    // Label yang dibangun saat runtime atau lewat helper lain (tidak terlihat
    // oleh pemindai literal di tes cakupan).
    e(
        PrefTab::AiAssistant,
        "Endpoint",
        "Base URL",
        "api server url proxy",
    ),
    e(
        PrefTab::AiAssistant,
        "Endpoint",
        "Server URL (required)",
        "api custom server url",
    ),
    e(
        PrefTab::Git,
        "Merge Review access",
        "GitHub token",
        "pat personal access token",
    ),
    e(
        PrefTab::Git,
        "Merge Review access",
        "GitLab token",
        "pat personal access token",
    ),
    e(
        PrefTab::AiAssistant,
        "Inline Suggestions",
        "",
        "ghost text completion copilot",
    ),
    e(
        PrefTab::AiAssistant,
        "Inline Suggestions",
        "Inline AI suggestions",
        "ghost text completion copilot",
    ),
    e(
        PrefTab::Sync,
        "End-to-End Encryption",
        "Offer Touch ID to unlock the vault",
        "biometric fingerprint",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Update check",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Update download",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Cloud Sync & Teams",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "AI Assistant (API)",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Map tiles",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Dependency vulnerability lookup",
        "network osv security audit",
    ),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "Handoff",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "Database connections",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "HTTP Client",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "Git client",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "CI status refresh of the open merge request",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "External CLI agents",
        "network",
    ),
    e(
        PrefTab::Privacy,
        "Always initiated by you",
        "Links you open",
        "network",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Theme",
        "",
        "dark light color colour mode appearance",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Theme",
        "Match system appearance",
        "dark mode light mode auto os follow",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Theme",
        "Liquid Glass",
        "glass translucent transparency blur vibrancy frosted rounded",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Custom theme",
        "",
        "custom theme json colors colours nord palette accent background user",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Activity bar",
        "",
        "activity bar rail hide show icons tools sidebar simplify declutter",
    ),
    e(PrefTab::ApplicationTheme, "Interface", "", ""),
    e(
        PrefTab::ApplicationTheme,
        "Interface",
        "Interface mode",
        "touch tablet desktop density",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Interface",
        "Interface scale",
        "zoom size bigger smaller larger",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Interface",
        "Auto-hide menu bar",
        "hide menubar",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Interface",
        "Show key row above keyboard",
        "ipad touch tab esc arrows symbols on-screen keyboard",
    ),
    e(
        PrefTab::ApplicationTheme,
        "Interface",
        "Show Welcome on startup",
        "start page home getting started",
    ),
    e(PrefTab::ApplicationTheme, "Language", "", ""),
    e(
        PrefTab::ApplicationTheme,
        "Language",
        "Interface language",
        "translation locale",
    ),
    e(
        PrefTab::EditorTheme,
        "Syntax Theme",
        "",
        "editor colors highlighting",
    ),
    e(
        PrefTab::EditorTheme,
        "Syntax Theme",
        "Follow application theme",
        "",
    ),
    e(
        PrefTab::Labs,
        "Experimental features",
        "",
        "labs beta preview experimental",
    ),
    e(
        PrefTab::Labs,
        "Experimental features",
        "Vim keybindings",
        "vim vi modal labs",
    ),
    e(
        PrefTab::Labs,
        "Experimental features",
        "Inline AI completions",
        "ghost text copilot labs",
    ),
    e(
        PrefTab::Labs,
        "Experimental features",
        "Performance overlay",
        "fps frame time budget perf labs",
    ),
    e(PrefTab::EditorTheme, "Text", "", ""),
    e(PrefTab::EditorTheme, "Text", "Font", "typeface monospace"),
    e(PrefTab::EditorTheme, "Text", "Font size", "text size zoom"),
    e(PrefTab::EditorTheme, "Text", "Line numbers", "gutter"),
    e(PrefTab::EditorTheme, "Text", "Word wrap", "wrap lines"),
    e(
        PrefTab::EditorTheme,
        "Text",
        "Vim mode",
        "vim vi modal normal insert hjkl keybindings neovim",
    ),
    e(PrefTab::EditorTheme, "Error checking", "", ""),
    e(
        PrefTab::EditorTheme,
        "Error checking",
        "Check queries while typing",
        "diagnostics lint squiggles errors",
    ),
    e(
        PrefTab::EditorTheme,
        "Error checking",
        "Confirm with the server",
        "",
    ),
    e(
        PrefTab::EditorTheme,
        "Error checking",
        "Suggest style and performance improvements",
        "",
    ),
    e(PrefTab::EditorTheme, "Error checking", "Hidden rules", ""),
    e(PrefTab::Performance, "Data Loading", "", ""),
    e(
        PrefTab::Performance,
        "Data Loading",
        "Server-side pagination",
        "",
    ),
    e(
        PrefTab::Performance,
        "Data Loading",
        "Max rows per result",
        "limit rows page size",
    ),
    e(PrefTab::Performance, "Query Execution", "", ""),
    e(
        PrefTab::Performance,
        "Query Execution",
        "Query timeout",
        "seconds cancel",
    ),
    e(
        PrefTab::Performance,
        "Query Execution",
        "Notify when long queries finish",
        "",
    ),
    e(
        PrefTab::Performance,
        "Query Execution",
        "Notification threshold",
        "",
    ),
    e(PrefTab::Performance, "Redis Browser", "", ""),
    e(
        PrefTab::Performance,
        "Redis Browser",
        "Auto-refresh interval",
        "",
    ),
    e(PrefTab::Performance, "Session & Diagnostics", "", ""),
    e(
        PrefTab::Performance,
        "Session & Diagnostics",
        "Restore session on startup",
        "reopen tabs",
    ),
    e(
        PrefTab::Performance,
        "Session & Diagnostics",
        "Show system databases and schemas",
        "",
    ),
    e(
        PrefTab::Performance,
        "Session & Diagnostics",
        "Debug logging",
        "log verbose",
    ),
    e(
        PrefTab::DataDirectory,
        "Storage Location",
        "",
        "data directory folder path",
    ),
    e(
        PrefTab::DataDirectory,
        "Storage Location",
        "Current location",
        "",
    ),
    e(
        PrefTab::DataDirectory,
        "Storage Location",
        "New location",
        "",
    ),
    e(
        PrefTab::DataDirectory,
        "Export and Import App Data",
        "",
        "backup restore migrate",
    ),
    e(PrefTab::Update, "Software Update", "", ""),
    e(PrefTab::Update, "Software Update", "Installed version", ""),
    e(
        PrefTab::Update,
        "Software Update",
        "Check automatically",
        "update",
    ),
    e(PrefTab::Update, "Software Update", "Check now", ""),
    e(PrefTab::Update, "Download", "", ""),
    e(
        PrefTab::Update,
        "Download",
        "Download updates in the background",
        "",
    ),
    e(PrefTab::Update, "Download", "Install when quitting", ""),
    e(PrefTab::Update, "Download", "Skip This Version", ""),
    e(PrefTab::AiAssistant, "API Provider", "", ""),
    e(
        PrefTab::AiAssistant,
        "API Provider",
        "Provider",
        "openai anthropic gemini ollama llm",
    ),
    e(PrefTab::AiAssistant, "Credentials", "", ""),
    e(
        PrefTab::AiAssistant,
        "Credentials",
        "API key",
        "token secret openai anthropic gemini",
    ),
    e(PrefTab::AiAssistant, "Model", "", "llm gpt claude"),
    e(PrefTab::AiAssistant, "Model", "Model", "llm gpt claude"),
    e(PrefTab::AiAssistant, "Endpoint", "", ""),
    e(
        PrefTab::Privacy,
        "Outbound connections",
        "",
        "network telemetry",
    ),
    e(PrefTab::Privacy, "Always initiated by you", "", ""),
    e(PrefTab::Privacy, "Recent activity (this session)", "", ""),
    e(PrefTab::Git, "Merge Review access", "", ""),
    e(
        PrefTab::Git,
        "Merge Review access",
        "GitLab URL",
        "self-hosted",
    ),
    e(PrefTab::Git, "AI review", "", ""),
    e(PrefTab::Git, "AI review", "Review language", ""),
    e(PrefTab::Git, "AI review", "Backend for merge reviews", ""),
    e(
        PrefTab::Git,
        "AI review",
        "Fetch the request into the local clone to check conflicts",
        "",
    ),
    e(
        PrefTab::Git,
        "AI review",
        "Let CLI agents read the request's code (temporary checkout)",
        "",
    ),
    e(PrefTab::Git, "Merge requests", "", ""),
    e(PrefTab::Git, "Merge requests", "Auto refresh", ""),
    e(
        PrefTab::Git,
        "Merge requests",
        "Only show requests for repositories listed in Tabular",
        "",
    ),
    e(
        PrefTab::Git,
        "Merge requests",
        "Include merged and closed",
        "",
    ),
    e(PrefTab::Git, "Repository", "", ""),
    e(PrefTab::Git, "Repository", "Pull with rebase", "merge"),
    e(PrefTab::Git, "Repository", "Prune on fetch", ""),
    e(PrefTab::Git, "Repository", "Prune tags on fetch", ""),
    e(
        PrefTab::Git,
        "Repository",
        "Ask for credentials in Tabular",
        "password passphrase sign in askpass",
    ),
    e(PrefTab::Git, "Diffs", "", ""),
    e(
        PrefTab::Git,
        "Diffs",
        "Syntax highlighting in diffs",
        "colour",
    ),
    e(
        PrefTab::Git,
        "Diffs",
        "Highlight changed words",
        "word diff",
    ),
    e(PrefTab::Git, "Repository setup", "", ""),
    e(
        PrefTab::Git,
        "Repository setup",
        "Check for changes every",
        "",
    ),
    e(
        PrefTab::Git,
        "Repository setup",
        "Review before applying",
        "",
    ),
    e(
        PrefTab::Git,
        "Repository setup",
        "Open diagrams after setup",
        "",
    ),
    e(
        PrefTab::Git,
        "Repository setup",
        "Document endpoints with AI",
        "",
    ),
    e(PrefTab::Git, "Git Graph", "", ""),
    e(PrefTab::Git, "Git Graph", "Commit ordering", ""),
    e(PrefTab::Git, "Git Graph", "Graph style", ""),
    e(PrefTab::Git, "Git Graph", "Date format", ""),
    e(PrefTab::Git, "Git Graph", "Author avatars", ""),
    e(PrefTab::Git, "Git Graph", "Commits per page", ""),
    e(PrefTab::Git, "Git Graph", "Issue link URL", ""),
    e(PrefTab::Git, "Git Graph", "Issue pattern", ""),
    e(
        PrefTab::CommandLine,
        "Shell Command",
        "",
        "terminal cli path",
    ),
    e(PrefTab::CommandLine, "Shell Command", "Status", ""),
    e(PrefTab::CommandLine, "Shell Command", "Links to", ""),
    e(
        PrefTab::CommandLine,
        "Shell Command",
        "Install location",
        "",
    ),
    e(PrefTab::CommandLine, "Usage", "", ""),
    e(PrefTab::AiAssistant, "Memory (Engram)", "", ""),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Use Engram",
        "memory",
    ),
    e(PrefTab::AiAssistant, "Memory (Engram)", "Memory of", ""),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Engram URL",
        "memory server",
    ),
    e(PrefTab::AiAssistant, "Memory (Engram)", "Token", ""),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Use memories in AI chat",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Record AI conversations",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Record schema and data changes",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Memory (Engram)",
        "Record other activity",
        "",
    ),
    e(PrefTab::AiAssistant, "CLI Agents", "", ""),
    e(PrefTab::AiAssistant, "Database Access", "", ""),
    e(PrefTab::AiAssistant, "Connection Test", "", ""),
    e(
        PrefTab::AiAssistant,
        "CLI Agents",
        "Model",
        "llm gpt claude",
    ),
    e(PrefTab::AiAssistant, "CLI Agents", "Reasoning effort", ""),
    e(PrefTab::AiAssistant, "CLI Agents", "Live edit", ""),
    e(PrefTab::AiAssistant, "Default Target", "", ""),
    e(PrefTab::AiAssistant, "Default Target", "Default agent", ""),
    e(
        PrefTab::AiAssistant,
        "Context sent with each question",
        "",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Context sent with each question",
        "API endpoints and business processes",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Context sent with each question",
        "Code and git history",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Context sent with each question",
        "Similar past queries",
        "",
    ),
    e(PrefTab::AiAssistant, "Memory (Obsidian vault)", "", "notes"),
    e(
        PrefTab::AiAssistant,
        "Memory (Obsidian vault)",
        "Vault folder",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Memory (Obsidian vault)",
        "Use notes as AI memory",
        "",
    ),
    e(
        PrefTab::AiAssistant,
        "Memory (Obsidian vault)",
        "Allow AI to save notes",
        "",
    ),
    e(PrefTab::AiAssistant, "MCP Servers", "", "tools agents"),
    e(PrefTab::Sync, "Account", "", "login sign in"),
    e(PrefTab::Sync, "Server", "", ""),
    e(PrefTab::Sync, "Server", "Sync server URL", ""),
    e(PrefTab::Sync, "Server", "Status", ""),
    e(PrefTab::Sync, "Manual Sync", "", ""),
    e(PrefTab::Sync, "End-to-End Encryption", "", ""),
    e(PrefTab::HttpClient, "Requests", "", "http timeout redirect"),
    e(
        PrefTab::HttpClient,
        "Requests",
        "Timeout (seconds)",
        "http request time limit",
    ),
    e(
        PrefTab::HttpClient,
        "Requests",
        "Connect timeout (seconds)",
        "http connection",
    ),
    e(
        PrefTab::HttpClient,
        "Requests",
        "Follow redirects",
        "http 301 302 location",
    ),
    e(
        PrefTab::HttpClient,
        "Requests",
        "Maximum redirects",
        "http redirect limit",
    ),
    e(PrefTab::HttpClient, "Proxy", "", "http proxy corporate"),
    e(PrefTab::HttpClient, "Proxy", "Use a proxy", "http proxy"),
    e(
        PrefTab::HttpClient,
        "Proxy",
        "Proxy URL",
        "http proxy address",
    ),
    e(PrefTab::HttpClient, "Proxy", "Username", "http proxy login"),
    e(
        PrefTab::HttpClient,
        "Proxy",
        "Password",
        "http proxy login secret",
    ),
    e(
        PrefTab::HttpClient,
        "Proxy",
        "Bypass proxy for",
        "no_proxy http",
    ),
    e(PrefTab::HttpClient, "Hosts", "", "tls certificate ssl mtls"),
    e(PrefTab::HttpClient, "Cookies", "", "http cookie jar"),
    e(
        PrefTab::HttpClient,
        "Cookies",
        "Keep cookies after restart",
        "http cookie persist",
    ),
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingTarget {
    pub tab: PrefTab,
    pub section: &'static str,
    pub label: &'static str,
    pub since: std::time::Instant,
}

/// Lama sorotan hasil pencarian.
pub(crate) const HIGHLIGHT_SECS: f32 = 1.5;
const MAX_RESULTS: usize = 50;

fn target_id() -> egui::Id {
    egui::Id::new("settings_search_target")
}
fn scrolled_id() -> egui::Id {
    egui::Id::new("settings_search_scrolled")
}
fn current_section_id() -> egui::Id {
    egui::Id::new("settings_current_section")
}

/// Semua kata kueri harus cocok (tanpa beda huruf besar) di label, section,
/// label tab, atau keywords. Urutan: awalan label, label memuat, section,
/// keywords; lalu urutan `SETTINGS`. Maks 50.
pub(crate) fn search(query: &str) -> Vec<&'static SettingEntry> {
    search_in(query, &PrefTab::visible())
}

/// Seperti `search`, hanya untuk tab yang tampil di platform ini (`visible`).
pub(crate) fn search_in(query: &str, visible: &[PrefTab]) -> Vec<&'static SettingEntry> {
    let q = query.trim().to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    if terms.is_empty() {
        return Vec::new();
    }
    let mut hits: Vec<(u8, &'static SettingEntry)> = SETTINGS
        .iter()
        .filter(|s| visible.contains(&s.tab))
        .filter_map(|s| {
            let label = s.label.to_lowercase();
            let section = s.section.to_lowercase();
            let hay = format!(
                "{label} {section} {} {}",
                s.tab.label().to_lowercase(),
                s.keywords.to_lowercase()
            );
            if !terms.iter().all(|t| hay.contains(t)) {
                return None;
            }
            let rank = if !label.is_empty() && label.starts_with(&q) {
                0
            } else if !label.is_empty() && label.contains(&q) {
                1
            } else if section.contains(&q) {
                2
            } else {
                3
            };
            Some((rank, s))
        })
        .collect();
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().take(MAX_RESULTS).map(|(_, s)| s).collect()
}

/// Pindah ke tab entri dan tandai barisnya untuk di-scroll dan disorot.
pub(crate) fn open_settings_at(t: &mut Tabular, entry: &SettingEntry) {
    t.show_settings_window = true;
    t.settings_active_pref_tab = entry.tab;
    t.settings_search_target = Some(SettingTarget {
        tab: entry.tab,
        section: entry.section,
        label: entry.label,
        since: std::time::Instant::now(),
    });
    t.settings_search.clear();
}

/// Dipanggil tiap frame oleh dialog Preferences: salin target ke data egui
/// (helper `section`/`row` tidak menerima `&Tabular`) dan hapus bila kedaluwarsa.
pub(crate) fn publish_target(ctx: &egui::Context, target: &mut Option<SettingTarget>) {
    if target
        .as_ref()
        .is_some_and(|t| t.since.elapsed().as_secs_f32() > HIGHLIGHT_SECS)
    {
        *target = None;
    }
    let changed =
        ctx.data(|d| d.get_temp::<Option<SettingTarget>>(target_id())) != Some(target.clone());
    ctx.data_mut(|d| {
        if changed {
            d.insert_temp(scrolled_id(), false);
        }
        d.insert_temp(target_id(), target.clone());
    });
}

/// `section` mencatat judulnya selama isinya digambar, supaya `row` tahu
/// baris itu milik section mana (label seperti "Model" muncul di beberapa section).
pub(crate) fn set_current_section(ctx: &egui::Context, title: Option<&str>) {
    ctx.data_mut(|d| {
        if let Some(t) = title {
            d.insert_temp(current_section_id(), t.to_string());
        } else {
            d.remove::<String>(current_section_id());
        }
    });
}

fn same_text(shown: &str, english: &'static str) -> bool {
    shown == english || shown == crate::i18n::tr(english)
}

/// Dipanggil `section`/`row`: `Some(..)` bila judul/label ini target pencarian
/// yang masih aktif (≤ 1.5 s); isinya `true` bila harus di-scroll (sekali).
pub(crate) fn highlight_for(ctx: &egui::Context, section: &str, label: &str) -> Option<bool> {
    let target = ctx.data(|d| d.get_temp::<Option<SettingTarget>>(target_id()))??;
    if target.since.elapsed().as_secs_f32() > HIGHLIGHT_SECS {
        return None;
    }
    let hit = if label.is_empty() {
        target.label.is_empty() && same_text(section, target.section)
    } else {
        same_text(label, target.label) && same_text(section, target.section)
    };
    if !hit {
        return None;
    }
    let scrolled = ctx
        .data(|d| d.get_temp::<bool>(scrolled_id()))
        .unwrap_or(false);
    if !scrolled {
        ctx.data_mut(|d| d.insert_temp(scrolled_id(), true));
    }
    Some(!scrolled)
}

/// Section yang sedang digambar (lihat `set_current_section`).
pub(crate) fn current_section(ctx: &egui::Context) -> String {
    ctx.data(|d| d.get_temp::<String>(current_section_id()))
        .unwrap_or_default()
}

/// Gambar sorotan (memudar) di sekitar `rect`; scroll ke sana bila diminta.
pub(crate) fn paint_highlight(ui: &egui::Ui, rect: egui::Rect, scroll: bool) {
    if scroll {
        ui.scroll_to_rect(rect, Some(egui::Align::Center));
    }
    let target = ui
        .ctx()
        .data(|d| d.get_temp::<Option<SettingTarget>>(target_id()))
        .flatten();
    let Some(target) = target else {
        return;
    };
    let fade = 1.0 - (target.since.elapsed().as_secs_f32() / HIGHLIGHT_SECS).clamp(0.0, 1.0);
    let color = super::style::theme_accent(ui.ctx()).gamma_multiply(fade);
    ui.painter().rect_stroke(
        rect.expand(4.0),
        6.0,
        egui::Stroke::new(1.5, color),
        egui::StrokeKind::Outside,
    );
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_with_runtime_labels_are_indexed() {
        let mut labels: Vec<&str> = crate::privacy::NetCategory::ALL
            .iter()
            .map(|c| c.label())
            .collect();
        labels.extend(crate::privacy::USER_INITIATED.iter().map(|(l, _)| *l));
        labels.extend(["Base URL", "Server URL (required)"]);
        for l in labels {
            assert!(
                SETTINGS.iter().any(|s| s.label == l),
                "add {l:?} to SETTINGS"
            );
        }
    }

    #[test]
    fn search_hides_tabs_this_platform_does_not_show() {
        let visible = [PrefTab::ApplicationTheme, PrefTab::EditorTheme];
        let r = search_in("update", &visible);
        assert!(r.iter().all(|s| visible.contains(&s.tab)));
        assert!(search_in("check automatically", &visible).is_empty());
    }

    #[test]
    fn search_matches_all_terms_case_insensitive() {
        assert!(
            search("menu bar")
                .iter()
                .any(|s| s.label == "Auto-hide menu bar")
        );
        assert!(
            search("MENU Bar")
                .iter()
                .any(|s| s.label == "Auto-hide menu bar")
        );
        assert!(search("xyzzy").is_empty());
        assert!(search("   ").is_empty());
    }

    #[test]
    fn search_ranks_label_prefix_first() {
        let r = search("interface");
        assert!(r[0].label.starts_with("Interface"), "{}", r[0].label);
    }

    #[test]
    fn search_finds_by_keyword() {
        assert!(search("zoom").iter().any(|s| s.label == "Interface scale"));
        assert!(
            search("dark mode")
                .iter()
                .any(|s| s.label == "Match system appearance")
        );
    }

    /// Ambil literal string pertama dari panggilan `section(`/`row(`/
    /// `toggle_row(`/`stacked(` di sumber Preferences.
    fn literal_labels(src: &str) -> Vec<String> {
        let src = src.split("#[cfg(test)]").next().unwrap_or(src);
        let bytes = src.as_bytes();
        let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        let mut out = Vec::new();
        for kw in ["section(", "row(", "toggle_row(", "stacked(", "token_row("] {
            let mut from = 0;
            while let Some(pos) = src[from..].find(kw) {
                let i = from + pos;
                from = i + kw.len();
                if (i > 0 && ident(bytes[i - 1])) || src[..i].ends_with("fn ") {
                    continue;
                }
                let mut k = from;
                while k < bytes.len() && !matches!(bytes[k], b'|' | b'{' | b')') {
                    if bytes[k] == b'"' {
                        let mut end = k + 1;
                        while bytes[end] != b'"' {
                            end += if bytes[end] == b'\\' { 2 } else { 1 };
                        }
                        let lit = &src[k + 1..end];
                        if !lit.contains('{') {
                            out.push(lit.to_string());
                        }
                        break;
                    }
                    k += 1;
                }
            }
        }
        out
    }

    #[test]
    fn settings_index_covers_every_pref_label() {
        // Pengecualian yang disengaja, masing-masing dengan alasannya.
        const IGNORED: &[&str] = &[];
        let sources = [
            include_str!("preferences.rs"),
            include_str!("git_prefs.rs"),
            include_str!("http_client_prefs.rs"),
            include_str!("shell_command_ui.rs"),
            include_str!("engram_settings.rs"),
            include_str!("ai_cli_settings.rs"),
            include_str!("ai_mcp_ui.rs"),
            include_str!("../sync/ui_login.rs"),
            include_str!("../sync/ui_vault_setup.rs"),
            include_str!("../editor_ghost.rs"),
            include_str!("labs_ui.rs"),
        ];
        let mut missing = Vec::new();
        let mut total = 0;
        for src in sources {
            for lit in literal_labels(src) {
                total += 1;
                let known = SETTINGS.iter().any(|s| s.label == lit || s.section == lit);
                if !known && !IGNORED.contains(&lit.as_str()) {
                    missing.push(lit);
                }
            }
        }
        assert!(total > 100, "scanner found only {total} labels");
        assert!(missing.is_empty(), "add to SETTINGS: {missing:?}");
    }

    #[test]
    fn index_entries_point_at_visible_tabs() {
        let visible = PrefTab::visible();
        for s in SETTINGS {
            assert!(
                visible.contains(&s.tab) || matches!(s.tab, PrefTab::Update | PrefTab::CommandLine),
                "{} / {} points at a hidden tab",
                s.section,
                s.label
            );
        }
    }

    #[test]
    fn highlight_matches_section_and_label() {
        let ctx = egui::Context::default();
        let mut target = Some(SettingTarget {
            tab: PrefTab::AiAssistant,
            section: "CLI Agents",
            label: "Model",
            since: std::time::Instant::now(),
        });
        publish_target(&ctx, &mut target);
        assert_eq!(highlight_for(&ctx, "Model", "Model"), None);
        assert_eq!(highlight_for(&ctx, "CLI Agents", "Model"), Some(true));
        assert_eq!(highlight_for(&ctx, "CLI Agents", "Model"), Some(false));
        assert_eq!(highlight_for(&ctx, "CLI Agents", ""), None);
    }
}
