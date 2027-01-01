use crate::window_egui::style::WindowFit as _;
use crate::{connection, data_table, editor, models, query_tools};
use eframe::egui;
use log::debug;

impl super::Tabular {
    pub fn render_bottom_right_dock(
        &mut self,
        ctx: &egui::Context,
        rendered_http: bool,
        rendered_redis_browser: bool,
    ) {
        let executed = self
            .query_tabs
            .get(self.active_tab_index)
            .map(|t| t.has_executed_query)
            .unwrap_or(false);
        let has_headers = !self.current_table_headers.is_empty();
        let has_message = !self.query_message.is_empty();
        let has_lint = !self.lint_messages.is_empty();
        if rendered_http
            || rendered_redis_browser
            || super::device_profile::pane_covered(ctx)
            || (!executed && !has_headers && !has_message && !has_lint)
        {
            return;
        }

        // Auto-hide timer check for Query Message toast (error does not auto-hide, success hides after 5s)
        let mut msg_hovered = false;
        if self.show_message_panel
            && has_message
            && !self.query_message_is_error
            && let Some(shown_at) = self.message_shown_at
            && shown_at.elapsed() < std::time::Duration::from_millis(5000)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }

        // Ponsel: hasil sukses sudah terlihat di grid dan baris statusnya.
        let covers_grid = super::device_profile::phone(ctx) && has_headers && !self.query_message_is_error
                // Dibuka sendiri oleh pengguna: tetap tampil.
                && self.message_shown_at.is_some();
        let is_msg_open = self.show_message_panel && has_message && !covers_grid;
        let is_lint_open = self.show_lint_panel && has_lint;

        if !is_msg_open && !is_lint_open {
            return;
        }

        let mut close_msg_toast = false;
        let mut close_lint_toast = false;
        let mut format_clicked = false;
        let toast_width = 380.0_f32.min(ctx.content_rect().width() - 48.0);

        // 1. COMPACT MESSAGE TOAST PILL (Anchored at RIGHT_BOTTOM with subtle slide-up animation)
        if is_msg_open {
            let msg_anim =
                ctx.animate_value_with_time(egui::Id::new("toast_msg_slide_anim"), 1.0, 0.16);
            let eased_anim = super::style::ease_out_cubic(msg_anim);
            let y_offset =
                -44.0 + (1.0 - eased_anim) * 20.0 - super::device_profile::bottom_inset(ctx);

            let area_resp = egui::Area::new(egui::Id::new("message_toast_overlay"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-10.0 - self.split_inset, y_offset))
                .show(ctx, |ui| {
                    let container_fill = if ctx.global_style().visuals.dark_mode {
                        egui::Color32::from_rgba_premultiplied(24, 26, 32, 240)
                    } else {
                        egui::Color32::from_rgba_premultiplied(250, 250, 254, 240)
                    };
                    let stroke_color = if self.query_message_is_error {
                        super::style::theme_danger(ctx)
                    } else {
                        super::style::theme_accent(ctx).linear_multiply(0.5)
                    };
                    let container_stroke = egui::Stroke::new(1.0, stroke_color);

                    egui::Frame::new()
                        .fill(container_fill)
                        .stroke(container_stroke)
                        .corner_radius(egui::CornerRadius::same(7u8))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .shadow(egui::Shadow {
                            offset: [0, 2],
                            blur: 8,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(90),
                        })
                        .show(ui, |ui| {
                            ui.set_max_width(460.0_f32.min(ctx.content_rect().width() - 48.0));
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;

                                // Header row: Badge, Duration, and Action Buttons
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;

                                    if self.query_message_is_error {
                                        ui.label(
                                            egui::RichText::new(egui_icons::icons::ICON_ERROR.codepoint)
                                                .color(super::style::theme_danger(ctx))
                                                .size(13.0),
                                        );
                                        let badge_bg = super::style::theme_danger(ctx).linear_multiply(0.2);
                                        let badge_fg = super::style::theme_danger(ctx);
                                        egui::Frame::new()
                                            .fill(badge_bg)
                                            .corner_radius(3.0)
                                            .inner_margin(egui::Margin::symmetric(5, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new("ERROR")
                                                        .color(badge_fg)
                                                        .size(10.5)
                                                        .strong(),
                                                );
                                            });
                                    } else {
                                        ui.label(egui::RichText::new(egui_icons::icons::ICON_BOLT.codepoint).size(13.0));
                                        let badge_bg = super::style::theme_accent(ctx).linear_multiply(0.2);
                                        let badge_fg = super::style::theme_accent(ctx);
                                        egui::Frame::new()
                                            .fill(badge_bg)
                                            .corner_radius(3.0)
                                            .inner_margin(egui::Margin::symmetric(5, 1))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new(self.last_statement_type.as_str())
                                                        .color(badge_fg)
                                                        .size(10.5)
                                                        .strong(),
                                                );
                                            });

                                        if self.last_execution_duration_ms > 0 {
                                            let dur_text = format!(
                                                "{} {}",
                                                egui_icons::icons::ICON_TIMER.codepoint,
                                                super::query_jobs::format_duration_human(
                                                    self.last_execution_duration_ms
                                                )
                                            );
                                            ui.label(egui::RichText::new(dur_text).size(11.0).weak());
                                        }
                                    }

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        if super::style::render_close_icon_button(ui)
                                            .on_hover_text("Close")
                                            .clicked()
                                        {
                                            close_msg_toast = true;
                                        }
                                        if super::ai_fix::can_fix(self)
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new(format!(
                                                            "{} Fix with AI",
                                                            egui_icons::icons::ICON_AUTO_FIX_HIGH.codepoint
                                                        ))
                                                        .size(11.0),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(
                                                    "Ask AI for a corrected statement and review it as a diff before applying",
                                                )
                                                .clicked()
                                        {
                                            super::ai_fix::start_fix(self);
                                        }
                                        if self.query_message_is_error
                                            && self.error_location_in_editor().is_some()
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new(format!(
                                                            "{} Go to error",
                                                            egui_icons::icons::ICON_MY_LOCATION.codepoint
                                                        ))
                                                        .size(11.0),
                                                    )
                                                    .frame(false),
                                                )
                                                .on_hover_text(
                                                    "Move the cursor to where the database reported the error",
                                                )
                                                .clicked()
                                        {
                                            self.jump_to_error_location();
                                        }
                                        if ui
                                            .add(
                                                egui::Button::new(
                                                    egui::RichText::new(egui_icons::icons::ICON_CONTENT_COPY.codepoint)
                                                        .size(12.0)
                                                        .weak(),
                                                )
                                                .frame(false),
                                            )
                                            .on_hover_text("Copy message and executed SQL")
                                            .clicked()
                                        {
                                            let mut text_to_copy = self.query_message.clone();
                                            if !self.last_executed_sql.is_empty() {
                                                text_to_copy.push_str("\n\n-- Executed SQL:\n");
                                                text_to_copy.push_str(&self.last_executed_sql);
                                            }
                                            ui.ctx().copy_text(text_to_copy);
                                        }
                                    });
                                });

                                // Message body text
                                let text_color = if self.query_message_is_error {
                                    super::style::theme_danger(ctx)
                                } else {
                                    ui.visuals().text_color()
                                };
                                ui.label(
                                    egui::RichText::new(&self.query_message)
                                        .color(text_color)
                                        .size(11.5),
                                );

                                // SQL preview snippet (1-line truncated)
                                if !self.last_executed_sql.is_empty() {
                                    let one_line = self
                                        .last_executed_sql
                                        .lines()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty() && !s.starts_with("--"))
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    let snippet = if one_line.len() > 80 {
                                        format!("{}...", &one_line[..80])
                                    } else {
                                        one_line
                                    };
                                    egui::Frame::new()
                                        .fill(if ctx.global_style().visuals.dark_mode {
                                            egui::Color32::from_rgb(18, 20, 26)
                                        } else {
                                            egui::Color32::from_rgb(240, 242, 246)
                                        })
                                        .corner_radius(3.0)
                                        .inner_margin(egui::Margin::symmetric(6, 3))
                                        .show(ui, |ui| {
                                            ui.label(
                                                egui::RichText::new(snippet)
                                                    .monospace()
                                                    .size(10.5)
                                                    .weak(),
                                            );
                                        });
                                }
                            });
                        });
                });

            let h = area_resp.response.rect.height();
            self.message_panel_height = h;
            if area_resp.response.hovered() {
                msg_hovered = true;
            }
        }

        // 2. LINT DETAIL TOAST CARD (Positioned right above Message Toast if Message Toast is open)
        if is_lint_open {
            let lint_y_offset = if is_msg_open {
                -44.0 - self.message_panel_height.max(30.0) - 6.0
            } else {
                -44.0
            };

            egui::Area::new(egui::Id::new("lint_toast_overlay"))
                .order(egui::Order::Foreground)
                .anchor(
                    egui::Align2::RIGHT_BOTTOM,
                    egui::vec2(
                        -8.0 - self.split_inset,
                        lint_y_offset - super::device_profile::bottom_inset(ctx),
                    ),
                )
                .show(ctx, |ui| {
                    let container_fill = if ctx.global_style().visuals.dark_mode {
                        egui::Color32::from_rgb(30, 31, 36)
                    } else {
                        egui::Color32::from_rgb(255, 250, 245)
                    };
                    let container_stroke = egui::Stroke::new(1.0, super::style::theme_warning(ctx));

                    egui::Frame::new()
                        .fill(container_fill)
                        .stroke(container_stroke)
                        .corner_radius(egui::CornerRadius::same(10u8))
                        .inner_margin(egui::Margin::symmetric(10, 8))
                        .shadow(egui::Shadow {
                            offset: [0, 4],
                            blur: 10,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(100),
                        })
                        .show(ui, |ui| {
                            ui.set_min_width(toast_width);
                            ui.set_max_width(toast_width);
                            ui.vertical(|ui| {
                                let count = self.lint_messages.len();
                                let plural = if count == 1 { "" } else { "s" };
                                let warning_color = super::style::theme_warning(ctx);

                                // Header row with title & close button (X) aligned right
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{} Lint Detail{} ({})",
                                            egui_icons::icons::ICON_WARNING.codepoint,
                                            plural,
                                            count
                                        ))
                                        .color(warning_color)
                                        .strong(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.spacing_mut().item_spacing.x = 0.0;
                                            if super::style::render_close_icon_button(ui).clicked()
                                            {
                                                close_lint_toast = true;
                                            }
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(4.0);

                                // Actions bar inside toast
                                ui.horizontal(|ui| {
                                    ui.checkbox(&mut self.auto_format_on_execute, "Auto-format");
                                    if ui
                                        .button(format!(
                                            "{} Format now",
                                            egui_icons::icons::ICON_AUTO_AWESOME.codepoint
                                        ))
                                        .clicked()
                                    {
                                        format_clicked = true;
                                    }
                                });

                                ui.add_space(4.0);

                                // Scrollable list of lint messages
                                egui::ScrollArea::vertical()
                                    .max_height(180.0)
                                    .show(ui, |ui| {
                                        for msg in &self.lint_messages {
                                            let (icon, color) = match msg.severity {
                                                query_tools::LintSeverity::Info => (
                                                    egui_icons::icons::ICON_INFO.codepoint,
                                                    super::style::theme_info(ui.ctx()),
                                                ),
                                                query_tools::LintSeverity::Warning => (
                                                    egui_icons::icons::ICON_WARNING.codepoint,
                                                    super::style::theme_warning(ui.ctx()),
                                                ),
                                                query_tools::LintSeverity::Error => (
                                                    egui_icons::icons::ICON_BLOCK.codepoint,
                                                    super::style::theme_danger(ui.ctx()),
                                                ),
                                            };

                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new(icon).color(color).strong(),
                                                );
                                                ui.label(egui::RichText::new(&msg.message).small());
                                            });

                                            if let Some(hint) = &msg.hint {
                                                ui.label(
                                                    egui::RichText::new(hint)
                                                        .small()
                                                        .italics()
                                                        .weak(),
                                                );
                                            }

                                            if let Some(fix) = &msg.fix {
                                                ui.horizontal(|ui| {
                                                    ui.add(
                                                        egui::Label::new(
                                                            egui::RichText::new(fix)
                                                                .small()
                                                                .family(
                                                                    egui::FontFamily::Monospace,
                                                                ),
                                                        )
                                                        .truncate(),
                                                    );
                                                    if ui.small_button("Copy SQL").clicked() {
                                                        ui.ctx().copy_text(fix.clone());
                                                    }
                                                });
                                            }

                                            if let Some(span) = &msg.span {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "range {}..{}",
                                                        span.start, span.end
                                                    ))
                                                    .small()
                                                    .weak(),
                                                );
                                            }

                                            ui.add_space(4.0);
                                        }
                                    });
                            });
                        });
                });
        }

        // 5-second auto-hide check for Message Toast (error toasts stay until manually dismissed)
        if is_msg_open
            && !msg_hovered
            && !self.query_message_is_error
            && let Some(shown_at) = self.message_shown_at
            && shown_at.elapsed() >= std::time::Duration::from_millis(5000)
        {
            close_msg_toast = true;
        }

        if close_msg_toast {
            self.show_message_panel = false;
            self.message_shown_at = None;
        }

        if close_lint_toast {
            self.show_lint_panel = false;
        }

        if format_clicked
            && let Some(formatted) = query_tools::format_sql(&self.editor.text)
            && formatted != self.editor.text
        {
            self.editor.set_text(formatted.clone());
            let new_len = self.editor.text.len();
            self.cursor_position = new_len;
            self.multi_selection.clear();
            self.multi_selection.add_collapsed(self.cursor_position);
            self.last_editor_text = self.editor.text.clone();
            self.lint_messages = if self.live_diagnostics && self.live_lints {
                Vec::new()
            } else {
                query_tools::lint_sql(&self.editor.text)
            };
            if self.lint_messages.is_empty() {
                self.show_lint_panel = false;
            }
            self.editor_focus_boost_frames = self.editor_focus_boost_frames.max(4);
            self.pending_cursor_set = Some(self.cursor_position);
        }
    }
    pub fn render_replication_dialog(&mut self, ctx: &egui::Context) {
        if !self.show_add_replication_dialog {
            return;
        }

        let mut open = true;
        let mut close_dialog = false;
        let mut start_replication = false;
        let mut source_id_to_start = None;
        let mut target_id_for_start = 0;
        let mut repl_user_to_start = String::new();
        let mut repl_pass_to_start = String::new();

        let mut source_candidates = Vec::new();

        // Extract candidates to avoid borrowing self inside closure
        // Only include connections that have an active pool
        if let Some(state) = &self.replication_dialog {
            log::debug!(
                "[REPLICATION] Building source candidates for target_id: {}",
                state.target_connection_id
            );
            log::debug!(
                "[REPLICATION] Total connections: {}",
                self.connections.len()
            );
            log::debug!(
                "[REPLICATION] Active pools: {}",
                self.connection_pools.len()
            );

            for conn in &self.connections {
                if let Some(conn_id) = conn.id {
                    let is_target = conn_id == state.target_connection_id;
                    let is_mysql = conn.connection_type == models::enums::DatabaseType::MySQL;
                    let has_pool = self.connection_pools.contains_key(&conn_id);

                    log::debug!(
                        "[REPLICATION] Conn '{}' (id={}): is_target={}, is_mysql={}, has_pool={}",
                        conn.name,
                        conn_id,
                        is_target,
                        is_mysql,
                        has_pool
                    );

                    if !is_target && is_mysql && has_pool {
                        source_candidates.push((Some(conn_id), conn.display_name()));
                        log::debug!(
                            "[REPLICATION] Added '{}' to candidates",
                            conn.display_name()
                        );
                    }
                }
            }
            source_candidates.sort_by_key(|a| a.1.to_lowercase());

            log::debug!(
                "[REPLICATION] Total source candidates: {}",
                source_candidates.len()
            );
        }

        crate::window_egui::style::render_modal_backdrop(ctx, "modal_replication_dialog", open);

        egui::Window::new("Setup Replication")
            .open(&mut open)
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show_fit(ctx, |ui| {
                crate::window_egui::style::render_modal_header(ui, "Setup Replication", &mut close_dialog);

                if let Some(state) = &mut self.replication_dialog {
                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label("Select the Master connection to replicate from:");

                        let current_source = state.source_connection_id;
                        let current_name = source_candidates.iter()
                            .find(|(id, _)| *id == current_source)
                            .map(|(_, name)| name.as_str())
                            .unwrap_or("Select Master...");

                        egui::ComboBox::from_id_salt("repl_master_combo")
                            .selected_text(current_name)
                            .show_ui(ui, |ui| {
                                for (id, name) in &source_candidates {
                                    let is_selected = current_source == *id;
                                    if ui.selectable_label(is_selected, name).clicked() {
                                        state.source_connection_id = *id;
                                        state.error = None;
                                    }
                                }
                            });

                        ui.add_space(8.0);
                        ui.label("Replication User (Optional - leave empty to use connection default):");
                        super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut state.replication_user),
                            f32::INFINITY,
                            None,
                        );

                        ui.add_space(8.0);
                        ui.label("Replication Password (Optional):");
                        super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut state.replication_password).password(true),
                            f32::INFINITY,
                            None,
                        );

                        if let Some(err) = &state.error {
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(err).color(super::style::theme_danger(ui.ctx())));
                        }
                    });

                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        let can_start = state.source_connection_id.is_some() && !state.is_executing;
                        if ui.add_enabled(can_start, egui::Button::new("Init & Start Replication")).clicked() {
                            if let Some(sid) = state.source_connection_id {
                                log::debug!("[REPLICATION] Button clicked! Setting state: is_executing=true, start_replication=true");
                                log::debug!("[REPLICATION] source_id (sid) = {:?}, target_id = {}", sid, state.target_connection_id);
                                state.is_executing = true;
                                start_replication = true;
                                source_id_to_start = Some(sid);
                                target_id_for_start = state.target_connection_id;
                                repl_user_to_start = state.replication_user.clone();
                                repl_pass_to_start = state.replication_password.clone();
                            } else {
                                log::error!("[REPLICATION] Button clicked but source_connection_id is None!");
                            }
                        }
                    });

                    if state.is_executing {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Setting up replication... please wait.");
                        });
                    }
                }
            });

        if !open || close_dialog {
            self.show_add_replication_dialog = false;
            self.replication_dialog = None;
        }

        if start_replication {
            log::debug!(
                "[REPLICATION] start_replication=true, source_id_to_start={:?}",
                source_id_to_start
            );
            if let Some(source_id) = source_id_to_start {
                let target_id = target_id_for_start;

                log::debug!(
                    "[REPLICATION] Starting replication setup task for source_id={}, target_id={}",
                    source_id,
                    target_id
                );

                let runtime = self.get_runtime();
                let (tx, rx) = std::sync::mpsc::channel();
                self.replication_setup_receiver = Some(rx);

                // Clone necessary data for async task
                // (No need to clone self, we have cloned configs)

                let source_config_opt = self
                    .connections
                    .iter()
                    .find(|c| c.id == Some(source_id))
                    .cloned();
                let target_config_opt = self
                    .connections
                    .iter()
                    .find(|c| c.id == Some(target_id))
                    .cloned();

                if let (Some(source_config), Some(target_config)) =
                    (source_config_opt, target_config_opt)
                {
                    runtime.spawn(async move {
                        log::debug!("[REPLICATION] Async task started");

                        // Helper to create pool manually since we can't easily use app-wide helpers here
                        async fn create_mysql_pool(
                            config: &models::structs::ConnectionConfig,
                        ) -> Result<sqlx::MySqlPool, String> {
                            let encoded_username = crate::modules::url_encode(&config.username);
                            let encoded_password = crate::modules::url_encode(&config.password);
                            let dsn = format!(
                                "mysql://{}:{}@{}:{}/{}",
                                encoded_username,
                                encoded_password,
                                config.host,
                                config.port,
                                config.database
                            );

                            sqlx::mysql::MySqlPoolOptions::new()
                                .max_connections(5)
                                .acquire_timeout(std::time::Duration::from_secs(5))
                                .connect(&dsn)
                                .await
                                .map_err(|e| e.to_string())
                        }

                        // Create pools on demand
                        let source_pool_res = create_mysql_pool(&source_config).await;
                        let target_pool_res = create_mysql_pool(&target_config).await;

                        match (source_pool_res, target_pool_res) {
                            (Ok(source_pool), Ok(target_pool)) => {
                                log::debug!(
                                    "[REPLICATION] Pools created successfully, running setup..."
                                );
                                let res = crate::driver_mysql::setup_replication(
                                    &source_pool,
                                    &target_pool,
                                    &source_config,
                                    repl_user_to_start,
                                    repl_pass_to_start,
                                )
                                .await;
                                let _ = tx.send(res);
                            }
                            (Err(e), _) => {
                                let _ = tx.send(Err(format!("Failed to connect to Master: {}", e)));
                            }
                            (_, Err(e)) => {
                                let _ =
                                    tx.send(Err(format!("Failed to connect to Replica: {}", e)));
                            }
                        }
                    });
                } else {
                    log::error!("[REPLICATION] Could not find config for source or target");
                }
            }
        }
    }
    pub fn render_messages_content(&mut self, ui: &mut egui::Ui) {
        let avail_h = ui.available_height();
        let footer_h = 44.0;
        let content_h = (avail_h - footer_h).max(40.0);

        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), content_h),
            egui::Layout::top_down(egui::Align::LEFT),
            |ui| {
                if self.query_message.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        ui.label(
                            egui::RichText::new("No messages")
                                .size(16.0)
                                .weak()
                        );
                    });
                    return;
                }

                // Full-height messages view
                egui::ScrollArea::vertical()
                    .id_salt("messages_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(12.0);

                        let (text_color, icon) = if self.query_message_is_error {
                            (super::style::theme_danger(ui.ctx()), "❌")
                        } else {
                            (super::style::theme_success(ui.ctx()), "👍")
                        };

                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                egui::RichText::new(icon)
                                    .size(20.0)
                                    .color(text_color)
                            );

                            ui.spacing_mut().item_spacing.x = 8.0;

                            // Sync display buffer with actual message if they differ
                            if self.query_message_display_buffer != self.query_message {
                                self.query_message_display_buffer = self.query_message.clone();
                            }

                            // Use TextEdit with persistent buffer for selection state
                            // Use absolute ID so we can check focus in copy handler
                            let message_text_id = egui::Id::new("tabular_message_text_edit_widget");
                            let output = egui::TextEdit::multiline(&mut self.query_message_display_buffer)
                                .id(message_text_id)
                                .desired_width(f32::INFINITY)
                                .text_color(text_color)
                                .font(egui::TextStyle::Body)
                                .frame(egui::Frame::NONE)
                                .interactive(true)
                                .show(ui);

                            // Request focus when clicked to ensure CMD+C works
                            if output.response.clicked() {
                                output.response.request_focus();
                            }

                            // Manual copy handling for CMD+C in message TextEdit
                            if output.response.has_focus() {
                                ui.input(|i| {
                                    let copy_event = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
                                    let key_combo = (i.modifiers.mac_cmd || i.modifiers.ctrl) && i.key_pressed(egui::Key::C);

                                    if copy_event || key_combo {
                                        // Get cursor range to find selected text
                                        if let Some(state) = egui::TextEdit::load_state(ui.ctx(), message_text_id)
                                            && let Some(cursor_range) = state.cursor.char_range() {
                                            let start = cursor_range.primary.index.0;
                                            let end = cursor_range.secondary.index.0;
                                            let (min, max) = if start < end { (start, end) } else { (end, start) };

                                            if min < max && max <= self.query_message_display_buffer.len() {
                                                let selected_text = &self.query_message_display_buffer[min..max];
                                                ui.ctx().copy_text(selected_text.to_string());
                                                debug!("📋 Copied selected text from message: {} chars", selected_text.len());
                                            }
                                        }
                                    }
                                });
                            }

                            // Context menu on right-click
                            output.response.context_menu(|ui| {
                                if ui.button("📋 Copy Text").clicked() {
                                    ui.ctx().copy_text(self.query_message.clone());
                                    ui.close();
                                }
                            });
                        });

                        ui.add_space(8.0);
                    });
            },
        );

        // Integrated footer bar matching data table pagination bar
        let bg_color = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(22, 22, 26)
        } else {
            egui::Color32::from_rgb(245, 245, 250)
        };
        let stroke_color = if ui.visuals().dark_mode {
            egui::Color32::from_rgb(45, 45, 50)
        } else {
            egui::Color32::from_rgb(215, 215, 220)
        };

        egui::Frame::new()
            .fill(bg_color)
            .stroke(egui::Stroke::new(1.0, stroke_color))
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.scope(|ui| {
                    let spacing = ui.spacing_mut();
                    spacing.item_spacing = egui::vec2(4.0, 2.0);
                    spacing.button_padding = egui::vec2(6.0, 3.0);
                    spacing.interact_size = egui::vec2(24.0, 22.0);

                    let style = ui.style_mut();
                    style.override_font_id =
                        Some(egui::FontId::new(12.5, egui::FontFamily::Proportional));
                    style.text_styles.insert(
                        egui::TextStyle::Body,
                        egui::FontId::new(12.5, egui::FontFamily::Proportional),
                    );
                    style.text_styles.insert(
                        egui::TextStyle::Button,
                        egui::FontId::new(12.5, egui::FontFamily::Proportional),
                    );

                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("💬 Query Execution Message")
                                .weak()
                                .small(),
                        );
                        data_table::render_footer_view_buttons(self, ui);
                    });
                });
            });
    }

    pub fn render_add_view_dialog(&mut self, ctx: &egui::Context) {
        let mut open = true;

        if self.show_add_view_dialog {
            let title = if self.edit_view_original_name.is_some() {
                "Edit Custom View"
            } else {
                "Add Custom View"
            };

            crate::window_egui::style::render_modal_backdrop(
                ctx,
                "modal_add_view_dialog",
                self.show_add_view_dialog,
            );
            let mut close_dialog = false;

            egui::Window::new(title)
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(true)
                .default_size([600.0, 400.0])
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .open(&mut open)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(ui, title, &mut close_dialog);

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label("Name:");
                        let name_response = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut self.new_view_name),
                            f32::INFINITY,
                            None,
                        );

                        // Request focus on the name field when dialog first opens
                        if ui.memory(|mem| mem.focused().is_none()) {
                            name_response.request_focus();
                        }

                        ui.add_space(8.0);
                        ui.label("SQL Query:");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.new_view_query)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .desired_rows(10),
                        );
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button("Save").clicked()
                            && !self.new_view_name.is_empty()
                            && !self.new_view_query.is_empty()
                            && let Some(conn_id) = self.new_view_connection_id
                        {
                            // Save logic
                            if let Some(conn_idx) =
                                self.connections.iter().position(|c| c.id == Some(conn_id))
                            {
                                let mut conn = self.connections[conn_idx].clone();
                                let new_view = models::structs::CustomView {
                                    name: self.new_view_name.clone(),
                                    query: self.new_view_query.clone(),
                                };

                                if let Some(original_name) = &self.edit_view_original_name {
                                    // Edit mode: find and update
                                    if let Some(view_idx) = conn
                                        .custom_views
                                        .iter()
                                        .position(|v| v.name == *original_name)
                                    {
                                        conn.custom_views[view_idx] = new_view;
                                    } else {
                                        // Should not happen normally, but treat as new if not found
                                        conn.custom_views.push(new_view);
                                    }
                                } else {
                                    // Add mode: append
                                    conn.custom_views.push(new_view);
                                }

                                // Optimistic: apply in memory right away and persist on
                                // the shared runtime; the result lands in
                                // custom_view_save_receiver (polled in app_impl).
                                self.connections[conn_idx] = conn.clone();
                                crate::sidebar_database::refresh_connections_tree(self);
                                crate::sidebar_database::update_connection_in_database_background(
                                    self, &conn,
                                );
                                self.show_add_view_dialog = false;
                            }
                        }
                    });
                });

            if close_dialog {
                open = false;
            }
        }

        if !open {
            self.show_add_view_dialog = false;
        }
    }

    /// Consolidated rendering of query editor with split results panel
    pub fn render_query_editor_with_split(
        &mut self,
        ui: &mut egui::Ui,
        context_id: &str, // "view_query" or "regular_query"
    ) {
        // Panel "Query Diagram" tampil sebagai split view di kanan editor.
        if super::query_insight::has_panel(self) {
            super::query_insight::render_split(self, ui, |app, ui| {
                app.render_query_editor_with_split_inner(ui, context_id)
            });
            return;
        }
        self.render_query_editor_with_split_inner(ui, context_id);
    }

    fn render_query_editor_with_split_inner(&mut self, ui: &mut egui::Ui, context_id: &str) {
        let avail = ui.available_height();
        let executed = self
            .query_tabs
            .get(self.active_tab_index)
            .map(|t| t.has_executed_query)
            .unwrap_or(false);
        let has_headers = !self.current_table_headers.is_empty();
        let has_message = !self.current_table_name.is_empty();
        // Di ponsel keyboard layar menyisakan ruang untuk satu hal saja: yang diketik.
        let phone = super::device_profile::phone(ui.ctx());
        let show_bottom = (has_headers || has_message || executed)
            && !(phone && crate::touch_input::keyboard_visible(ui.ctx()));
        let min_editor = if phone { 60.0 } else { 200.0 };
        // Baris tombol di atas keyboard sudah punya tombol Run.
        let hide_actions = phone && avail < 170.0;

        if show_bottom {
            self.table_split_ratio = self.table_split_ratio.clamp(0.05, 0.995);
        }

        let editor_h = if show_bottom {
            let mut h = avail * self.table_split_ratio;
            if has_headers {
                h = h.clamp(100.0, (avail - 50.0).max(100.0));
            } else {
                h = h.clamp(140.0, (avail - 30.0).max(140.0));
            }
            h
        } else {
            avail
        };

        egui::Frame::NONE
            .fill(if ui.visuals().dark_mode {
                egui::Color32::from_rgb(30, 30, 30)
            } else {
                egui::Color32::WHITE
            })
            .show(ui, |ui| {
                let editor_area_height = editor_h.max(min_editor);
                let mono_h = ui.text_style_height(&egui::TextStyle::Monospace).max(1.0);
                let rows = ((editor_area_height / mono_h).floor() as i32) as usize;
                self.advanced_editor.desired_rows = rows;

                let avail_w = (ui.available_width() - 4.0).max(0.0);
                let desired = egui::vec2(avail_w, editor_area_height);
                let (rect, _resp) = ui.allocate_exact_size(desired, egui::Sense::hover());
                let mut child_ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));

                egui::ScrollArea::vertical()
                    .id_salt(format!("query_editor_scroll_{}", context_id))
                    .auto_shrink([false, false])
                    .show(&mut child_ui, |ui| {
                        ui.set_min_width((avail_w - 4.0).max(0.0));
                        super::sql_file_watch::render_banner(self, ui);
                        editor::render_advanced_editor(self, ui);
                    });

                let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(ui.ctx(), self.ui_mode);
                let button_size = if metrics.is_touch { egui::vec2(44.0, 40.0) } else { egui::vec2(26.0, 24.0) };
                let icon_size = if metrics.is_touch { 18.0 } else { 12.0 };
                let _button_spacing = 2.0;
                let button_corner = if metrics.is_touch { 6_u8 } else { 2_u8 };
                let right_margin = 6.0; // Compact right margin to align closely with editor border
                let cluster_pos = egui::pos2(
                    rect.max.x - right_margin,
                    rect.max.y - 6.0,
                );
                let is_loading = self.query_execution_in_progress || self.pool_wait_in_progress;
                // Selama ada job di tab ini tombol Run menjadi Stop; saat hanya
                // menunggu koneksi (belum ada job) tetap jam pasir.
                let can_stop = is_loading && !self.active_tab_job_ids().is_empty();
                let play_text = if can_stop {
                    egui_icons::icons::ICON_STOP.rich_text().color(egui::Color32::WHITE).size(icon_size)
                } else if is_loading {
                    egui_icons::icons::ICON_HOURGLASS_EMPTY.rich_text().color(egui::Color32::WHITE).size(icon_size)
                } else {
                    egui_icons::icons::ICON_PLAY_ARROW.rich_text()
                        .color(egui::Color32::WHITE)
                        .size(icon_size)
                };
                let play_tooltip = if can_stop {
                    format!(
                        "Stop the running query and keep the rows already loaded ({})",
                        self.keymap.label(crate::keymap::Action::StopQuery)
                    )
                } else if is_loading {
                    "Connecting…".to_string()
                } else {
                    format!(
                        "Run the selection, or the statement at the cursor ({}). Right-click for more ways to run",
                        self.keymap.label(crate::keymap::Action::RunQuery)
                    )
                };

                let (tx_mode, tx_active) = self
                    .query_tabs
                    .get(self.active_tab_index)
                    .map(|t| (t.tx_mode, t.tx_active))
                    .unwrap_or((false, false));
                let grid_pending = self
                    .query_tabs
                    .get(self.active_tab_index)
                    .and_then(|t| self.jobs.tx_grid_pending.get(&t.id).copied())
                    .unwrap_or(0);

                let mut toggle_changed = false;
                let mut commit_clicked = false;
                let mut rollback_clicked = false;
                let mut execute_clicked = false;
                let mut stop_clicked = false;
                let mut run_variant: Option<&'static str> = None;
                let mut format_clicked = false;
                let mut explain_clicked = false;
                let mut review_clicked = false;
                let mut captured_selection_text = String::new();

                // Auto-execute if requested by the tab (e.g. Custom View opened)
                if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                    && tab.should_run_on_open
                {
                    execute_clicked = true;
                    tab.should_run_on_open = false;
                    self.query_execution_in_progress = true;
                }

                let pane_covered = super::device_profile::pane_covered(ui.ctx());
                if !self.show_settings_window && !pane_covered && !hide_actions {
                    egui::Area::new(egui::Id::new((format!("floating_query_actions_{}", context_id), self.active_tab_index)))
                        .order(egui::Order::Middle)
                        .pivot(egui::Align2::RIGHT_BOTTOM)
                        .fixed_pos(cluster_pos)
                        .show(ui.ctx(), |area_ui| {
                        let ctx = area_ui.ctx().clone();
                        let cluster_bg = if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(25, 25, 25)
                        } else {
                            egui::Color32::from_rgb(248, 248, 248)
                        };
                        let cluster_border = if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(80, 80, 80)
                        } else {
                            egui::Color32::from_rgb(200, 200, 200)
                        };

                        egui::Frame::new()
                            .fill(cluster_bg)
                            .stroke(egui::Stroke::new(1.0, cluster_border))
                            .corner_radius(egui::CornerRadius::same(6u8))
                            .inner_margin(egui::Margin::same(if metrics.is_touch { 4 } else { 3 }))
                            .show(area_ui, |ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(if metrics.is_touch { 4.0 } else { 3.0 }, 0.0);
                                ui.spacing_mut().button_padding = egui::vec2(if metrics.is_touch { 6.0 } else { 4.0 }, 0.0);
                                ui.spacing_mut().interact_size.y = button_size.y;

                                // Lebih lebar dari editor (ponsel, split sempit): digulir, tombol
                                // Run di ujung kanan tetap terlihat.
                                egui::ScrollArea::horizontal()
                                    .id_salt("query_actions_scroll")
                                    .max_width((rect.width() - 24.0).max(button_size.x))
                                    .scroll_bar_visibility(
                                        egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                    )
                                    .stick_to_right(true)
                                    .show(ui, |ui| {
                                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    let base_fill = if ui.visuals().dark_mode {
                                        egui::Color32::from_rgb(36, 36, 36)
                                    } else {
                                        egui::Color32::from_rgb(245, 245, 245)
                                    };
                                    let base_border = if ui.visuals().dark_mode {
                                        egui::Color32::from_rgb(90, 90, 90)
                                    } else {
                                        egui::Color32::from_rgb(190, 190, 190)
                                    };

                                    let draw_separator = |ui: &mut egui::Ui| {
                                        let sep_h = (button_size.y - 8.0).max(14.0);
                                        let (rect, _) = ui.allocate_exact_size(egui::vec2(1.0, sep_h), egui::Sense::hover());
                                        ui.painter().vline(rect.center().x, rect.y_range(), egui::Stroke::new(1.0, base_border));
                                    };

                                    if tx_mode {
                                        let mut mode = tx_mode;
                                        if ui
                                            .checkbox(&mut mode, "Manual commit")
                                            .on_hover_text(
                                                "Run statements in a transaction on a dedicated \
                                                 connection; nothing is committed until you press Commit",
                                            )
                                            .changed()
                                        {
                                            toggle_changed = true;
                                        }
                                        if tx_active {
                                            ui.colored_label(egui::Color32::from_rgb(255, 165, 0), "●")
                                                .on_hover_text("Transaction open (uncommitted)");
                                        }
                                        if grid_pending > 0 {
                                            ui.small(super::query_jobs::grid_pending_label(grid_pending))
                                                .on_hover_text("Commit or roll back to finish them");
                                        }
                                        if ui
                                            .add_enabled(tx_active, egui::Button::new("Commit").small())
                                            .clicked()
                                        {
                                            commit_clicked = true;
                                        }
                                        if ui
                                            .add_enabled(tx_active, egui::Button::new("Rollback").small())
                                            .clicked()
                                        {
                                            rollback_clicked = true;
                                        }
                                        ui.add_space(2.0);
                                        draw_separator(ui);
                                        ui.add_space(2.0);
                                    }

                                    // Touch tablet quick SQL keywords toolbar (ponsel: cukup baris tombol)
                                    if metrics.is_touch && !phone {
                                        let kw_list = ["SELECT ", "FROM ", "WHERE ", "* ", "; "];
                                        for kw in kw_list {
                                            let trimmed = kw.trim();
                                            let kw_btn = egui::Button::new(
                                                egui::RichText::new(trimmed).size(13.0).strong(),
                                            )
                                            .min_size(egui::vec2(0.0, button_size.y))
                                            .fill(base_fill)
                                            .stroke(egui::Stroke::new(1.0, base_border))
                                            .corner_radius(egui::CornerRadius::same(button_corner));

                                            let width = match trimmed {
                                                "*" | ";" => button_size.x,
                                                _ => 60.0,
                                            };

                                            if ui.add_sized([width, button_size.y], kw_btn).clicked() {
                                                let cur = self.cursor_position.min(self.editor.text.len());
                                                self.editor.apply_single_replace(cur..cur, kw);
                                                self.cursor_position += kw.len();
                                                self.editor.mark_text_modified();
                                            }
                                        }
                                        ui.add_space(4.0);
                                        draw_separator(ui);
                                        ui.add_space(4.0);
                                    }

                                    // Riwayat query: membuka panel geser dari kanan (`history_panel`).
                                    let history_open = self.show_history_panel;
                                    let history_button = egui::Button::new(
                                        egui_icons::icons::ICON_HISTORY.rich_text().size(icon_size).color(if history_open {
                                            egui::Color32::WHITE
                                        } else {
                                            ui.visuals().text_color()
                                        }),
                                    )
                                    .min_size(egui::vec2(button_size.x, button_size.y))
                                    .fill(if history_open { super::style::theme_accent(ui.ctx()) } else { base_fill })
                                    .stroke(egui::Stroke::new(1.0, base_border))
                                    .corner_radius(egui::CornerRadius::same(button_corner));
                                    if ui
                                        .add_sized(button_size, history_button)
                                        .on_hover_text(if history_open { "Close Query History" } else { "Query History" })
                                        .clicked()
                                    {
                                        crate::window_egui::history_panel::toggle(self);
                                    }

                                    ui.add_space(4.0);
                                    draw_separator(ui);
                                    ui.add_space(4.0);

                                    let format_button = egui::Button::new(egui_icons::icons::MDI_CODE_BRACES.rich_text().size(icon_size))
                                        .min_size(egui::vec2(button_size.x, button_size.y))
                                        .fill(base_fill)
                                        .stroke(egui::Stroke::new(1.0, base_border))
                                        .corner_radius(egui::CornerRadius::same(button_corner));
                                    if ui
                                        .add_sized(button_size, format_button)
                                        .on_hover_text(format!("Format SQL ({})", self.keymap.label(crate::keymap::Action::FormatSql)))
                                        .clicked()
                                    {
                                        format_clicked = true;
                                    }

                                    let explain_button = egui::Button::new(egui_icons::icons::ICON_INSIGHTS.rich_text().size(icon_size))
                                        .min_size(egui::vec2(button_size.x, button_size.y))
                                        .fill(base_fill)
                                        .stroke(egui::Stroke::new(1.0, base_border))
                                        .corner_radius(egui::CornerRadius::same(button_corner));
                                    if ui
                                        .add_sized(button_size, explain_button)
                                        .on_hover_text(format!("Explain Query Plan ({})", self.keymap.label(crate::keymap::Action::ExplainQuery)))
                                        .clicked()
                                    {
                                        explain_clicked = true;
                                    }

                                    let review_button = egui::Button::new(egui_icons::icons::ICON_RATE_REVIEW.rich_text().size(icon_size))
                                        .min_size(egui::vec2(button_size.x, button_size.y))
                                        .fill(base_fill)
                                        .stroke(egui::Stroke::new(1.0, base_border))
                                        .corner_radius(egui::CornerRadius::same(button_corner));
                                    if ui
                                        .add_sized(button_size, review_button)
                                        .on_hover_text("Review with AI: send the selection (or the statement at the cursor) to the AI Assistant")
                                        .clicked()
                                    {
                                        review_clicked = true;
                                    }

                                    ui.add_space(4.0);
                                    draw_separator(ui);
                                    ui.add_space(4.0);

                                    let exec_fill = if can_stop {
                                        super::style::tone_color(ui.ctx(), super::style::Tone::Danger)
                                    } else if is_loading {
                                        let t = (ui.input(|i| i.time) * 5.0).sin() as f32;
                                        let pulse = (t * 0.25 + 0.75).clamp(0.4, 1.0);
                                        ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                                        super::style::theme_accent(ui.ctx()).linear_multiply(pulse)
                                    } else {
                                        super::style::theme_accent(ui.ctx())
                                    };

                                    let execute_button = egui::Button::new(play_text.clone())
                                        .min_size(egui::vec2(button_size.x, button_size.y))
                                        .fill(exec_fill)
                                        .stroke(egui::Stroke::new(1.0, base_border))
                                        .corner_radius(egui::CornerRadius::same(button_corner));
                                    let execute_response = ui
                                        .add_sized(button_size, execute_button)
                                        .on_hover_text(play_tooltip);
                                    if !is_loading {
                                        execute_response.context_menu(|ui| {
                                            for (label, key, hint) in [
                                                ("Run Statement at Cursor", "Query: Run Statement at Cursor", "Ignore the selection"),
                                                ("Run All", "Query: Run All", "Run every statement in the editor"),
                                                ("Run Without Row Limit", "Query: Run Without Row Limit", "Keep up to 1,000,000 rows for this run"),
                                            ] {
                                                if ui.button(label).on_hover_text(hint).clicked() {
                                                    run_variant = Some(key);
                                                    ui.close();
                                                }
                                            }
                                        });
                                    }
                                    if execute_response.clicked() && can_stop {
                                        stop_clicked = true;
                                    }
                                    if execute_response.clicked()
                                        && !is_loading
                                    {
                                        let id = crate::editor::editor_widget_id(self);
                                        let mut direct_selected = String::new();
                                        if let Some(range) =
                                            crate::editor_state_adapter::EditorStateAdapter::get_range(&ctx, id)
                                        {
                                            let to_byte_index = |s: &str, char_idx: usize| -> usize {
                                                s.char_indices()
                                                    .map(|(b, _)| b)
                                                    .chain(std::iter::once(s.len()))
                                                    .nth(char_idx)
                                                    .unwrap_or(s.len())
                                            };
                                            let start_b = to_byte_index(&self.editor.text, range.start);
                                             let end_b = to_byte_index(&self.editor.text, range.end);
                                            if start_b < end_b && end_b <= self.editor.text.len() {
                                                direct_selected = self.editor.text[start_b..end_b].to_string();
                                            }
                                        }
                                        self.query_execution_in_progress = true;
                                        execute_clicked = true;
                                        captured_selection_text = if !direct_selected.is_empty() {
                                            direct_selected
                                        } else {
                                            self.selected_text.clone()
                                        };
                                    }
                                });
                                });
                            });
                    });
                }

                if toggle_changed
                    && let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                        tab.tx_mode = !tab.tx_mode;
                        if !tab.tx_mode {
                            if let Some(s) = tab.session.take() {
                                s.close();
                            }
                            tab.tx_active = false;
                        }
                    }
                if commit_clicked {
                    editor::send_session_tx_command(self, true);
                }
                if rollback_clicked {
                    editor::send_session_tx_command(self, false);
                }

                if stop_clicked && self.halt_active_tab_jobs() == 0 {
                    self.toasts.info("No running query to stop in this tab");
                }
                if let Some(key) = run_variant {
                    self.is_table_browse_mode = false;
                    let _ = super::app_menu::run_extra_command(self, key);
                    ui.ctx().request_repaint();
                }
                if execute_clicked {
                    self.is_table_browse_mode = false;
                    self.extend_query_icon_hold();
                    editor::execute_query_with_text(self, captured_selection_text);
                    ui.ctx().memory_mut(|m| m.request_focus(egui::Id::new("sql_editor")));
                    ui.ctx().request_repaint();
                }

                if format_clicked {
                    editor::reformat_current_sql(self, ui);
                    ui.ctx().memory_mut(|m| m.request_focus(egui::Id::new("sql_editor")));
                    ui.ctx().request_repaint();
                }

                if review_clicked {
                    let id = egui::Id::new("sql_editor");
                    let mut direct_selected = String::new();
                    if let Some(range) =
                        crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                    {
                        let to_byte_index = |s: &str, char_idx: usize| -> usize {
                            s.char_indices()
                                .map(|(b, _)| b)
                                .chain(std::iter::once(s.len()))
                                .nth(char_idx)
                                .unwrap_or(s.len())
                        };
                        let start_b = to_byte_index(&self.editor.text, range.start);
                        let end_b = to_byte_index(&self.editor.text, range.end);
                        if start_b < end_b && end_b <= self.editor.text.len() {
                            direct_selected = self.editor.text[start_b..end_b].to_string();
                        }
                    }
                    let captured = if !direct_selected.is_empty() {
                        direct_selected
                    } else {
                        self.selected_text.clone()
                    };
                    editor::ai_review_sql(self, captured);
                    ui.ctx().request_repaint();
                }

                if explain_clicked {
                    let id = egui::Id::new("sql_editor");
                    let mut direct_selected = String::new();
                    if let Some(range) =
                        crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id)
                    {
                        let to_byte_index = |s: &str, char_idx: usize| -> usize {
                            s.char_indices()
                                .map(|(b, _)| b)
                                .chain(std::iter::once(s.len()))
                                .nth(char_idx)
                                .unwrap_or(s.len())
                        };
                        let start_b = to_byte_index(&self.editor.text, range.start);
                        let end_b = to_byte_index(&self.editor.text, range.end);
                        if start_b < end_b && end_b <= self.editor.text.len() {
                            direct_selected = self.editor.text[start_b..end_b].to_string();
                        }
                    }
                    let captured = if !direct_selected.is_empty() {
                        direct_selected
                    } else {
                        self.selected_text.clone()
                    };
                    editor::explain_current_query(self, captured);
                    ui.ctx().request_repaint();
                }

                // Inline AI loading indicator (shown below the format/run buttons while AI is working)
                if self.ai_inline_receiver.is_some() && !self.show_settings_window && !pane_covered {
                    let ai_indicator_pos = egui::pos2(
                        cluster_pos.x - 120.0,
                        cluster_pos.y + button_size.y + 4.0,
                    );
                    egui::Area::new(egui::Id::new((format!("ai_inline_loading_{}", context_id), self.active_tab_index)))
                        .order(egui::Order::Middle)
                        .fixed_pos(ai_indicator_pos)
                        .show(ui.ctx(), |area_ui| {
                            egui::Frame::new()
                                .fill(egui::Color32::from_rgba_unmultiplied(20, 18, 40, 220))
                                .corner_radius(egui::CornerRadius::same(6))
                                .inner_margin(egui::Margin::symmetric(4, 2))
                                .show(area_ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spinner();
                                        ui.label(
                                            egui::RichText::new("AI thinking…")
                                                .color(egui::Color32::from_rgb(190, 170, 255))
                                                .size(10.0),
                                        );
                                    });
                                });
                        });
                    ui.ctx().request_repaint();
                }

                // Keyboard shortcut: Run (Cmd/Ctrl + Enter)
                if crate::keymap::consume(ui.ctx(), &self.keymap, crate::keymap::Action::RunQuery) {
                    let has_q = if !self.selected_text.trim().is_empty() {
                        true
                    } else {
                        let cq = editor::extract_query_from_cursor(self);
                        !cq.trim().is_empty() || !self.editor.text.trim().is_empty()
                    };
                    if has_q {
                        let id = egui::Id::new("sql_editor");
                        let mut direct_selected = String::new();
                        if let Some(range) = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id) {
                            let to_byte_index = |s: &str, char_idx: usize| -> usize {
                                s.char_indices().map(|(b, _)| b).chain(std::iter::once(s.len())).nth(char_idx).unwrap_or(s.len())
                            };
                            let start_b = to_byte_index(&self.editor.text, range.start);
                            let end_b = to_byte_index(&self.editor.text, range.end);
                            if start_b < end_b && end_b <= self.editor.text.len() {
                                direct_selected = self.editor.text[start_b..end_b].to_string();
                            }
                        }
                        self.extend_query_icon_hold();
                        let captured_selection = if !direct_selected.is_empty() {
                            direct_selected
                        } else {
                            self.selected_text.clone()
                        };
                        editor::execute_query_with_text(self, captured_selection);
                    }
                }

                // Keyboard shortcut: Explain (Cmd/Ctrl + Shift + E)
                if crate::keymap::consume(ui.ctx(), &self.keymap, crate::keymap::Action::ExplainQuery) {
                    let id = egui::Id::new("sql_editor");
                    let mut direct_selected = String::new();
                    if let Some(range) = crate::editor_state_adapter::EditorStateAdapter::get_range(ui.ctx(), id) {
                        let to_byte_index = |s: &str, char_idx: usize| -> usize {
                            s.char_indices().map(|(b, _)| b).chain(std::iter::once(s.len())).nth(char_idx).unwrap_or(s.len())
                        };
                        let start_b = to_byte_index(&self.editor.text, range.start);
                        let end_b = to_byte_index(&self.editor.text, range.end);
                        if start_b < end_b && end_b <= self.editor.text.len() {
                            direct_selected = self.editor.text[start_b..end_b].to_string();
                        }
                    }
                    let captured = if !direct_selected.is_empty() {
                        direct_selected
                    } else {
                        self.selected_text.clone()
                    };
                    editor::explain_current_query(self, captured);
                    ui.ctx().request_repaint();
                }
            });

        if show_bottom {
            let handle_id = ui.make_persistent_id(format!("editor_table_splitter_{}", context_id));
            let touch = crate::window_egui::device_profile::touch_first(ui.ctx());
            let desired_h = if touch { 16.0 } else { 6.0 };
            let available_w = ui.available_width();
            let (rect, resp) = ui.allocate_at_least(
                egui::vec2(available_w, desired_h),
                egui::Sense::click_and_drag(),
            );
            let stroke =
                egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.fg_stroke.color);
            ui.painter().hline(rect.x_range(), rect.center().y, stroke);
            if touch {
                // Pegangan: dengan jari tidak ada kursor resize sebagai petunjuk.
                ui.painter().rect_filled(
                    egui::Rect::from_center_size(rect.center(), egui::vec2(48.0, 5.0)),
                    crate::window_egui::style::tokens::RADIUS_SM,
                    stroke.color,
                );
            }
            if resp.dragged() {
                let drag_delta = resp.drag_delta().y;
                if avail > 0.0 {
                    self.table_split_ratio =
                        (self.table_split_ratio + (drag_delta / avail)).clamp(0.05, 0.995);
                }
                ui.memory_mut(|m| m.request_focus(handle_id));
            }
            ui.add_space(2.0);

            // Strip tab hasil (hanya bila tab aktif punya lebih dari satu result).
            super::result_tabs::render(self, ui);

            // Render bottom panel data grid
            data_table::render_table_data(self, ui);
        }
    }
    pub fn render_active_query_jobs_overlay(&mut self, ctx: &egui::Context) {
        self.prune_cancelled_jobs();
        if self.jobs.active.is_empty() {
            return;
        }

        ctx.request_repaint_after(std::time::Duration::from_millis(200));

        let mut jobs: Vec<connection::QueryJobStatus> =
            self.jobs.active.values().cloned().collect();
        jobs.sort_by_key(|status| status.started_at);

        let count = jobs.len();
        let title = if count == 1 {
            "1 running query".to_string()
        } else {
            format!("{} running queries", count)
        };

        let visuals = ctx.global_style().visuals.clone();
        let frame_fill = if visuals.dark_mode {
            egui::Color32::from_rgb(40, 40, 40)
        } else {
            egui::Color32::from_rgb(255, 245, 235)
        };
        let frame_stroke = if visuals.dark_mode {
            egui::Color32::from_rgb(70, 70, 70)
        } else {
            egui::Color32::from_rgb(225, 190, 170)
        };
        let _executed = self
            .query_tabs
            .get(self.active_tab_index)
            .map(|t| t.has_executed_query)
            .unwrap_or(false);
        let _has_headers = !self.current_table_headers.is_empty();
        let has_message = !self.query_message.is_empty();
        let has_lint = !self.lint_messages.is_empty();
        let is_msg_open = self.show_message_panel && has_message;
        let is_lint_open = self.show_lint_panel && has_lint;

        let mut y_offset = -48.0 - super::device_profile::bottom_inset(ctx);
        if is_msg_open {
            y_offset -= self.message_panel_height.max(70.0) + 8.0;
        }
        if is_lint_open {
            y_offset -= 120.0;
        }

        egui::Area::new(egui::Id::new("active_query_jobs_overlay"))
            .order(egui::Order::Foreground)
            .anchor(
                egui::Align2::RIGHT_BOTTOM,
                egui::vec2(-8.0 - self.split_inset, y_offset),
            )
            .show(ctx, |area_ui| {
                egui::Frame::default()
                    .fill(frame_fill)
                    .stroke(egui::Stroke::new(1.0, frame_stroke))
                    .corner_radius(egui::CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(area_ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("⏳").strong().size(14.0));
                            ui.label(
                                egui::RichText::new(title.clone())
                                    .strong()
                                    .color(super::style::theme_accent(ui.ctx())),
                            );
                        });

                        ui.add_space(4.0);

                        ui.vertical(|ui| {
                            ui.set_max_width(420.0);
                            ui.spacing_mut().item_spacing = egui::vec2(0.0, 6.0);
                            for status in jobs.iter() {
                                let connection_label = self
                                    .get_connection_name(status.connection_id)
                                    .unwrap_or_else(|| {
                                        format!("Connection {}", status.connection_id)
                                    });
                                let elapsed = status.started_at.elapsed();
                                let elapsed_label = if elapsed.as_secs() >= 60 {
                                    let minutes = elapsed.as_secs() / 60;
                                    let seconds = elapsed.as_secs() % 60;
                                    format!("{}m {:02}s", minutes, seconds)
                                } else {
                                    format!("{:.1}s", elapsed.as_secs_f32())
                                };

                                let sanitised = status.query_preview.replace('\n', " ");
                                let mut preview = sanitised.chars().take(60).collect::<String>();
                                if sanitised.chars().count() > 60 {
                                    preview.push('…');
                                }

                                let chip_text = format!(
                                    "{} • {} • {}",
                                    connection_label,
                                    elapsed_label,
                                    preview.trim()
                                );

                                let job_id = status.job_id;
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);

                                    let response = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(chip_text.clone()).size(11.0),
                                        )
                                        .wrap(),
                                    );
                                    response.on_hover_text(status.query_preview.clone());

                                    let stop_button = ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(format!(
                                                    "{} Stop",
                                                    egui_icons::icons::ICON_STOP.codepoint
                                                ))
                                                .size(super::style::tokens::TEXT_SMALL),
                                            )
                                            .min_size(egui::vec2(64.0, 22.0)),
                                        )
                                        .on_hover_text(
                                            "Stop fetching and keep the rows already loaded",
                                        );
                                    if stop_button.clicked() && self.stop_query_job(job_id) {
                                        ctx.request_repaint();
                                    }

                                    let cancel_button = ui.add(
                                        egui::Button::new(
                                            egui::RichText::new("Cancel")
                                                .size(11.0)
                                                .color(super::style::theme_danger(ui.ctx())),
                                        )
                                        .min_size(egui::vec2(64.0, 22.0)),
                                    );

                                    if cancel_button.clicked()
                                        && self.cancel_active_query_job(job_id)
                                    {
                                        ctx.request_repaint();
                                    }
                                });
                            }
                        });
                    });
            });
    }
}

impl super::Tabular {
    /// Render the confirmation popup dialog when attempting to delete a connection.
    pub fn render_delete_connection_confirmation(&mut self, ctx: &egui::Context) {
        let Some((conn_id, conn_name)) = self.pending_delete_connection.clone() else {
            return;
        };
        match super::style::confirm_dialog(
            ctx,
            "modal_delete_conn",
            "Delete Connection?",
            &format!(
                "The connection \"{conn_name}\" and its saved credentials will be removed from Tabular. The database itself is not changed."
            ),
            "Delete Connection",
        ) {
            super::style::ConfirmChoice::Pending => {}
            super::style::ConfirmChoice::Confirmed => {
                crate::gui_glue::connection::remove_connection(self, conn_id);
                self.toasts
                    .success(format!("Deleted connection: {}", conn_name));
                self.pending_delete_connection = None;
            }
            super::style::ConfirmChoice::Cancelled => {
                self.pending_delete_connection = None;
            }
        }
    }

    /// Render the confirmation popup dialog when attempting to drop an entire database.
    pub fn render_drop_database_confirmation(&mut self, ctx: &egui::Context) {
        if let Some(pending) = self.pending_drop_database.clone() {
            let mut close_dialog = false;
            let mut confirm_drop = false;

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_drop_database", true);

            let title = format!("Drop Database '{}'?", pending.database_name);
            let mut typed_ok = false;
            let read_only = self.connection_safety_mode(pending.connection_id)
                == crate::connection_safety::SafetyMode::ReadOnly;

            egui::Window::new(&title)
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(460.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        &title,
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui_icons::icons::ICON_WARNING
                                    .rich_text()
                                    .color(super::style::theme_danger(ctx)),
                            );
                            ui.label(
                                egui::RichText::new("Warning")
                                    .strong()
                                    .color(super::style::theme_danger(ctx)),
                            );
                        });
                        ui.add_space(4.0);
                        ui.label(format!(
                            "Are you sure you want to drop database '{}'?",
                            pending.database_name
                        ));
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(
                                "This action is permanent and cannot be undone. All tables, views, and data will be destroyed."
                            )
                            .small()
                            .weak(),
                        );
                        ui.add_space(8.0);
                        ui.label(egui::RichText::new("Command to execute:").small().strong());
                        ui.code(&pending.drop_statement);
                        ui.add_space(8.0);
                        typed_ok = super::style::type_to_confirm(
                            ui,
                            "drop_database",
                            &pending.database_name,
                        );
                    });
                    if read_only {
                        ui.add_space(6.0);
                        ui.colored_label(
                            super::style::theme_danger(ctx),
                            "This connection is read-only. Change its Safety mode to drop databases.",
                        );
                    }

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let drop_btn = egui::Button::new(
                                egui::RichText::new("Drop Database")
                                    .color(egui::Color32::WHITE)
                                    .strong(),
                            )
                            .fill(super::style::theme_danger(ctx));

                            if ui.add_enabled(typed_ok && !read_only, drop_btn).clicked() {
                                confirm_drop = true;
                                close_dialog = true;
                            }

                            if ui.button("Cancel").clicked() {
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_drop {
                self.execute_drop_database(
                    pending.connection_id,
                    pending.database_name,
                    pending.database_type,
                    pending.drop_statement,
                );
                self.pending_drop_database = None;
            }
            if close_dialog {
                self.pending_drop_database = None;
            }
            if confirm_drop || close_dialog {
                super::style::clear_type_to_confirm(ctx, "drop_database");
            }
        }
    }

    pub(crate) fn execute_drop_database(
        &mut self,
        conn_id: i64,
        db_name: String,
        db_type: models::enums::DatabaseType,
        stmt: String,
    ) {
        use log::{debug, error};

        debug!(
            "🗑️ Executing DROP DATABASE '{}' on conn {}",
            db_name, conn_id
        );

        match db_type {
            models::enums::DatabaseType::MySQL | models::enums::DatabaseType::MsSQL => {
                let db_name_clone = db_name.clone();
                self.run_query_with_callback(conn_id, stmt, move |tabular, message| {
                    if message.success {
                        debug!("✅ DROP DATABASE succeeded for '{}'", db_name_clone);
                        tabular.remove_database_from_tree(conn_id, &db_name_clone);
                        tabular.clear_database_cache(conn_id, &db_name_clone);
                        tabular.cleanup_dropped_database(conn_id, &db_name_clone);
                        tabular
                            .toasts
                            .success(format!("Database '{}' dropped successfully", db_name_clone));
                    } else {
                        let err = message.error.clone().unwrap_or_default();
                        error!("❌ DROP DATABASE failed for '{}': {}", db_name_clone, err);
                        tabular.toasts.error(format!(
                            "Failed to drop database '{}': {}",
                            db_name_clone, err
                        ));
                    }
                });
            }
            models::enums::DatabaseType::PostgreSQL | models::enums::DatabaseType::MongoDB => {
                let Some(source) = self.pool_source(conn_id) else {
                    self.toasts
                        .error(format!("Connection config not found for conn {}", conn_id));
                    return;
                };
                let config = self
                    .connections
                    .iter()
                    .find(|c| c.id == Some(conn_id))
                    .cloned();
                let db_for_task = db_name.clone();
                let is_postgres = db_type == models::enums::DatabaseType::PostgreSQL;
                let work = async move {
                    if is_postgres {
                        let config = config.ok_or_else(|| "Connection not found".to_string())?;
                        crate::driver_postgres::drop_database(&config, &db_for_task).await
                    } else {
                        let pool = source.pool().await?;
                        crate::driver_mongodb::drop_database_with_pool(pool, &db_for_task).await
                    }
                };
                let db_for_result = db_name.clone();
                let started = self.spawn_then_once(
                    format!("drop-db:{conn_id}:{db_name}"),
                    work,
                    move |t, res| t.finish_drop_database(conn_id, &db_for_result, res),
                );
                if started {
                    self.toasts
                        .info(format!("Dropping database '{}'…", db_name));
                } else {
                    self.toasts
                        .info(format!("Database '{}' is already being dropped.", db_name));
                }
            }
            _ => {
                self.toasts
                    .error(format!("Drop database not supported for {:?}", db_type));
            }
        }
    }

    /// Terapkan hasil DROP DATABASE (PostgreSQL/MongoDB) yang berjalan di latar.
    fn finish_drop_database(&mut self, conn_id: i64, db_name: &str, res: Result<(), String>) {
        match res {
            Ok(()) => {
                log::debug!("DROP DATABASE succeeded for '{}'", db_name);
                self.remove_database_from_tree(conn_id, db_name);
                self.clear_database_cache(conn_id, db_name);
                self.cleanup_dropped_database(conn_id, db_name);
                self.toasts
                    .success(format!("Database '{}' dropped successfully", db_name));
            }
            Err(err) => {
                log::error!("DROP DATABASE failed for '{}': {}", db_name, err);
                self.toasts
                    .error(format!("Failed to drop database '{}': {}", db_name, err));
            }
        }
    }

    pub(crate) fn cleanup_dropped_database(&mut self, connection_id: i64, database_name: &str) {
        // 1. Reset query tabs if pointing to the dropped database
        for tab in &mut self.query_tabs {
            if tab.connection_id == Some(connection_id) {
                if let Some(ref t_db) = tab.database_name {
                    if t_db.eq_ignore_ascii_case(database_name) {
                        tab.database_name = None;
                    }
                }
            }
        }

        // 2. Clear structure view if currently displaying dropped database
        if let Some((target_conn, ref target_db, _)) = self.last_structure_target {
            if target_conn == connection_id && target_db.eq_ignore_ascii_case(database_name) {
                self.structure_columns.clear();
                self.structure_indexes.clear();
                self.last_structure_target = None;
            }
        }

        // 3. Clear data table view if currently viewing a table in dropped database
        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
            if tab.connection_id == Some(connection_id)
                && tab
                    .database_name
                    .as_deref()
                    .map(|d| d.eq_ignore_ascii_case(database_name))
                    .unwrap_or(false)
                && tab.is_table_browse_mode
            {
                tab.result_rows.clear();
                tab.result_all_rows.clear();
                tab.result_headers.clear();
            }
        }

        // 4. If connection was configured with this database, reset connection pool
        if let Some(conn) = self
            .connections
            .iter()
            .find(|c| c.id == Some(connection_id))
        {
            if conn.database.eq_ignore_ascii_case(database_name) {
                self.connection_pools.remove(&connection_id);
            }
        }
    }

    /// Render the confirmation popup dialog when attempting to clear all query history.
    pub fn render_clear_history_confirmation(&mut self, ctx: &egui::Context) {
        if !self.show_clear_history_confirm {
            return;
        }
        let body = match super::project_ui::active(self) {
            Some(p) => format!(
                "All query history for project \"{}\" will be deleted.",
                p.name
            ),
            None => "All query history will be deleted.".to_string(),
        };
        match super::style::confirm_dialog_with(
            ctx,
            "modal_clear_history",
            &super::style::ConfirmSpec {
                title: "Clear query history?",
                body: &body,
                action_label: "Clear History",
                tone: super::style::ConfirmTone::Destructive,
                irreversible: true,
            },
        ) {
            super::style::ConfirmChoice::Pending => {}
            super::style::ConfirmChoice::Cancelled => self.show_clear_history_confirm = false,
            super::style::ConfirmChoice::Confirmed => {
                self.show_clear_history_confirm = false;
                crate::sidebar_history::clear_query_history(self);
            }
        }
    }

    pub fn render_delete_http_request_confirmation(&mut self, ctx: &egui::Context) {
        let Some((req_id, req_name)) = self.pending_delete_http_request.clone() else {
            return;
        };
        match super::style::confirm_dialog(
            ctx,
            "modal_delete_http_req",
            "Delete Request?",
            &format!("The request \"{req_name}\" will be deleted from its collection."),
            "Delete Request",
        ) {
            super::style::ConfirmChoice::Pending => {}
            super::style::ConfirmChoice::Confirmed => {
                if crate::sidebar_collection::delete_request_from_workspaces(
                    &mut self.yaak_workspaces,
                    &req_id,
                ) {
                    match crate::http_collection::save_workspaces(&self.yaak_workspaces) {
                        Ok(()) => {
                            self.toasts
                                .success(format!("Deleted request: {}", req_name));
                            super::http_history_jobs::forget(self, vec![req_id.clone()]);
                        }
                        Err(e) => self.toasts.error(e),
                    }
                }
                self.pending_delete_http_request = None;
            }
            super::style::ConfirmChoice::Cancelled => {
                self.pending_delete_http_request = None;
            }
        }
    }

    pub fn render_delete_http_folder_confirmation(&mut self, ctx: &egui::Context) {
        let Some((ws_id, folder_id, folder_name)) = self.pending_delete_http_folder.clone() else {
            return;
        };
        match super::style::confirm_dialog(
            ctx,
            "modal_delete_http_folder",
            "Delete Folder?",
            &format!("The folder \"{folder_name}\" and every request inside it will be deleted."),
            "Delete Folder",
        ) {
            super::style::ConfirmChoice::Pending => {}
            super::style::ConfirmChoice::Confirmed => {
                // Id request di folder dikumpulkan sebelum folder dihapus,
                // untuk menghapus riwayat responsnya.
                let request_ids = self
                    .yaak_workspaces
                    .iter()
                    .find(|w| w.id == ws_id)
                    .and_then(|w| crate::http_history::find_folder(&w.folders, &folder_id))
                    .map(crate::http_history::ids_in_folder)
                    .unwrap_or_default();
                crate::sidebar_collection::delete_folder_from_workspaces(
                    &mut self.yaak_workspaces,
                    &ws_id,
                    &folder_id,
                );
                match crate::http_collection::save_workspaces(&self.yaak_workspaces) {
                    Ok(()) => {
                        self.toasts
                            .success(format!("Deleted folder: {}", folder_name));
                        super::http_history_jobs::forget(self, request_ids);
                    }
                    Err(e) => self.toasts.error(e),
                }
                self.pending_delete_http_folder = None;
            }
            super::style::ConfirmChoice::Cancelled => {
                self.pending_delete_http_folder = None;
            }
        }
    }

    pub fn render_delete_http_workspace_confirmation(&mut self, ctx: &egui::Context) {
        let Some((ws_id, ws_name)) = self.pending_delete_http_workspace.clone() else {
            return;
        };
        match super::style::confirm_dialog(
            ctx,
            "modal_delete_http_ws",
            "Delete Collection?",
            &format!(
                "The collection \"{ws_name}\" and all of its requests and folders will be deleted."
            ),
            "Delete Collection",
        ) {
            super::style::ConfirmChoice::Pending => {}
            super::style::ConfirmChoice::Confirmed => {
                let request_ids: Vec<String> = self
                    .yaak_workspaces
                    .iter()
                    .filter(|w| w.id == ws_id)
                    .flat_map(crate::http_history::ids_in_workspace)
                    .collect();
                crate::http_collection::delete_workspace(&ws_id);
                self.yaak_workspaces.retain(|w| w.id != ws_id);
                super::http_history_jobs::forget(self, request_ids);
                self.toasts
                    .success(format!("Deleted collection: {}", ws_name));
                self.pending_delete_http_workspace = None;
            }
            super::style::ConfirmChoice::Cancelled => {
                self.pending_delete_http_workspace = None;
            }
        }
    }

    pub fn render_rename_http_request_dialog(&mut self, ctx: &egui::Context) {
        if let Some((req_id, current_name, mut edit_name)) =
            self.pending_rename_http_request.clone()
        {
            let mut close_dialog = false;
            let mut confirm_rename = false;

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_rename_http_req", true);

            egui::Window::new("Rename HTTP Request")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(380.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "✏️ Rename HTTP Request",
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label("Request Name:");
                        ui.add_space(2.0);
                        let text_edit = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut edit_name)
                                .hint_text("Enter new request name"),
                            f32::INFINITY,
                            None,
                        );
                        if text_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm_rename = true;
                            close_dialog = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Save").clicked() {
                                confirm_rename = true;
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_rename {
                let trimmed = edit_name.trim();
                if !trimmed.is_empty() {
                    if crate::sidebar_collection::rename_request_in_workspaces(
                        &mut self.yaak_workspaces,
                        &req_id,
                        trimmed,
                    ) {
                        if let Err(e) =
                            crate::http_collection::save_workspaces(&self.yaak_workspaces)
                        {
                            self.toasts.error(e);
                        }
                        for tab in &mut self.query_tabs {
                            if let Some(ref state) = tab.http_client_state {
                                if state.saved_request_id.as_deref() == Some(&req_id) {
                                    tab.title = trimmed.to_string();
                                }
                            }
                        }
                        self.toasts
                            .success(format!("Renamed request to '{}'", trimmed));
                    }
                }
            } else if !close_dialog {
                self.pending_rename_http_request = Some((req_id, current_name, edit_name));
            }

            if close_dialog {
                self.pending_rename_http_request = None;
            }
        }
    }

    pub fn render_create_http_folder_dialog(&mut self, ctx: &egui::Context) {
        if let Some((ws_id, parent_id_opt, parent_name, mut folder_name)) =
            self.pending_create_http_folder.clone()
        {
            let mut close_dialog = false;
            let mut confirm_create = false;

            let is_subfolder = parent_id_opt.is_some();
            let heading_label = if is_subfolder {
                "📁 Create Subfolder"
            } else {
                "📁 Create Folder"
            };

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_create_http_folder", true);

            egui::Window::new(heading_label)
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(380.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        heading_label,
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label(format!("Parent: {}", parent_name));
                        ui.add_space(6.0);
                        ui.label("Folder Name:");
                        ui.add_space(2.0);
                        let text_edit = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut folder_name)
                                .hint_text("Enter folder name"),
                            f32::INFINITY,
                            None,
                        );
                        if text_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm_create = true;
                            close_dialog = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Create").clicked() {
                                confirm_create = true;
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_create {
                let trimmed = folder_name.trim();
                if !trimmed.is_empty() {
                    if crate::http_collection::create_folder_in_workspace(
                        &mut self.yaak_workspaces,
                        &ws_id,
                        parent_id_opt.as_deref(),
                        trimmed,
                    )
                    .is_some()
                    {
                        self.toasts.success(format!("Created folder '{}'", trimmed));
                    } else {
                        self.toasts.error("Failed to create folder");
                    }
                }
            } else if !close_dialog {
                self.pending_create_http_folder =
                    Some((ws_id, parent_id_opt, parent_name, folder_name));
            }

            if close_dialog {
                self.pending_create_http_folder = None;
            }
        }
    }

    pub fn render_rename_http_folder_dialog(&mut self, ctx: &egui::Context) {
        if let Some((ws_id, folder_id, current_name, mut edit_name)) =
            self.pending_rename_http_folder.clone()
        {
            let mut close_dialog = false;
            let mut confirm_rename = false;

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_rename_http_folder", true);

            egui::Window::new("Rename HTTP Folder")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(380.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "✏️ Rename Folder",
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label(format!("Current folder: {}", current_name));
                        ui.add_space(6.0);
                        ui.label("Folder Name:");
                        ui.add_space(2.0);
                        let text_edit = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut edit_name)
                                .hint_text("Enter new folder name"),
                            f32::INFINITY,
                            None,
                        );
                        if text_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm_rename = true;
                            close_dialog = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Save").clicked() {
                                confirm_rename = true;
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_rename {
                let trimmed = edit_name.trim();
                if !trimmed.is_empty() {
                    if crate::http_collection::rename_folder_in_workspaces(
                        &mut self.yaak_workspaces,
                        &ws_id,
                        &folder_id,
                        trimmed,
                    ) {
                        self.toasts
                            .success(format!("Renamed folder to '{}'", trimmed));
                    }
                }
            } else if !close_dialog {
                self.pending_rename_http_folder = Some((ws_id, folder_id, current_name, edit_name));
            }

            if close_dialog {
                self.pending_rename_http_folder = None;
            }
        }
    }

    /// Dialog Edit Auth… untuk folder atau collection HTTP. Request di
    /// dalamnya yang memilih "Inherit from Parent" memakai auth ini.
    pub fn render_edit_http_auth_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut edit) = self.pending_edit_http_auth.take() else {
            return;
        };
        let mut close_dialog = false;
        let mut save = false;
        let mut oauth_action = None;
        let is_folder = edit.folder_id.is_some();
        // Status sign-in hanya untuk folder/collection yang sedang diedit.
        let flow_job = self
            .folder_oauth_flow
            .as_ref()
            .filter(|(ws, f, _)| *ws == edit.ws_id && *f == edit.folder_id)
            .map(|(_, _, j)| j.clone());

        crate::window_egui::style::render_modal_backdrop(ctx, "modal_edit_http_auth", true);
        egui::Window::new("Edit Auth")
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .default_width(520.0)
            .show_fit(ctx, |ui| {
                let title = if is_folder {
                    format!("Folder Auth: {}", edit.name)
                } else {
                    format!("Collection Auth: {}", edit.name)
                };
                crate::window_egui::style::render_modal_header(ui, &title, &mut close_dialog);
                crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                    ui.label(
                        "Requests and sub-folders set to \"Inherit from Parent\" use this auth.",
                    );
                    ui.add_space(8.0);
                    let flow = crate::window_egui::http_oauth_jobs::flow_status(flow_job.as_ref());
                    if flow.running {
                        ui.ctx()
                            .request_repaint_after(std::time::Duration::from_millis(200));
                    }
                    oauth_action = crate::http_client::render_auth_editor(
                        ui,
                        &mut edit.draft,
                        is_folder,
                        Some("This folder uses the auth of its parent folder or collection."),
                        Some(flow),
                    );
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Save").clicked() {
                            save = true;
                            close_dialog = true;
                        }
                        if ui.button("Cancel").clicked() {
                            close_dialog = true;
                        }
                    });
                });
            });

        if let Some(action) = oauth_action {
            if action == crate::http_client::AuthEditorAction::ClearTokens {
                crate::window_egui::http_oauth_jobs::clear_tokens(&mut edit.draft.auth);
            } else {
                crate::window_egui::http_oauth_jobs::dialog_action(
                    self,
                    &edit.ws_id.clone(),
                    edit.folder_id.clone().as_deref(),
                    &edit.draft.auth,
                    action,
                );
            }
        }
        if save {
            // Folder dengan "Inherit" tidak perlu menyimpan auth sendiri.
            let auth = (!(is_folder
                && edit.draft.auth_type == crate::models::structs::HttpAuthType::InheritParent))
                .then(|| edit.draft.clone());
            if !crate::http_collection::set_parent_auth(
                &mut self.yaak_workspaces,
                &edit.ws_id,
                edit.folder_id.as_deref(),
                auth,
            ) {
                self.toasts.error(format!(
                    "\"{}\" no longer exists; auth was not saved",
                    edit.name
                ));
            } else if let Err(e) = crate::http_collection::save_workspaces(&self.yaak_workspaces) {
                self.toasts.error(e);
            } else {
                // Tab request yang terbuka memakai salinan collection sendiri.
                for tab in &mut self.query_tabs {
                    if let Some(state) = &mut tab.http_client_state {
                        state.workspaces = self.yaak_workspaces.clone();
                    }
                }
                self.toasts
                    .success(format!("Saved auth for \"{}\"", edit.name));
            }
        }
        if !close_dialog {
            self.pending_edit_http_auth = Some(edit);
        }
    }

    pub fn render_rename_http_workspace_dialog(&mut self, ctx: &egui::Context) {
        if let Some((ws_id, current_name, mut edit_name)) =
            self.pending_rename_http_workspace.clone()
        {
            let mut close_dialog = false;
            let mut confirm_rename = false;

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_rename_http_ws", true);

            egui::Window::new("Rename Collection")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(380.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "Rename Collection",
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label(format!("Current workspace: {}", current_name));
                        ui.add_space(6.0);
                        ui.label("Collection name:");
                        ui.add_space(2.0);
                        let text_edit = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut edit_name)
                                .hint_text("Enter new workspace name"),
                            f32::INFINITY,
                            None,
                        );
                        if text_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm_rename = true;
                            close_dialog = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Save").clicked() {
                                confirm_rename = true;
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_rename {
                let trimmed = edit_name.trim();
                if !trimmed.is_empty() {
                    if crate::http_collection::rename_workspace_in_workspaces(
                        &mut self.yaak_workspaces,
                        &ws_id,
                        trimmed,
                    ) {
                        self.toasts
                            .success(format!("Renamed workspace to '{}'", trimmed));
                    }
                }
            } else if !close_dialog {
                self.pending_rename_http_workspace = Some((ws_id, current_name, edit_name));
            }

            if close_dialog {
                self.pending_rename_http_workspace = None;
            }
        }
    }

    pub fn render_create_http_workspace_dialog(&mut self, ctx: &egui::Context) {
        if let Some(mut ws_name) = self.pending_create_http_workspace.clone() {
            let mut close_dialog = false;
            let mut confirm_create = false;

            crate::window_egui::style::render_modal_backdrop(ctx, "modal_create_http_ws", true);

            egui::Window::new("Create New HTTP Collection")
                .title_bar(false)
                .frame(crate::window_egui::style::modal_window_frame(ctx))
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .default_width(380.0)
                .show_fit(ctx, |ui| {
                    crate::window_egui::style::render_modal_header(
                        ui,
                        "📁 Create New Collection",
                        &mut close_dialog,
                    );

                    crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                        ui.label("Collection Name:");
                        ui.add_space(2.0);
                        let text_edit = super::style::render_text_field(
                            ui,
                            egui::TextEdit::singleline(&mut ws_name)
                                .hint_text("Enter collection name"),
                            f32::INFINITY,
                            None,
                        );
                        if text_edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            confirm_create = true;
                            close_dialog = true;
                        }
                    });

                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Create").clicked() {
                                confirm_create = true;
                                close_dialog = true;
                            }
                        });
                    });
                });

            if confirm_create {
                let trimmed = ws_name.trim();
                if !trimmed.is_empty() {
                    let new_ws = crate::http_collection::create_workspace(
                        &mut self.yaak_workspaces,
                        trimmed,
                    );
                    self.toasts
                        .success(format!("Created collection '{}'", new_ws.name));
                }
            } else if !close_dialog {
                self.pending_create_http_workspace = Some(ws_name);
            }

            if close_dialog {
                self.pending_create_http_workspace = None;
            }
        }
    }

    pub fn render_plugin_extensibility_modal(&mut self, ctx: &egui::Context) {
        if !self.plugin_modal_state.is_open {
            return;
        }

        let db_type = self
            .current_connection_id
            .and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)))
            .map(|c| c.connection_type.clone());

        let selected_rows_vec: Vec<Vec<String>> = self
            .selected_rows
            .iter()
            .filter_map(|&idx| self.current_table_data.get(idx).cloned())
            .collect();

        crate::plugin_runtime::render_plugin_modal(
            ctx,
            &mut self.plugin_modal_state,
            &mut self.plugin_manager,
            &self.current_table_name,
            &self.current_table_headers,
            &selected_rows_vec,
            &self.all_table_data,
            Some(&self.structure_columns),
            self.current_column_metadata.as_deref(),
            db_type.as_ref(),
        );
    }
}
