//! Tab Welcome dan pembuka panduan yang dibundel (Help > What's New, User Guide).
//!
//! Tab Welcome tidak pernah disimpan ke sesi: ia dibuka oleh aturan startup
//! (`startup_page`) saat tidak ada sesi yang dipulihkan, atau dari Help > Welcome.

use eframe::egui;
use egui_icons::icons;

use crate::in_app_docs::{self, Guide};

use super::Tabular;
use super::style::tokens;
use super::welcome_art::{self, Hue};

#[derive(Clone, Debug, Default)]
pub struct WelcomeTabState;

#[derive(Debug, PartialEq)]
pub(crate) enum StartupPage {
    Nothing,
    Welcome,
    WhatsNew,
}

/// `existing_user`: sudah ada koneksi tersimpan (membedakan upgrade dari
/// instalasi baru saat `last_seen` masih kosong).
pub(crate) fn startup_page(
    show_welcome: bool,
    last_seen: &str,
    current: &str,
    untouched_start: bool,
    existing_user: bool,
) -> StartupPage {
    let upgraded = in_app_docs::should_show_whats_new(last_seen, current)
        || (last_seen.trim().is_empty() && existing_user);
    if upgraded {
        StartupPage::WhatsNew
    } else if show_welcome && untouched_start {
        StartupPage::Welcome
    } else {
        StartupPage::Nothing
    }
}

/// Kartu bagian Start: aksi pertama yang paling sering dicari pengguna baru.
pub(crate) struct StartAction {
    pub label: &'static str,
    pub description: &'static str,
    pub icon: &'static str,
    /// Kunci perintah palette yang sudah ada (dijaga tes).
    pub key: &'static str,
    pub hue: Hue,
}

pub(crate) const START_ACTIONS: &[StartAction] = &[
    StartAction {
        label: "New Connection",
        description: "PostgreSQL, MySQL, SQLite, SQL Server, Redis or MongoDB.",
        icon: icons::ICON_ADD.codepoint,
        key: "Database: New Connection",
        hue: Hue::Blue,
    },
    StartAction {
        label: "Try the Sample Database",
        description: "A small SQLite database to explore with.",
        icon: icons::ICON_DATASET.codepoint,
        key: "Database: Add Sample Database",
        hue: Hue::Teal,
    },
    StartAction {
        label: "New Query",
        description: "An empty SQL editor tab.",
        icon: icons::ICON_DESCRIPTION.codepoint,
        key: "Query: New Tab",
        hue: Hue::Violet,
    },
    StartAction {
        label: "Open File",
        description: "SQL, CSV, spreadsheets, JSON, images and PDF.",
        icon: icons::ICON_FOLDER_OPEN.codepoint,
        key: "File: Open File...",
        hue: Hue::Amber,
    },
    StartAction {
        label: "Set Up from Git Folder",
        description: "Find the connections and APIs of a repository.",
        icon: icons::ICON_SOURCE.codepoint,
        key: "Project: Set Up from Git Folder",
        hue: Hue::Green,
    },
    StartAction {
        label: "Preferences",
        description: "Theme, editor, AI assistant and more.",
        icon: icons::ICON_TUNE.codepoint,
        key: "Preferences: Settings",
        hue: Hue::Pink,
    },
];

/// Tautan kecil di bawah halaman: (label, ikon, kunci perintah).
pub(crate) const FOOTER_COMMANDS: &[(&str, &str, &str)] = &[
    (
        "Keyboard Shortcuts",
        icons::ICON_KEYBOARD.codepoint,
        "Help: Keyboard Shortcuts",
    ),
    (
        "Online documentation",
        icons::ICON_OPEN_IN_NEW.codepoint,
        "Help: Documentation",
    ),
];

const MAX_RECENT_CONNECTIONS: usize = 6;

/// Tulis panduan ke folder help (di latar) lalu buka di File Viewer.
pub(crate) fn open_guide(t: &mut Tabular, guide: &'static Guide) {
    open_guide_with(t, guide, false);
}

/// Seperti `open_guide`; bila `replace_blank`, tab query kosong bawaan
/// startup ditutup setelah panduan terbuka.
fn open_guide_with(t: &mut Tabular, guide: &'static Guide, replace_blank: bool) {
    t.spawn_then_once(
        format!("guide:{}", guide.file),
        async move {
            tokio::task::spawn_blocking(move || {
                in_app_docs::materialize(&in_app_docs::help_dir(), guide)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r)
        },
        move |t: &mut Tabular, res: Result<std::path::PathBuf, String>| match res {
            Ok(path) => {
                let blank = replace_blank
                    .then(|| crate::editor::find_initial_blank_tab(t))
                    .flatten();
                let before = t.query_tabs.len();
                super::file_viewer_ui::open_path(t, &path);
                if let Some(i) = blank
                    && t.query_tabs.len() > before
                {
                    crate::editor::close_tab(t, i);
                }
            }
            Err(e) => t
                .toasts
                .error(format!("Could not open {}: {e}", guide.title)),
        },
    );
}

/// Aktifkan tab Welcome yang ada atau buat baru.
pub(crate) fn open_welcome(t: &mut Tabular) {
    if let Some(idx) = t
        .query_tabs
        .iter()
        .position(|tab| tab.welcome_state.is_some())
    {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    crate::editor::create_new_tab(t, "Welcome".to_string(), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.welcome_state = Some(WelcomeTabState);
    }
}

/// Sekali per sesi, setelah preferensi dan pemulihan sesi selesai: buka
/// What's New (setelah upgrade) atau Welcome (startup tanpa sesi).
pub(crate) fn startup_tick(t: &mut Tabular) {
    if t.startup_page_done || !t.prefs_loaded || !t.session_restore_done {
        return;
    }
    t.startup_page_done = true;
    let current = env!("CARGO_PKG_VERSION");
    let page = startup_page(
        t.show_welcome_on_startup,
        &t.last_seen_version,
        current,
        crate::session_restore::is_untouched_start(t),
        is_existing_user(&t.connections),
    );
    match page {
        StartupPage::WhatsNew => open_guide_with(t, &in_app_docs::WHATS_NEW, true),
        StartupPage::Welcome => {
            let blank = crate::editor::find_initial_blank_tab(t);
            let before = t.query_tabs.len();
            open_welcome(t);
            if let Some(i) = blank
                && t.query_tabs.len() > before
            {
                crate::editor::close_tab(t, i);
            }
        }
        StartupPage::Nothing => {}
    }
    if t.last_seen_version != current {
        t.last_seen_version = current.to_string();
        t.prefs_dirty = true;
    }
}

enum WelcomeAction {
    Command(&'static str),
    Connection(i64),
    Guide(&'static Guide),
}

/// Lebar maksimum isi halaman.
const PAGE_MAX_WIDTH: f32 = 920.0;
/// Jarak antar kartu.
const CARD_GAP: f32 = 12.0;
/// Tinggi kartu Start dan kartu koneksi terbaru.
const START_CARD_HEIGHT: f32 = 68.0;
const RECENT_CARD_HEIGHT: f32 = 50.0;
/// Tinggi area teks di bawah ilustrasi kartu Learn.
const LEARN_TEXT_HEIGHT: f32 = 76.0;
/// Durasi animasi geser slider, detik.
const SLIDE_SECONDS: f32 = 0.28;

fn card_radius() -> u8 {
    if super::style::glass_on() {
        tokens::RADIUS_GLASS
    } else {
        tokens::RADIUS_LG
    }
}

/// Jumlah kolom untuk lebar `w` dengan lebar kartu minimum `min_card`.
fn columns_for(w: f32, min_card: f32, max_cols: usize) -> usize {
    (((w + CARD_GAP) / (min_card + CARD_GAP)).floor() as usize).clamp(1, max_cols)
}

/// Lebar kartu agar `cols` kartu mengisi `w` persis.
fn card_width(w: f32, cols: usize) -> f32 {
    (w - CARD_GAP * (cols.saturating_sub(1)) as f32) / cols as f32
}

/// Halaman slider yang memuat kartu terakhir: posisi geser tidak melewati ujung.
fn slide_offset(page: usize, per_page: usize, n: usize, card_w: f32, view_w: f32) -> f32 {
    let step = card_w + CARD_GAP;
    let total = n as f32 * step - CARD_GAP;
    (page as f32 * per_page as f32 * step).min((total - view_w).max(0.0))
}

fn page_count(n: usize, per_page: usize) -> usize {
    n.div_ceil(per_page.max(1)).max(1)
}

fn section_title(ui: &mut egui::Ui, title: &str) {
    ui.add_space(tokens::SPACE_2XL);
    ui.label(
        egui::RichText::new(title.to_uppercase())
            .size(tokens::TEXT_CAPTION)
            .strong()
            .color(super::style::theme_muted_text(ui.ctx())),
    );
    ui.add_space(tokens::SPACE_MD);
}

/// Galley teks satu warna dengan batas baris; baris terakhir diberi "…".
fn text_galley(
    ui: &egui::Ui,
    text: &str,
    size: f32,
    color: egui::Color32,
    max_width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat::simple(egui::FontId::proportional(size), color),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(10.0),
        max_rows,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    ui.fonts_mut(|f| f.layout_job(job))
}

/// Latar kartu: isi, garis tepi, dan respons klik. `hovered` mengangkat warna.
fn paint_card(ui: &egui::Ui, rect: egui::Rect, id: egui::Id) -> egui::Response {
    let response = ui
        .interact(rect, id, egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let visuals = ui.visuals();
    let fill = if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.faint_bg_color
    };
    let stroke = if response.hovered() {
        visuals.widgets.hovered.bg_stroke.color
    } else {
        super::style::nav_border(ui.ctx())
    };
    let radius = card_radius();
    ui.painter().rect(
        rect,
        radius,
        fill,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );
    response
}

/// Kotak ikon bertint warna kartu.
fn paint_icon_badge(ui: &egui::Ui, rect: egui::Rect, icon: &str, hue: Hue, icon_size: f32) {
    let dark = ui.visuals().dark_mode;
    let color = hue.color(dark);
    ui.painter()
        .rect_filled(rect, tokens::RADIUS_LG, color.gamma_multiply(0.16));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(icon_size),
        color,
    );
}

/// Kartu dengan ikon di kiri, judul dan satu-dua baris keterangan di kanan.
fn paint_icon_card(
    ui: &egui::Ui,
    rect: egui::Rect,
    id: egui::Id,
    icon: &str,
    hue: Hue,
    title: &str,
    subtitle: &str,
    badge: f32,
) -> bool {
    let response = paint_card(ui, rect, id);
    let pad = tokens::SPACE_LG + 2.0;
    let badge_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + pad, rect.center().y - badge / 2.0),
        egui::vec2(badge, badge),
    );
    paint_icon_badge(ui, badge_rect, icon, hue, badge * 0.5);

    let text_left = badge_rect.right() + tokens::SPACE_LG;
    let text_w = rect.right() - pad - text_left;
    let strong = super::style::nav_text_strong(ui.ctx());
    let muted = super::style::theme_muted_text(ui.ctx());
    let title_g = text_galley(ui, title, tokens::TEXT_TITLE, strong, text_w, 1);
    let sub_rows = if rect.height() >= START_CARD_HEIGHT {
        2
    } else {
        1
    };
    let sub_g = text_galley(ui, subtitle, tokens::TEXT_SMALL, muted, text_w, sub_rows);
    let gap = 3.0;
    let block_h = title_g.size().y + gap + sub_g.size().y;
    let top = rect.center().y - block_h / 2.0;
    let sub_top = top + title_g.size().y + gap;
    ui.painter()
        .galley(egui::pos2(text_left, top), title_g, strong);
    ui.painter()
        .galley(egui::pos2(text_left, sub_top), sub_g, muted);
    response.clicked()
}

/// Kisi kartu `cols` kolom; `paint` menggambar satu kartu dan mengembalikan
/// `true` bila diklik. Hasil: indeks kartu yang diklik.
fn card_grid(
    ui: &mut egui::Ui,
    n: usize,
    cols: usize,
    height: f32,
    mut paint: impl FnMut(&mut egui::Ui, egui::Rect, usize) -> bool,
) -> Option<usize> {
    let w = ui.available_width();
    let card_w = card_width(w, cols);
    let mut clicked = None;
    let rows = n.div_ceil(cols);
    for row in 0..rows {
        if row > 0 {
            ui.add_space(CARD_GAP);
        }
        let (row_rect, _) = ui.allocate_exact_size(egui::vec2(w, height), egui::Sense::hover());
        for col in 0..cols {
            let i = row * cols + col;
            if i >= n {
                break;
            }
            let x = row_rect.left() + col as f32 * (card_w + CARD_GAP);
            let rect = egui::Rect::from_min_size(
                egui::pos2(x, row_rect.top()),
                egui::vec2(card_w, height),
            );
            if paint(ui, rect, i) {
                clicked = Some(i);
            }
        }
    }
    clicked
}

/// Tombol bulat kecil berikon untuk navigasi slider.
fn round_icon_button(ui: &mut egui::Ui, icon: &str, enabled: bool, tooltip: &str) -> bool {
    let size = 28.0;
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), sense);
    let visuals = ui.visuals();
    let fill = if enabled && response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.faint_bg_color
    };
    ui.painter().circle(
        rect.center(),
        size / 2.0,
        fill,
        egui::Stroke::new(1.0, super::style::nav_border(ui.ctx())),
    );
    let color = if enabled {
        super::style::nav_text_strong(ui.ctx())
    } else {
        super::style::nav_text_muted(ui.ctx()).gamma_multiply(0.5)
    };
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(tokens::TEXT_HEADING + 2.0),
        color,
    );
    if enabled {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tooltip)
            .clicked()
    } else {
        false
    }
}

/// Satu kartu Learn: ilustrasi di atas, judul dan deskripsi di bawah.
fn paint_learn_card(
    ui: &egui::Ui,
    painter: &egui::Painter,
    rect: egui::Rect,
    visible: egui::Rect,
    id: egui::Id,
    guide: &'static Guide,
    art_h: f32,
) -> bool {
    let (art, description) = welcome_art::for_guide(guide.file);
    let hit = rect.intersect(visible);
    let response = (hit.width() > 1.0).then(|| {
        ui.interact(hit, id, egui::Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
    });
    let hovered = response.as_ref().is_some_and(|r| r.hovered());
    let visuals = ui.visuals();
    let dark = visuals.dark_mode;
    let radius = card_radius();
    let (fill, stroke) = if hovered {
        (
            visuals.widgets.hovered.weak_bg_fill,
            visuals.widgets.hovered.bg_stroke.color,
        )
    } else {
        (visuals.faint_bg_color, super::style::nav_border(ui.ctx()))
    };
    painter.rect(
        rect,
        radius,
        fill,
        egui::Stroke::NONE,
        egui::StrokeKind::Inside,
    );

    // Area ilustrasi bertint warna kartu, sudut atas mengikuti kartu.
    let art_rect = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width(), art_h));
    let tint = art
        .hue
        .color(dark)
        .gamma_multiply(if hovered { 0.16 } else { 0.10 });
    painter.rect_filled(
        art_rect,
        egui::CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        tint,
    );
    let img_h = art_h - tokens::SPACE_LG;
    let img_w = img_h / welcome_art::ASPECT;
    if let Some(tex) = welcome_art::texture(ui.ctx(), art, img_w) {
        let img_rect = egui::Rect::from_center_size(art_rect.center(), egui::vec2(img_w, img_h));
        painter.image(
            tex.id(),
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    }
    painter.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, stroke),
        egui::StrokeKind::Inside,
    );

    let pad = tokens::SPACE_LG + 2.0;
    let text_w = rect.width() - pad * 2.0;
    let strong = super::style::nav_text_strong(ui.ctx());
    let muted = super::style::theme_muted_text(ui.ctx());
    let title_g = text_galley(ui, guide.title, tokens::TEXT_TITLE, strong, text_w, 1);
    let desc_g = text_galley(ui, description, tokens::TEXT_SMALL, muted, text_w, 2);
    let title_pos = egui::pos2(rect.left() + pad, art_rect.bottom() + tokens::SPACE_LG);
    let desc_pos = title_pos + egui::vec2(0.0, title_g.size().y + 4.0);
    painter.galley(title_pos, title_g, strong);
    painter.galley(desc_pos, desc_g, muted);

    response.is_some_and(|r| r.clicked())
}

/// Slider kartu panduan: tombol geser di judul bagian, titik halaman di bawah.
fn learn_slider(ui: &mut egui::Ui, guides: &[&'static Guide]) -> Option<&'static Guide> {
    let page_id = egui::Id::new("welcome_learn_page");
    let w = ui.available_width();
    let per_page = columns_for(w, 230.0, 3);
    let pages = page_count(guides.len(), per_page);
    let mut page = ui
        .data(|d| d.get_temp::<usize>(page_id))
        .unwrap_or(0)
        .min(pages - 1);

    // Judul bagian dengan tombol geser di kanan.
    ui.add_space(tokens::SPACE_2XL);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("LEARN")
                .size(tokens::TEXT_CAPTION)
                .strong()
                .color(super::style::theme_muted_text(ui.ctx())),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = tokens::SPACE_SM;
            if round_icon_button(
                ui,
                icons::ICON_CHEVRON_RIGHT.codepoint,
                page + 1 < pages,
                "Next",
            ) {
                page += 1;
            }
            if round_icon_button(ui, icons::ICON_CHEVRON_LEFT.codepoint, page > 0, "Previous") {
                page -= 1;
            }
        });
    });
    ui.add_space(tokens::SPACE_MD);

    let card_w = card_width(w, per_page);
    let art_h = (card_w * welcome_art::ASPECT).min(140.0);
    let card_h = art_h + LEARN_TEXT_HEIGHT;
    let (strip, strip_resp) = ui.allocate_exact_size(egui::vec2(w, card_h), egui::Sense::hover());

    // Geser dengan scroll horizontal trackpad juga.
    if strip_resp.hovered() {
        let dx = ui.input(|i| i.smooth_scroll_delta.x);
        let latch = egui::Id::new("welcome_learn_scroll_latch");
        let latched = ui.data(|d| d.get_temp::<bool>(latch)).unwrap_or(false);
        if dx.abs() < 1.0 {
            ui.data_mut(|d| d.insert_temp(latch, false));
        } else if !latched && dx.abs() > 12.0 {
            if dx < 0.0 && page + 1 < pages {
                page += 1;
            } else if dx > 0.0 && page > 0 {
                page -= 1;
            }
            ui.data_mut(|d| d.insert_temp(latch, true));
        }
    }

    let target = slide_offset(page, per_page, guides.len(), card_w, w);
    let offset = ui.ctx().animate_value_with_time(
        egui::Id::new("welcome_learn_offset"),
        target,
        SLIDE_SECONDS,
    );
    let painter = ui.painter_at(strip);
    let mut clicked = None;
    for (i, guide) in guides.iter().enumerate() {
        let x = strip.left() + i as f32 * (card_w + CARD_GAP) - offset;
        let rect =
            egui::Rect::from_min_size(egui::pos2(x, strip.top()), egui::vec2(card_w, card_h));
        if rect.right() < strip.left() || rect.left() > strip.right() {
            continue;
        }
        let id = egui::Id::new(("welcome_learn_card", guide.file));
        if paint_learn_card(ui, &painter, rect, strip, id, guide, art_h) {
            clicked = Some(*guide);
        }
    }

    // Titik halaman; yang aktif memanjang. Bisa diklik.
    if pages > 1 {
        ui.add_space(tokens::SPACE_LG);
        let dot = 6.0;
        let active_w = 18.0;
        let gap = tokens::SPACE_SM;
        let total = (pages - 1) as f32 * (dot + gap) + active_w;
        let (row, _) = ui.allocate_exact_size(egui::vec2(w, dot + 4.0), egui::Sense::hover());
        let mut x = row.center().x - total / 2.0;
        for p in 0..pages {
            let dw = if p == page { active_w } else { dot };
            let r = egui::Rect::from_min_size(
                egui::pos2(x, row.center().y - dot / 2.0),
                egui::vec2(dw, dot),
            );
            let resp = ui
                .interact(
                    r.expand(3.0),
                    egui::Id::new(("welcome_learn_dot", p)),
                    egui::Sense::click(),
                )
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            let color = if p == page {
                super::style::nav_text_strong(ui.ctx())
            } else {
                super::style::nav_text_muted(ui.ctx()).gamma_multiply(if resp.hovered() {
                    0.9
                } else {
                    0.5
                })
            };
            ui.painter().rect_filled(r, tokens::RADIUS_CAPSULE, color);
            if resp.clicked() {
                page = p;
            }
            x += dw + gap;
        }
    }

    ui.data_mut(|d| d.insert_temp(page_id, page));
    clicked
}

/// Tautan teks berikon tanpa bingkai.
fn footer_link(ui: &mut egui::Ui, icon: &str, label: &str) -> bool {
    let muted = super::style::theme_muted_text(ui.ctx());
    let response = ui
        .add(
            egui::Button::new(
                egui::RichText::new(format!("{icon}  {label}"))
                    .size(tokens::TEXT_BODY)
                    .color(muted),
            )
            .frame(false),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    response.clicked()
}

pub(crate) fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let mut action: Option<WelcomeAction> = None;
    let recent: Vec<(String, String, i64)> = t
        .connections
        .iter()
        .filter_map(|c| {
            c.id.map(|id| (c.name.clone(), c.connection_type.display_name(), id))
        })
        .take(MAX_RECENT_CONNECTIONS)
        .collect();
    let mut show_on_startup = t.show_welcome_on_startup;
    let guides: Vec<&'static Guide> = std::iter::once(&in_app_docs::WHATS_NEW)
        .chain(in_app_docs::GUIDES.iter())
        .collect();

    egui::ScrollArea::vertical()
        .id_salt("welcome_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let avail = ui.available_width();
            let w = (avail - tokens::SPACE_2XL * 2.0).clamp(240.0, PAGE_MAX_WIDTH);
            ui.horizontal(|ui| {
                ui.add_space(((avail - w) / 2.0).max(0.0));
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.add_space(32.0);
                    ui.label(
                        egui::RichText::new("Welcome to Tabular")
                            .size(26.0)
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "Version {}  ·  SQL and NoSQL databases, APIs and Git in one place",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .size(tokens::TEXT_BODY)
                        .color(super::style::theme_muted_text(ui.ctx())),
                    );

                    section_title(ui, "Start");
                    let start: Vec<&StartAction> = START_ACTIONS
                        .iter()
                        .filter(|a| super::app_menu::command_available(a.key))
                        .collect();
                    let cols = columns_for(w, 250.0, 3);
                    if let Some(i) = card_grid(ui, start.len(), cols, START_CARD_HEIGHT, |ui, rect, i| {
                        let a = start[i];
                        paint_icon_card(
                            ui,
                            rect,
                            egui::Id::new(("welcome_start", a.key)),
                            a.icon,
                            a.hue,
                            a.label,
                            a.description,
                            40.0,
                        )
                    }) {
                        action = Some(WelcomeAction::Command(start[i].key));
                    }

                    if !recent.is_empty() {
                        section_title(ui, "Recent connections");
                        let cols = columns_for(w, 200.0, 3);
                        if let Some(i) = card_grid(ui, recent.len(), cols, RECENT_CARD_HEIGHT, |ui, rect, i| {
                            let (name, engine, id) = &recent[i];
                            paint_icon_card(
                                ui,
                                rect,
                                egui::Id::new(("welcome_recent", *id)),
                                icons::MDI_DATABASE.codepoint,
                                Hue::Blue,
                                name,
                                engine,
                                30.0,
                            )
                        }) {
                            action = Some(WelcomeAction::Connection(recent[i].2));
                        }
                    }

                    if let Some(guide) = learn_slider(ui, &guides) {
                        action = Some(WelcomeAction::Guide(guide));
                    }

                    // Penutup: tautan bantuan dan pilihan tampil saat startup.
                    ui.add_space(tokens::SPACE_2XL);
                    ui.separator();
                    ui.add_space(tokens::SPACE_MD);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = tokens::SPACE_XL;
                        if footer_link(ui, icons::ICON_MENU_BOOK.codepoint, "User Guide") {
                            action = Some(WelcomeAction::Guide(&in_app_docs::USER_GUIDE));
                        }
                        for (label, icon, key) in FOOTER_COMMANDS {
                            if footer_link(ui, icon, label) {
                                action = Some(WelcomeAction::Command(key));
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = tokens::SPACE_MD;
                            super::preferences::toggle(ui, &mut show_on_startup)
                                .on_hover_text("Open the Welcome tab when there is no previous session to restore.");
                            ui.label(
                                egui::RichText::new("Show on startup")
                                    .size(tokens::TEXT_BODY)
                                    .color(super::style::theme_muted_text(ui.ctx())),
                            );
                        });
                    });
                    ui.add_space(32.0);
                });
            });
        });

    if show_on_startup != t.show_welcome_on_startup {
        t.show_welcome_on_startup = show_on_startup;
        t.prefs_dirty = true;
    }
    match action {
        Some(WelcomeAction::Command(key)) => crate::editor::execute_command(t, key),
        // Lewat aturan sidebar: HTTP API dan Redis membuka tab khususnya.
        Some(WelcomeAction::Connection(id)) => {
            t.open_connection_tab(id);
        }
        Some(WelcomeAction::Guide(guide)) => open_guide(t, guide),
        None => {}
    }
}

/// Pengguna lama = punya koneksi selain database contoh (iOS membuat
/// "Sample Database" otomatis pada peluncuran pertama).
pub(crate) fn is_existing_user(connections: &[crate::models::structs::ConnectionConfig]) -> bool {
    connections
        .iter()
        .any(|c| c.name != crate::sample_data::SAMPLE_CONNECTION_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_database_alone_is_not_an_existing_user() {
        let sample = crate::models::structs::ConnectionConfig {
            name: "Sample Database".into(),
            ..Default::default()
        };
        let mine = crate::models::structs::ConnectionConfig {
            name: "orders-prod".into(),
            ..Default::default()
        };
        assert!(!is_existing_user(&[]));
        assert!(!is_existing_user(std::slice::from_ref(&sample)));
        assert!(is_existing_user(&[sample, mine]));
    }

    #[test]
    fn startup_page_rules() {
        use StartupPage::*;
        assert_eq!(startup_page(true, "", "1.18.0", true, false), Welcome);
        assert_eq!(startup_page(false, "", "1.18.0", true, false), Nothing);
        assert_eq!(startup_page(true, "", "1.18.0", true, true), WhatsNew);
        assert_eq!(
            startup_page(true, "1.17.0", "1.18.0", false, true),
            WhatsNew
        );
        // Sesi yang dipulihkan tidak pernah diganti.
        assert_eq!(startup_page(true, "1.18.0", "1.18.0", false, true), Nothing);
    }

    #[test]
    fn start_actions_are_real_commands() {
        let keys: Vec<&str> = super::super::app_menu::command_keys().collect();
        for a in START_ACTIONS {
            assert!(
                keys.contains(&a.key),
                "{}: {} is not a command",
                a.label,
                a.key
            );
        }
        for (label, _, key) in FOOTER_COMMANDS {
            assert!(keys.contains(key), "{label}: {key} is not a command");
        }
    }

    #[test]
    fn slider_pages_and_offsets() {
        assert_eq!(page_count(15, 3), 5);
        assert_eq!(page_count(16, 3), 6);
        assert_eq!(page_count(0, 3), 1);
        // Halaman pertama tidak bergeser.
        assert_eq!(slide_offset(0, 3, 16, 100.0, 324.0), 0.0);
        // Halaman terakhir berhenti tepat di kartu terakhir, tidak lewat.
        let total = 16.0 * (100.0 + CARD_GAP) - CARD_GAP;
        assert_eq!(slide_offset(5, 3, 16, 100.0, 324.0), total - 324.0);
        assert_eq!(columns_for(920.0, 250.0, 3), 3);
        assert_eq!(columns_for(500.0, 250.0, 3), 1);
        assert_eq!(columns_for(520.0, 250.0, 3), 2);
    }

    #[test]
    fn open_welcome_reuses_existing_tab() {
        let mut t = Tabular::new();
        open_welcome(&mut t);
        open_welcome(&mut t);
        let n = t
            .query_tabs
            .iter()
            .filter(|tab| tab.welcome_state.is_some())
            .count();
        assert_eq!(n, 1);
        assert!(t.query_tabs[t.active_tab_index].welcome_state.is_some());
    }

    #[test]
    fn startup_tick_records_the_version_once() {
        let mut t = Tabular::new();
        t.prefs_loaded = true;
        t.session_restore_done = true;
        t.last_seen_version = "1.18.0-old".into();
        t.show_welcome_on_startup = false;
        startup_tick(&mut t);
        assert_eq!(t.last_seen_version, env!("CARGO_PKG_VERSION"));
        assert!(t.startup_page_done);
    }
}
