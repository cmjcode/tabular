//! Kartu informasi editor yang dipakai bersama oleh hover diagnostik,
//! panel dokumentasi autocomplete, dan hover identifier, supaya ketiganya
//! tampil seragam: baris judul, paragraf, blok contoh monospace, tabel fakta
//! dua kolom, lokasi terkait, tombol quick fix, dan tautan footer.
//!
//! Modul ini hanya menggambar dan mengumpulkan [`CardAction`]; pemanggil yang
//! menjalankan aksinya setelah kartu selesai digambar (pola `PanelAction` di
//! `diagnostics_ui`).

use eframe::egui;

use super::style;
use crate::query_tools::LintMessage;

/// Satu paragraf teks di kartu.
pub enum Paragraph {
    Strong(String),
    Normal(String),
    Weak(String),
}

/// Blok contoh: satu potongan, atau pasangan salah/benar.
pub enum Example {
    Single(String),
    WrongRight(String, String),
}

/// Isi tombol quick fix.
pub enum FixPayload {
    /// Ganti rentang diagnostik dengan teks ini (`""` = hapus).
    Replace(LintMessage, String),
    /// Salin SQL siap pakai (mis. `CREATE INDEX`).
    CopySql(String),
}

/// Tautan di footer kartu.
pub enum FooterLink {
    LearnMore(String),
    Copy(String),
    HideRule(String),
}

/// Aksi yang diminta user dari kartu.
pub enum CardAction {
    ApplyFix(LintMessage, String),
    CopyText(String),
    MoveCursor(usize),
    OpenUrl(String),
    HideRule(String),
}

#[derive(Default)]
pub struct InfoCard {
    pub icon: String,
    pub icon_color: Option<egui::Color32>,
    pub title: String,
    /// Badge kecil monospace setelah judul (kode masalah, jenis item).
    pub badge: Option<String>,
    /// Baris kecil di bawah judul (sumber, kode server).
    pub subtitle: Option<String>,
    pub paragraphs: Vec<Paragraph>,
    pub example: Option<Example>,
    /// Baris `label: nilai` (tipe, nullable, FK, ...).
    pub facts: Vec<(String, String)>,
    /// `(offset byte, label)`; klik memindahkan kursor.
    pub related: Vec<(usize, String)>,
    pub fixes: Vec<(String, FixPayload)>,
    pub footer: Vec<FooterLink>,
}

/// Teks monospace yang benar-benar monospace di app ini (`override_font_id`
/// membuat `RichText::monospace()` tidak berpengaruh).
pub fn mono(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into())
        .family(egui::FontFamily::Monospace)
        .size(12.0)
}

fn link(ui: &mut egui::Ui, text: String) -> bool {
    let resp = ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .small()
                .color(style::theme_accent(ui.ctx())),
        )
        .sense(egui::Sense::click()),
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Gambar kartu selebar `width`. `interactive = false` menghilangkan tombol
/// dan tautan (untuk tooltip biasa yang tidak bisa diklik).
pub fn show(ui: &mut egui::Ui, card: &InfoCard, width: f32, interactive: bool) -> Vec<CardAction> {
    let mut actions = Vec::new();
    ui.set_max_width(width);
    ui.spacing_mut().item_spacing.y = 4.0;

    // Baris judul.
    ui.horizontal_wrapped(|ui| {
        if !card.icon.is_empty() {
            let mut icon = egui::RichText::new(&card.icon);
            if let Some(c) = card.icon_color {
                icon = icon.color(c);
            }
            ui.label(icon);
        }
        ui.label(egui::RichText::new(&card.title).strong());
        if let Some(badge) = &card.badge {
            ui.label(mono(badge).weak());
        }
    });
    if let Some(sub) = &card.subtitle {
        ui.label(egui::RichText::new(sub).small().weak());
    }

    for p in &card.paragraphs {
        match p {
            Paragraph::Strong(t) => {
                ui.add(egui::Label::new(egui::RichText::new(t).strong()).wrap());
            }
            Paragraph::Normal(t) => {
                ui.add(egui::Label::new(t).wrap());
            }
            Paragraph::Weak(t) => {
                ui.add(egui::Label::new(egui::RichText::new(t).small().weak()).wrap());
            }
        }
    }

    if let Some(ex) = &card.example {
        ui.add_space(2.0);
        match ex {
            Example::Single(code) => example_block(ui, None, code, interactive, &mut actions),
            Example::WrongRight(wrong, right) => {
                example_block(ui, Some("Wrong"), wrong, false, &mut actions);
                example_block(ui, Some("Right"), right, interactive, &mut actions);
            }
        }
    }

    if !card.facts.is_empty() {
        ui.add_space(2.0);
        fact_grid(ui, &card.facts);
    }

    if !card.related.is_empty() {
        ui.add_space(2.0);
        for (pos, label) in &card.related {
            let text = format!("{} {label}", egui_icons::icons::ICON_LINK.codepoint);
            if interactive {
                if link(ui, text) {
                    actions.push(CardAction::MoveCursor(*pos));
                }
            } else {
                ui.label(egui::RichText::new(text).small().weak());
            }
        }
    }

    if !card.fixes.is_empty() {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            for (label, payload) in &card.fixes {
                let text = format!("{} {label}", egui_icons::icons::ICON_LIGHTBULB.codepoint);
                if interactive {
                    if ui.small_button(text).clicked() {
                        actions.push(match payload {
                            FixPayload::Replace(item, s) => {
                                CardAction::ApplyFix(item.clone(), s.clone())
                            }
                            FixPayload::CopySql(sql) => CardAction::CopyText(sql.clone()),
                        });
                    }
                } else {
                    ui.label(
                        egui::RichText::new(text)
                            .small()
                            .color(style::theme_accent(ui.ctx())),
                    );
                }
            }
        });
    }

    if interactive && !card.footer.is_empty() {
        ui.add_space(2.0);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            for item in &card.footer {
                let (icon, label) = match item {
                    FooterLink::LearnMore(_) => {
                        (egui_icons::icons::ICON_MENU_BOOK.codepoint, "Learn more")
                    }
                    FooterLink::Copy(_) => (
                        egui_icons::icons::ICON_CONTENT_COPY.codepoint,
                        "Copy message",
                    ),
                    FooterLink::HideRule(_) => (
                        egui_icons::icons::ICON_VISIBILITY_OFF.codepoint,
                        "Hide this rule",
                    ),
                };
                if link(ui, format!("{icon} {label}")) {
                    actions.push(match item {
                        FooterLink::LearnMore(url) => CardAction::OpenUrl(url.clone()),
                        FooterLink::Copy(text) => CardAction::CopyText(text.clone()),
                        FooterLink::HideRule(id) => CardAction::HideRule(id.clone()),
                    });
                }
            }
        });
    }
    actions
}

/// Blok kode monospace dengan label kecil opsional dan tombol salin.
pub fn example_block(
    ui: &mut egui::Ui,
    label: Option<&str>,
    code: &str,
    copyable: bool,
    actions: &mut Vec<CardAction>,
) {
    if let Some(l) = label {
        ui.label(egui::RichText::new(l).small().weak());
    }
    egui::Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .corner_radius(egui::CornerRadius::same(4))
        .inner_margin(egui::Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(mono(code)).wrap());
                if copyable {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        let resp = ui.add(
                            egui::Label::new(
                                egui::RichText::new(egui_icons::icons::ICON_CONTENT_COPY.codepoint)
                                    .small()
                                    .weak(),
                            )
                            .sense(egui::Sense::click()),
                        );
                        if resp
                            .on_hover_text("Copy")
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            actions.push(CardAction::CopyText(code.to_string()));
                        }
                    });
                }
            });
        });
}

/// Tabel fakta dua kolom (`Type  varchar(255)`).
pub fn fact_grid(ui: &mut egui::Ui, facts: &[(String, String)]) {
    egui::Grid::new(ui.id().with("info_card_facts"))
        .num_columns(2)
        .spacing(egui::vec2(12.0, 2.0))
        .show(ui, |ui| {
            for (k, v) in facts {
                ui.label(egui::RichText::new(k).small().weak());
                ui.add(egui::Label::new(egui::RichText::new(v).small()).wrap());
                ui.end_row();
            }
        });
}
