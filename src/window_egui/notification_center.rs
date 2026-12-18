//! Panel riwayat notifikasi (dibuka dari lonceng di status bar atau
//! View > Notifications). Toast tetap tampil seperti biasa; panel ini
//! menyimpan pesan yang sudah hilang dari layar.

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::notifications::ToastKind;

fn kind_icon(kind: ToastKind) -> (&'static str, egui::Color32) {
    match kind {
        ToastKind::Success => (
            icons::ICON_CHECK_CIRCLE.codepoint,
            egui::Color32::from_rgb(34, 160, 90),
        ),
        ToastKind::Error => (
            icons::ICON_ALERT_CIRCLE.codepoint,
            egui::Color32::from_rgb(200, 64, 64),
        ),
        ToastKind::Warning => (
            icons::ICON_ALERT.codepoint,
            egui::Color32::from_rgb(200, 150, 40),
        ),
        ToastKind::Info => (
            icons::ICON_INFORMATION_OUTLINE.codepoint,
            egui::Color32::from_rgb(70, 120, 200),
        ),
    }
}

/// Isi panel Notifications: daftar terbaru dulu dan tombol Clear.
pub(crate) fn render_notification_center(t: &mut Tabular, ui: &mut egui::Ui) {
    let mut clear = false;
    ui.horizontal(|ui| {
        ui.label(format!(
            "{} notification(s) this session",
            t.toasts.history().count()
        ));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("Clear").clicked() {
                clear = true;
            }
        });
    });
    ui.separator();
    if t.toasts.history().next().is_none() {
        ui.weak("No notifications yet.");
    }
    egui::ScrollArea::vertical()
        .max_height(360.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for record in t.toasts.history() {
                let (icon, color) = kind_icon(record.kind);
                let time = chrono::DateTime::<chrono::Local>::from(record.at)
                    .format("%H:%M:%S")
                    .to_string();
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(icon).color(color));
                    ui.weak(time);
                    ui.add(egui::Label::new(record.message.as_str()).selectable(true));
                });
                ui.add_space(2.0);
            }
        });
    if clear {
        t.toasts.clear_history();
    }
}
