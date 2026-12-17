//! Tombol akun (avatar) atau gear beserta popup akun & preferensi.
//!
//! Dipakai di grup kanan tab bar, atau di header terintegrasi macOS
//! (`app_menu::render_integrated_header`).

use eframe::egui;

use super::Tabular;
use crate::window_egui::device_profile::DeviceUiMetrics;

impl Tabular {
    /// Tombol Diagram, Integration Testing dan Security Audit project aktif,
    /// dipasang di samping avatar (layout kanan-ke-kiri: Diagram paling
    /// dekat ke avatar). Menyala saat tabnya aktif, berwarna aksen saat
    /// sedang berjalan.
    pub(crate) fn render_project_tool_buttons(
        &mut self,
        ui: &mut egui::Ui,
        metrics: &DeviceUiMetrics,
    ) {
        let size = if metrics.is_touch {
            [42.0, 38.0]
        } else {
            [28.0, 26.0]
        };
        let icon_size = if metrics.is_touch { 21.0 } else { 17.0 };
        // Rapat dengan avatar dan satu sama lain.
        ui.spacing_mut().item_spacing.x = if metrics.is_touch { 4.0 } else { 2.0 };
        // Padding kecil supaya lebar tombol tetap `size`, tidak melebar.
        ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
        let tab = self.query_tabs.get(self.active_tab_index);
        let it_active = tab.is_some_and(|t| t.integration_test_state.is_some());
        let dg_active = tab.is_some_and(|t| t.diagram_state.is_some());
        let sa_active = tab.is_some_and(|t| t.security_audit_state.is_some());
        let it_running = self.integration_tests.runs.values().any(|j| j.is_running());
        let sa_running = super::security_audit_ui::is_running(ui.ctx());

        let tool =
            |ui: &mut egui::Ui, icon: &egui_icons::MaterialIcon, active: bool, running: bool| {
                let accent = super::style::theme_accent(ui.ctx());
                let label = icon.rich_text().size(icon_size).color(if active {
                    egui::Color32::WHITE
                } else if running {
                    accent
                } else {
                    ui.visuals().text_color()
                });
                ui.add_sized(
                    size,
                    egui::Button::new(label)
                        .fill(if active {
                            accent
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .stroke(egui::Stroke::NONE)
                        .corner_radius(egui::CornerRadius::same(5)),
                )
            };

        if tool(ui, &egui_icons::icons::ICON_SCHEMA, dg_active, false)
            .on_hover_text("Database diagram of this project")
            .clicked()
        {
            self.open_project_diagram();
        }
        if tool(
            ui,
            &egui_icons::icons::ICON_FACT_CHECK,
            it_active,
            it_running,
        )
        .on_hover_text(if it_running {
            "Integration Testing (a run is in progress)"
        } else {
            "Integration Testing for this project"
        })
        .clicked()
        {
            super::integration_test_ui::open_for_active_project(self);
        }
        if tool(ui, &egui_icons::icons::ICON_SECURITY, sa_active, sa_running)
            .on_hover_text(if sa_running {
                "Security Audit (an audit is running)"
            } else {
                "Security Audit for this project"
            })
            .clicked()
        {
            let ctx = ui.ctx().clone();
            super::security_audit_ui::open_for_active_project(self, &ctx);
        }
    }

    /// Buka diagram database bawaan project aktif
    /// ([`crate::project::Project::default_diagram_target`]).
    fn open_project_diagram(&mut self) {
        super::project_ui::ensure_loaded(self);
        let Some(p) = super::project_ui::active(self).cloned() else {
            self.toasts
                .error("Select a project first: the diagram belongs to a project.".to_string());
            return;
        };
        match p.default_diagram_target(&self.connections) {
            Some((conn_id, db)) => self.open_database_diagram(conn_id, db),
            None => self.toasts.info(format!(
                "{} has no SQL connection with a default database. Set the database on one of its connections.",
                p.name
            )),
        }
    }

    /// Gambar tombol avatar (bila login) atau gear, dan popup menunya.
    pub(crate) fn render_account_button(&mut self, ui: &mut egui::Ui, metrics: &DeviceUiMetrics) {
        // 1. Gear menu or User Avatar button (Rightmost)
        let gear_bg = if self.show_settings_menu {
            if ui.visuals().dark_mode {
                egui::Color32::from_rgb(65, 65, 72)
            } else {
                egui::Color32::from_rgb(210, 210, 218)
            }
        } else {
            egui::Color32::TRANSPARENT
        };

        let gear_response = if let Some(ref account) = self.sync_account {
            let avatar_size = if metrics.is_touch { 32.0 } else { 24.0 };
            let btn_size = egui::vec2(
                if metrics.is_touch { 42.0 } else { 28.0 },
                if metrics.is_touch { 38.0 } else { 26.0 },
            );
            let (btn_rect, btn_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
            if btn_resp.hovered() || self.show_settings_menu {
                ui.painter()
                    .rect_filled(btn_rect, egui::CornerRadius::same(5), gear_bg);
            }
            crate::sync::ui_login::paint_circular_avatar(
                ui.painter(),
                self,
                btn_rect.center(),
                avatar_size / 2.0,
                &account.email,
                if !self.profile_display_name_input.is_empty() {
                    Some(&self.profile_display_name_input)
                } else {
                    account.display_name.as_deref()
                },
                btn_resp.hovered(),
                ui.visuals().dark_mode,
            );
            let user_hint = account.display_name.as_deref().unwrap_or(&account.email);
            btn_resp.on_hover_text(format!("Account: {}", user_hint))
        } else {
            let gear_btn_size = if metrics.is_touch {
                [42.0, 38.0]
            } else {
                [28.0, 26.0]
            };
            let gear_icon_size = if metrics.is_touch { 18.0 } else { 14.0 };
            ui.add_sized(
                gear_btn_size,
                egui::Button::new(
                    egui_icons::icons::ICON_SETTINGS
                        .rich_text()
                        .size(gear_icon_size)
                        .color(ui.visuals().text_color()),
                )
                .fill(gear_bg)
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(5)),
            )
            .on_hover_text("Account & Preferences")
        };

        if gear_response.clicked() {
            gear_response.request_focus();
            self.show_settings_menu = !self.show_settings_menu;
        }

        // Popup area logic for gear / account menu
        if self.show_settings_menu {
            let menu_width = if metrics.is_touch { 260.0 } else { 220.0 };
            let mut menu_rect: Option<egui::Rect> = None;
            egui::Area::new(egui::Id::new("settings_gear_popup"))
                .order(egui::Order::Foreground)
                .fixed_pos(egui::pos2(
                    gear_response.rect.max.x - menu_width,
                    gear_response.rect.max.y + 4.0,
                ))
                .show(ui.ctx(), |ui| {
                    let dark = ui.visuals().dark_mode;
                    let frame_bg = if dark {
                        egui::Color32::from_rgb(28, 30, 36)
                    } else {
                        egui::Color32::from_rgb(255, 255, 255)
                    };
                    let border_color = if dark {
                        egui::Color32::from_rgb(52, 56, 68)
                    } else {
                        egui::Color32::from_rgb(218, 222, 232)
                    };

                    let frame = egui::Frame::popup(ui.style())
                        .fill(frame_bg)
                        .stroke(egui::Stroke::new(1.0, border_color))
                        .corner_radius(egui::CornerRadius::same(8))
                        .inner_margin(egui::Margin::symmetric(8, 8));

                    frame.show(ui, |ui| {
                        ui.set_width(menu_width - 16.0);
                        ui.spacing_mut().item_spacing.y = 3.0;

                        let draw_menu_item = |ui: &mut egui::Ui,
                                              icon: &str,
                                              label: &str,
                                              shortcut: Option<&str>|
                         -> bool {
                            let item_height = if metrics.is_touch { 44.0 } else { 32.0 };
                            let item_width = ui.available_width();
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(item_width, item_height),
                                egui::Sense::click(),
                            );

                            let is_hovered = resp.hovered();
                            let bg_color = if is_hovered {
                                if dark {
                                    egui::Color32::from_rgb(46, 52, 64)
                                } else {
                                    egui::Color32::from_rgb(234, 238, 246)
                                }
                            } else {
                                egui::Color32::TRANSPARENT
                            };

                            let text_color = if is_hovered {
                                if dark {
                                    egui::Color32::WHITE
                                } else {
                                    egui::Color32::from_rgb(15, 15, 20)
                                }
                            } else {
                                ui.visuals().text_color()
                            };

                            ui.painter()
                                .rect_filled(rect, egui::CornerRadius::same(6), bg_color);

                            // Draw Icon
                            let icon_size = if metrics.is_touch { 18.0 } else { 14.0 };
                            let icon_area = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 10.0, rect.top()),
                                egui::vec2(24.0, rect.height()),
                            );
                            ui.painter().text(
                                icon_area.left_center(),
                                egui::Align2::LEFT_CENTER,
                                icon,
                                egui::FontId::proportional(icon_size),
                                text_color,
                            );

                            // Draw Label
                            let label_size = if metrics.is_touch { 16.0 } else { 13.0 };
                            let text_area = egui::Rect::from_min_size(
                                egui::pos2(rect.left() + 34.0, rect.top()),
                                egui::vec2(rect.width() - 40.0, rect.height()),
                            );
                            ui.painter().text(
                                text_area.left_center(),
                                egui::Align2::LEFT_CENTER,
                                label,
                                egui::FontId::proportional(label_size),
                                text_color,
                            );

                            // Draw Shortcut label (if any)
                            if let Some(sc) = shortcut {
                                let sc_color = if dark {
                                    egui::Color32::from_rgb(130, 135, 150)
                                } else {
                                    egui::Color32::from_rgb(140, 145, 160)
                                };
                                ui.painter().text(
                                    rect.right_center() - egui::vec2(10.0, 0.0),
                                    egui::Align2::RIGHT_CENTER,
                                    sc,
                                    egui::FontId::proportional(11.5),
                                    sc_color,
                                );
                            }

                            resp.clicked()
                        };

                        let sep_color = if dark {
                            egui::Color32::from_rgb(45, 48, 58)
                        } else {
                            egui::Color32::from_rgb(225, 230, 238)
                        };
                        let draw_menu_sep = |ui: &mut egui::Ui| {
                            ui.add_space(3.0);
                            let cursor_y = ui.cursor().top();
                            let rect_width = ui.available_width();
                            ui.painter().hline(
                                ui.cursor().left()..=(ui.cursor().left() + rect_width),
                                cursor_y,
                                egui::Stroke::new(1.0, sep_color),
                            );
                            ui.add_space(4.0);
                        };

                        // Logged in user header / quick profile card
                        if let Some(ref account) = self.sync_account.clone() {
                            let card_height = if metrics.is_touch { 52.0 } else { 44.0 };
                            let (card_rect, card_resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), card_height),
                                egui::Sense::click(),
                            );
                            let is_card_hovered = card_resp.hovered();
                            let card_bg = if is_card_hovered {
                                if dark {
                                    egui::Color32::from_rgb(46, 52, 64)
                                } else {
                                    egui::Color32::from_rgb(234, 238, 246)
                                }
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            ui.painter().rect_filled(
                                card_rect,
                                egui::CornerRadius::same(6),
                                card_bg,
                            );

                            let av_size = 30.0;
                            let av_center =
                                egui::pos2(card_rect.left() + 20.0, card_rect.center().y);
                            crate::sync::ui_login::paint_circular_avatar(
                                ui.painter(),
                                self,
                                av_center,
                                av_size / 2.0,
                                &account.email,
                                if !self.profile_display_name_input.is_empty() {
                                    Some(&self.profile_display_name_input)
                                } else {
                                    account.display_name.as_deref()
                                },
                                is_card_hovered,
                                dark,
                            );

                            let name_text = if !self.profile_display_name_input.is_empty() {
                                &self.profile_display_name_input
                            } else {
                                account.display_name.as_deref().unwrap_or(&account.email)
                            };
                            let text_area = egui::Rect::from_min_size(
                                egui::pos2(card_rect.left() + 42.0, card_rect.top() + 6.0),
                                egui::vec2(card_rect.width() - 46.0, card_rect.height() - 12.0),
                            );
                            ui.painter().text(
                                text_area.left_top(),
                                egui::Align2::LEFT_TOP,
                                name_text,
                                egui::FontId::proportional(12.5),
                                if dark {
                                    egui::Color32::WHITE
                                } else {
                                    egui::Color32::from_rgb(15, 15, 20)
                                },
                            );
                            ui.painter().text(
                                text_area.left_bottom(),
                                egui::Align2::LEFT_BOTTOM,
                                &account.email,
                                egui::FontId::proportional(10.5),
                                ui.visuals().weak_text_color(),
                            );

                            if card_resp.clicked() {
                                crate::sync::ui_login::open_account_dialog(self);
                                self.show_settings_menu = false;
                            }

                            if draw_menu_item(
                                ui,
                                egui_icons::icons::ICON_ACCOUNT_CIRCLE.codepoint,
                                "Account & Profile",
                                None,
                            ) {
                                crate::sync::ui_login::open_account_dialog(self);
                                self.show_settings_menu = false;
                            }
                        } else {
                            if draw_menu_item(
                                ui,
                                egui_icons::icons::ICON_ACCOUNT_CIRCLE.codepoint,
                                "Sign In / Account",
                                None,
                            ) {
                                crate::sync::ui_login::open_account_dialog(self);
                                self.show_settings_menu = false;
                            }
                        }

                        if draw_menu_item(
                            ui,
                            egui_icons::icons::ICON_SETTINGS.codepoint,
                            "Preferences…",
                            Some(&self.keymap.label(crate::keymap::Action::OpenSettings)),
                        ) {
                            self.show_settings_window = true;
                            self.show_settings_menu = false;
                        }

                        // File, Tools, dan Help kini ada di menu bar; gear
                        // hanya untuk akun dan preferensi.
                        if self.sync_account.is_some() {
                            draw_menu_sep(ui);
                            if draw_menu_item(
                                ui,
                                egui_icons::icons::ICON_LOGOUT.codepoint,
                                "Sign Out",
                                None,
                            ) {
                                crate::sync::ui_login::do_logout(self);
                                self.show_settings_menu = false;
                            }
                        }

                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            self.show_settings_menu = false;
                        }
                        menu_rect = Some(ui.min_rect());
                    });
                });
            if self.show_settings_menu {
                let clicked_outside = ui.ctx().input(|i| i.pointer.any_click())
                    && menu_rect
                        .map(|r| !r.contains(ui.ctx().pointer_latest_pos().unwrap_or(r.center())))
                        .unwrap_or(false)
                    && !gear_response.clicked();
                if clicked_outside {
                    self.show_settings_menu = false;
                }
            }
        }
    }
}
