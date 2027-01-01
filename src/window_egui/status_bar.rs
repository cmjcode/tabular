//! Status bar di bawah window: konteks koneksi tab aktif, project aktif,
//! jumlah task latar yang berjalan (membuka daftar task, juga saat sidebar
//! disembunyikan) dan lonceng riwayat notifikasi.

use crate::window_egui::style::WindowFit as _;
use eframe::egui;
use egui_icons::icons;

use super::Tabular;

/// Label jumlah task yang berjalan; `None` bila tidak ada.
pub(crate) fn status_tasks_label(running: usize) -> Option<String> {
    match running {
        0 => None,
        1 => Some("1 task running".to_string()),
        n => Some(format!("{n} tasks running")),
    }
}

/// Label koneksi dan database tab aktif.
pub(crate) fn status_context_label(conn: Option<&str>, db: Option<&str>) -> String {
    match (conn, db.filter(|d| !d.is_empty())) {
        (None, _) => "No connection".to_string(),
        (Some(c), None) => c.to_string(),
        (Some(c), Some(d)) => format!("{c} · {d}"),
    }
}

/// Tinggi status bar (termasuk margin).
fn status_bar_height(ctx: &egui::Context) -> f32 {
    if super::device_profile::touch_first(ctx) {
        30.0
    } else {
        24.0
    }
}

pub(crate) fn render_status_bar(t: &mut Tabular, root_ui: &mut egui::Ui) {
    // Ponsel: baris ini terlalu mahal di layar pendek; isinya ada di menu dan tab.
    if super::device_profile::phone(root_ui.ctx()) {
        if !t.sidebar_visible {
            super::db_jobs::sync_db_jobs(t);
        }
        render_popups(t, root_ui.ctx());
        return;
    }
    if !t.show_status_bar {
        render_popups(t, root_ui.ctx());
        return;
    }
    if !t.sidebar_visible {
        // Dock task di sidebar tidak tampil; registry tetap diperbarui.
        super::db_jobs::sync_db_jobs(t);
    }
    let (conn_name, db) = {
        // Konteks mengikuti panel yang fokus (split view).
        let tab = t.query_tabs.get(super::split_view::focused_tab_index(t));
        let conn_id = tab.and_then(|tab| tab.connection_id);
        let name = conn_id.and_then(|id| {
            t.connections
                .iter()
                .find(|c| c.id == Some(id))
                .map(|c| c.name.clone())
        });
        (name, tab.and_then(|tab| tab.database_name.clone()))
    };
    let context = status_context_label(conn_name.as_deref(), db.as_deref());
    // Environment yang dipakai `{{KEY}}` di SQL tab ini (project pemilik koneksi).
    let env_project = t
        .query_tabs
        .get(super::split_view::focused_tab_index(t))
        .and_then(|tab| tab.connection_id)
        .and_then(|id| t.connections.iter().find(|c| c.id == Some(id)))
        .and_then(|c| super::project_ui::project_for_connection(t, c))
        .filter(|p| p.active_environment().is_some())
        .cloned();
    let mut select_env: Option<(String, String)> = None;
    let project = super::project_ui::active(t).map(|p| p.name.clone());
    let running = t.background_tasks.running_count();
    let unread = t.toasts.unread();

    let mut toggle_tasks = false;
    let mut toggle_notes = false;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let mut toggle_terminal = false;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let terminal_visible = t.terminal.visible;
    let mut open_home = false;
    let vim_label = crate::editor::vim_input::mode_label(t);
    let mut toggle_vim = false;
    let panel_fill = root_ui.ctx().global_style().visuals.panel_fill;
    // Margin vertikal nol: isi harus muat di `height`. Bila isi lebih
    // tinggi, egui menumbuhkan frame ke bawah dan bagian bawahnya terpotong
    // tepi jendela (teks status bar dulu terpotong separuh).
    let frame = egui::Frame::side_top_panel(&root_ui.ctx().global_style())
        .inner_margin(egui::Margin::symmetric(
            super::style::tokens::SPACE_MD as i8,
            0,
        ))
        .fill(super::style::chrome_fill(root_ui.ctx(), panel_fill));
    let height = status_bar_height(root_ui.ctx());
    egui::Panel::bottom("status_bar")
        .resizable(false)
        .exact_size(height)
        .frame(frame)
        .show(root_ui, |ui| {
            ui.set_max_height(height);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                // Tombol tanpa frame tetap memakai tinggi interaksi minimum;
                // perkecil supaya pas di satu baris status.
                ui.spacing_mut().interact_size.y = height - 4.0;
                ui.spacing_mut().button_padding = egui::vec2(4.0, 0.0);
                ui.small(format!("{} {}", icons::ICON_DATABASE.codepoint, context));
                if let Some(project) = &project
                    && ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    icons::ICON_FOLDER.codepoint,
                                    project
                                ))
                                .small(),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Open Project Home")
                        .clicked()
                {
                    open_home = true;
                }
                if let Some(p) = &env_project {
                    select_env = super::project_ui::status_env_pill(ui, p);
                }
                if let Some(label) = &vim_label
                    && ui
                        .add(
                            egui::Button::new(egui::RichText::new(label).small().strong())
                                .frame(false),
                        )
                        .on_hover_text("Vim mode: click to turn it off")
                        .clicked()
                {
                    toggle_vim = true;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let bell = if unread > 0 {
                        format!("{} {}", icons::ICON_BELL_OUTLINE.codepoint, unread)
                    } else {
                        icons::ICON_BELL_OUTLINE.codepoint.to_string()
                    };
                    if ui
                        .add(egui::Button::new(egui::RichText::new(bell).small()).frame(false))
                        .on_hover_text("Notifications")
                        .clicked()
                    {
                        toggle_notes = true;
                    }
                    let tasks = status_tasks_label(running).unwrap_or_else(|| "No tasks".into());
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    icons::ICON_PROGRESS_CLOCK.codepoint,
                                    tasks
                                ))
                                .small(),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Background Tasks")
                        .clicked()
                    {
                        toggle_tasks = true;
                    }
                    #[cfg(not(any(target_os = "ios", target_os = "android")))]
                    {
                        let text = egui::RichText::new(icons::ICON_TERMINAL.codepoint).small();
                        let text = if terminal_visible {
                            text.color(super::style::tone_color(ui.ctx(), super::style::Tone::Info))
                        } else {
                            text
                        };
                        if ui
                            .add(egui::Button::new(text).frame(false))
                            .on_hover_text("Toggle terminal")
                            .clicked()
                        {
                            toggle_terminal = true;
                        }
                    }
                });
            });
        });
    if toggle_tasks {
        t.show_tasks_popup = !t.show_tasks_popup;
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    if toggle_terminal {
        super::terminal_ui::toggle(t);
    }
    if toggle_notes {
        toggle_notification_center(t);
    }
    if toggle_vim {
        crate::editor::vim_input::toggle(t);
    }
    if open_home {
        crate::editor::execute_command(t, "Project: Home");
    }
    if let Some((project_id, env)) = select_env {
        super::project_ui::set_active_env(t, &project_id, &env);
    }
    render_popups(t, root_ui.ctx());
}

/// Buka/tutup jendela Notifications; membukanya menandai semua terbaca.
pub(crate) fn toggle_notification_center(t: &mut Tabular) {
    t.show_notification_center = !t.show_notification_center;
    if t.show_notification_center {
        t.toasts.mark_all_read();
    }
}

fn render_popups(t: &mut Tabular, ctx: &egui::Context) {
    if t.show_notification_center {
        let mut open = true;
        egui::Window::new("Notifications")
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .default_width(420.0)
            .collapsible(false)
            .show_fit(ctx, |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    "Notifications",
                    &mut header_close,
                );
                if header_close {
                    open = false;
                }

                t.toasts.mark_all_read();
                super::notification_center::render_notification_center(t, ui);
            });
        t.show_notification_center = open;
    }
    if t.show_tasks_popup {
        let mut open = true;
        egui::Window::new("Background Tasks")
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .default_width(380.0)
            .collapsible(false)
            .show_fit(ctx, |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    "Background Tasks",
                    &mut header_close,
                );
                if header_close {
                    open = false;
                }
                render_task_list(t, ui)
            });
        t.show_tasks_popup = open;
    }
}

fn render_task_list(t: &mut Tabular, ui: &mut egui::Ui) {
    let now = std::time::Instant::now();
    let mut show = None;
    let mut cancel = None;
    if t.background_tasks.is_empty() {
        ui.weak("No background tasks.");
    }
    for task in t.background_tasks.tasks() {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(&task.title).strong());
                ui.small(task.status_line(now));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if task.is_running()
                    && task.owner.can_cancel()
                    && ui.small_button("Cancel").clicked()
                {
                    cancel = Some(task.id);
                }
                if task.owner.can_show() && ui.small_button("Show").clicked() {
                    show = Some(task.id);
                }
            });
        });
        ui.separator();
    }
    if let Some(id) = show {
        t.background_tasks.request_show(id);
    }
    if let Some(id) = cancel {
        t.background_tasks.request_cancel(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_tasks_label_counts_running() {
        assert_eq!(status_tasks_label(0), None);
        assert_eq!(status_tasks_label(1).as_deref(), Some("1 task running"));
        assert_eq!(status_tasks_label(3).as_deref(), Some("3 tasks running"));
    }

    #[test]
    fn status_context_label_formats() {
        assert_eq!(status_context_label(None, None), "No connection");
        assert_eq!(status_context_label(Some("pg"), None), "pg");
        assert_eq!(status_context_label(Some("pg"), Some("")), "pg");
        assert_eq!(status_context_label(Some("pg"), Some("shop")), "pg · shop");
    }
}
