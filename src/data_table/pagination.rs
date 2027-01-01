use super::clear_table_selection;
use crate::window_egui;
use eframe::egui;
use log::debug;

pub(crate) fn render_pagination_bar(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    window_egui::device_profile::scroll_row(ui, "grid_pagination_scroll", |ui| {
        pagination_bar(tabular, ui);
    });
}

fn pagination_bar(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    // Execution time of the currently displayed result (read before the mutable
    // borrow taken by the closure below).
    let exec_ms = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.shown_result())
        .map(|r| r.execution_time_ms)
        .filter(|ms| *ms > 0);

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

    if tabular.total_rows == 0 || tabular.query_execution_in_progress {
        render_compact_footer_bar(tabular, ui, exec_ms, bg_color, stroke_color);
        return;
    }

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
                style.override_font_id = Some(egui::FontId::new(12.5, egui::FontFamily::Proportional));
                style.text_styles.insert(
                    egui::TextStyle::Body,
                    egui::FontId::new(12.5, egui::FontFamily::Proportional),
                );
                style.text_styles.insert(
                    egui::TextStyle::Button,
                    egui::FontId::new(12.5, egui::FontFamily::Proportional),
                );
                style.text_styles.insert(
                    egui::TextStyle::Small,
                    egui::FontId::new(11.0, egui::FontFamily::Proportional),
                );
                style.text_styles.insert(
                    egui::TextStyle::Monospace,
                    egui::FontId::new(12.0, egui::FontFamily::Monospace),
                );

                ui.horizontal(|ui| {
                    render_pin_button(tabular, ui);
                    if tabular.use_server_pagination && !tabular.current_base_query.is_empty() {
                        let rows_on_page = tabular.current_table_data.len();
                        if rows_on_page > 0 {
                            let start_row = tabular.current_page * tabular.page_size + 1;
                            let end_row = start_row + rows_on_page - 1;
                            match tabular.actual_total_rows {
                                Some(total) => ui.label(format!("Showing rows {}-{} of {}", start_row, end_row, total)),
                                None => ui.label(format!("Showing rows {}-{}", start_row, end_row)),
                            };
                        } else {
                            ui.label("0 rows");
                        }
                        if tabular.actual_total_rows.is_none()
                            && ui
                                .add(crate::window_egui::style::btn_secondary("Count rows"))
                                .on_hover_text("Run SELECT COUNT(*) for this query on the server")
                                .clicked()
                        {
                            tabular.request_total_row_count();
                        }
                        ui.colored_label(crate::window_egui::style::theme_success(ui.ctx()), format!("{} Server pagination", egui_icons::icons::ICON_DNS.codepoint));
                    } else {
                        ui.label(format!("Total rows: {}", tabular.total_rows));
                        if !tabular.use_server_pagination {
                            ui.colored_label(crate::window_egui::style::theme_warning(ui.ctx()), format!("{} Client pagination", egui_icons::icons::ICON_SAVE.codepoint));
                        }
                    }

                    // Execution time indicator
                    if let Some(ms) = exec_ms {
                        ui.separator();
                        crate::window_egui::style::render_execution_pill(ui, ms, tabular.total_rows);
                        crate::window_egui::query_stats_ui::render_timing_badge(tabular, ui);
                    }

                    // Grid Summary Bar (Sum, Avg, Count, Min, Max for selected cells)
                    if let Some(summary) = super::selection::calculate_grid_summary(tabular) {
                        ui.separator();
                        let format_num = |v: f64| -> String {
                            if v.fract().abs() < 1e-6 {
                                format!("{:.0}", v)
                            } else {
                                format!("{:.2}", v)
                            }
                        };

                        if summary.numeric_count > 0 {
                            let summary_text = format!(
                                "{} Sum: {}  |  Avg: {}  |  Count: {}  |  {} Min: {}  |  {} Max: {}",
                                egui_icons::icons::ICON_FUNCTIONS.codepoint,
                                format_num(summary.sum),
                                format_num(summary.avg),
                                summary.numeric_count,
                                egui_icons::icons::ICON_ARROW_DOWNWARD.codepoint,
                                format_num(summary.min),
                                egui_icons::icons::ICON_ARROW_UPWARD.codepoint,
                                format_num(summary.max)
                            );
                            ui.colored_label(
                                crate::window_egui::style::theme_accent(ui.ctx()),
                                egui::RichText::new(summary_text).strong().small(),
                            )
                            .on_hover_text(format!(
                                "Selection Summary ({} cells selected, {} numeric)",
                                summary.total_cells, summary.numeric_count
                            ));
                        } else {
                            ui.colored_label(
                                ui.visuals().weak_text_color(),
                                egui::RichText::new(format!("Selected: {} cells", summary.total_cells)).small(),
                            );
                        }
                    }

                    ui.separator();

                    // Page size selector
                    ui.label("Rows per page:");
                    let mut page_size_str = tabular.page_size.to_string();
                    // Batasi lebar input supaya tidak mengembang mengisi bar dan membuat gap
                    if ui
                        .add(egui::TextEdit::singleline(&mut page_size_str).desired_width(50.0))
                        .changed()
                        && let Ok(new_size) = page_size_str.parse::<usize>()
                        && new_size > 0
                        && new_size <= 10000
                    {
                        tabular.set_page_size(new_size);
                    }

                    ui.separator();

                    // Navigation buttons
                    let has_data = if tabular.use_server_pagination {
                        !tabular.current_table_data.is_empty() || tabular.current_page > 0
                    } else {
                        tabular.total_rows > 0
                    };
                    let total_pages = if tabular.use_server_pagination {
                        get_total_pages_server(tabular)
                    } else {
                        get_total_pages(tabular)
                    };

                    ui.add_enabled(
                        has_data && tabular.current_page > 0,
                        crate::window_egui::style::btn_secondary(format!("{} First", egui_icons::icons::ICON_FIRST_PAGE.codepoint)),
                    )
                    .clicked()
                    .then(|| go_to_page(tabular, 0));
                    ui.add_enabled(
                        has_data && tabular.current_page > 0,
                        crate::window_egui::style::btn_secondary(format!("{} Prev", egui_icons::icons::ICON_CHEVRON_LEFT.codepoint)),
                    )
                    .clicked()
                    .then(|| previous_page(tabular));
                    let total_unknown = tabular.use_server_pagination && tabular.actual_total_rows.is_none();
                    if total_unknown {
                        ui.label(format!("Page {}", tabular.current_page + 1));
                    } else {
                        ui.label(format!(
                            "Page {} of {}",
                            tabular.current_page + 1,
                            total_pages.max(1)
                        ));
                    }
                    ui.add_enabled(
                        has_data && tabular.current_page < total_pages.saturating_sub(1),
                        crate::window_egui::style::btn_secondary(format!("Next {}", egui_icons::icons::ICON_CHEVRON_RIGHT.codepoint)),
                    )
                    .clicked()
                    .then(|| next_page(tabular));
                    ui.add_enabled(
                        has_data && total_pages > 1 && !total_unknown,
                        crate::window_egui::style::btn_secondary(format!("Last {}", egui_icons::icons::ICON_LAST_PAGE.codepoint)),
                    )
                    .clicked()
                    .then(|| {
                        let last_page = total_pages.saturating_sub(1);
                        go_to_page(tabular, last_page);
                    });

                    ui.separator();
                    if ui.add(crate::window_egui::style::btn_secondary("Clear selection")).clicked() {
                        tabular.selected_rows.clear();
                        tabular.selected_columns.clear();
                        tabular.selected_row = None;
                        tabular.selected_cell = None;
                        tabular.last_clicked_row = None;
                        tabular.last_clicked_column = None;
                    }

                    ui.label("Go to page:");
                    let mut page_input = (tabular.current_page + 1).to_string();
                    if ui
                        .add_enabled(has_data, egui::TextEdit::singleline(&mut page_input).desired_width(40.0))
                        .changed()
                        && let Ok(page_num) = page_input.parse::<usize>()
                        && page_num > 0
                    {
                        go_to_page(tabular, page_num - 1);
                    }

                    // Embed 3 view buttons directly into the right side of the datatable footer bar
                    render_footer_view_buttons(tabular, ui);
                });
            });
        });
}

/// Tombol pin di footer grid: ada selama grid menampilkan hasil, juga saat
/// strip tab hasil tidak tampil (hanya satu hasil).
fn render_pin_button(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    use window_egui::style::{self, tokens};
    let Some(state) = window_egui::result_tabs::shown_pin_state(tabular) else {
        return;
    };
    let color = if state.pinned {
        style::theme_accent(ui.ctx())
    } else {
        style::theme_muted_text(ui.ctx())
    };
    let tip = if state.pinned {
        "Unpin result"
    } else if state.paged_live {
        "Pin result: keep it when the query runs again.\nKeeps the page that is showing."
    } else {
        "Pin result: keep it when the query runs again"
    };
    let button = egui::Button::new(
        egui::RichText::new(egui_icons::icons::ICON_PUSH_PIN.codepoint)
            .size(tokens::TEXT_BODY)
            .color(color),
    )
    .frame(false);
    if ui.add(button).on_hover_text(tip).clicked() {
        window_egui::result_tabs::toggle_pin_shown(tabular);
    }
    ui.separator();
}

fn render_compact_footer_bar(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    exec_ms: Option<u128>,
    bg_color: egui::Color32,
    stroke_color: egui::Color32,
) {
    egui::Frame::new()
        .fill(bg_color)
        .stroke(egui::Stroke::new(1.0, stroke_color))
        .inner_margin(egui::Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);

                if tabular.query_execution_in_progress {
                    ui.add(egui::Spinner::new().size(13.0));
                    ui.label(egui::RichText::new("Executing query...").size(12.0).weak());
                } else if tabular.query_message_is_error {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} Query failed",
                            egui_icons::icons::ICON_ERROR.codepoint
                        ))
                        .size(12.0)
                        .color(crate::window_egui::style::theme_danger(ui.ctx())),
                    );
                } else {
                    render_pin_button(tabular, ui);
                    let display_ms = exec_ms.or(if tabular.last_execution_duration_ms > 0 {
                        Some(tabular.last_execution_duration_ms)
                    } else {
                        None
                    });
                    if let Some(ms) = display_ms {
                        crate::window_egui::style::render_execution_pill(ui, ms, 0);
                        crate::window_egui::query_stats_ui::render_timing_badge(tabular, ui);
                    }

                    if let Some(affected) = tabular.last_affected_rows {
                        ui.label(
                            egui::RichText::new(format!("{} row(s) affected", affected))
                                .size(11.5)
                                .color(crate::window_egui::style::theme_success(ui.ctx())),
                        );
                    } else if tabular.last_statement_type.is_select() {
                        ui.label(egui::RichText::new("0 rows returned").size(11.5).weak());
                    }

                    if !tabular.current_table_headers.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "({} column{})",
                                tabular.current_table_headers.len(),
                                if tabular.current_table_headers.len() == 1 {
                                    ""
                                } else {
                                    "s"
                                }
                            ))
                            .size(11.0)
                            .weak(),
                        );
                    }
                }

                // View buttons on the right
                render_footer_view_buttons(tabular, ui);
            });
        });
}

pub(crate) fn render_footer_view_buttons(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    let executed = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.has_executed_query)
        .unwrap_or(false);
    let has_headers = !tabular.current_table_headers.is_empty();
    let has_message = !tabular.query_message.is_empty();
    let has_lint = !tabular.lint_messages.is_empty();

    if !executed && !has_headers && !has_message && !has_lint {
        return;
    }

    ui.scope(|ui| {
        let spacing = ui.spacing_mut();
        spacing.item_spacing = egui::vec2(4.0, 2.0);
        spacing.button_padding = egui::vec2(6.0, 2.0);
        spacing.interact_size = egui::vec2(20.0, 20.0);

        let style = ui.style_mut();
        style.override_font_id = Some(egui::FontId::new(11.5, egui::FontFamily::Proportional));
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(11.5, egui::FontFamily::Proportional),
        );

        let trailing = window_egui::device_profile::trailing_layout(ui.ctx());
        ui.with_layout(trailing, |ui| {
            let button_height = if window_egui::device_profile::touch_first(ui.ctx()) {
                36.0
            } else {
                20.0
            };

            // Show Details (Lint Issue) Button
            if has_lint {
                let count = tabular.lint_messages.len();
                let lint_text_label = format!(
                    "{} Details ({})",
                    egui_icons::icons::ICON_WARNING.codepoint,
                    count
                );
                let is_lint_open = tabular.show_lint_panel;

                let lint_bg = if is_lint_open {
                    window_egui::style::theme_warning(ui.ctx())
                } else if ui.visuals().dark_mode {
                    egui::Color32::from_rgb(60, 45, 30)
                } else {
                    egui::Color32::from_rgb(255, 243, 224)
                };
                let lint_text_color = if is_lint_open {
                    egui::Color32::WHITE
                } else {
                    window_egui::style::theme_warning(ui.ctx())
                };

                let lint_btn = egui::Button::new(
                    egui::RichText::new(lint_text_label)
                        .small()
                        .strong()
                        .color(lint_text_color),
                )
                .fill(lint_bg)
                .corner_radius(egui::CornerRadius::same(4u8))
                .min_size(egui::vec2(0.0, button_height));

                if ui.add(lint_btn).clicked() {
                    tabular.show_lint_panel = !tabular.show_lint_panel;
                }
            }

            // Messages Button
            if has_message {
                let is_msg_open = tabular.show_message_panel;
                let is_error = tabular.query_message_is_error;
                let messages_bg = if is_msg_open || is_error {
                    if is_error {
                        window_egui::style::theme_danger(ui.ctx())
                    } else {
                        window_egui::style::theme_accent(ui.ctx())
                    }
                } else if ui.visuals().dark_mode {
                    egui::Color32::from_rgb(45, 45, 50)
                } else {
                    egui::Color32::from_rgb(225, 225, 230)
                };
                let messages_text_color = if is_msg_open || is_error {
                    egui::Color32::WHITE
                } else {
                    ui.visuals().text_color()
                };

                let msg_btn = egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Messages",
                        egui_icons::icons::ICON_CHAT.codepoint
                    ))
                    .small()
                    .strong()
                    .color(messages_text_color),
                )
                .fill(messages_bg)
                .corner_radius(egui::CornerRadius::same(4u8))
                .min_size(egui::vec2(0.0, button_height));

                if ui.add(msg_btn).clicked() {
                    tabular.show_message_panel = !tabular.show_message_panel;
                    tabular.message_shown_at = None;
                }
            }

            // Data Button
            let is_data = tabular.table_bottom_view
                == crate::models::structs::TableBottomView::Data
                && !tabular.show_message_panel
                && !tabular.show_lint_panel;
            let data_bg = if is_data {
                window_egui::style::theme_accent(ui.ctx())
            } else if ui.visuals().dark_mode {
                egui::Color32::from_rgb(45, 45, 50)
            } else {
                egui::Color32::from_rgb(225, 225, 230)
            };
            let data_text_color = if is_data {
                egui::Color32::WHITE
            } else {
                ui.visuals().text_color()
            };

            let data_btn = egui::Button::new(
                egui::RichText::new(format!("{} Data", egui_icons::icons::MDI_TABLE.codepoint))
                    .small()
                    .strong()
                    .color(data_text_color),
            )
            .fill(data_bg)
            .corner_radius(egui::CornerRadius::same(4u8))
            .min_size(egui::vec2(0.0, button_height));

            if ui.add(data_btn).clicked() {
                tabular.table_bottom_view = crate::models::structs::TableBottomView::Data;
                tabular.show_message_panel = false;
                tabular.show_lint_panel = false;
            }

            // Chart & Map (hanya bila ada baris; Map hanya bila ada kolom geometry)
            let has_rows =
                !tabular.current_table_headers.is_empty() && !tabular.current_table_data.is_empty();
            if has_rows {
                super::render_view_toggle(
                    tabular,
                    ui,
                    crate::models::structs::TableBottomView::Chart,
                    format!("{} Chart", egui_icons::icons::ICON_BAR_CHART.codepoint),
                    button_height,
                );
                if super::has_geometry_column(tabular) {
                    super::render_view_toggle(
                        tabular,
                        ui,
                        crate::models::structs::TableBottomView::Map,
                        format!("{} Map", egui_icons::icons::ICON_MAP.codepoint),
                        button_height,
                    );
                }
            }

            // Explain Button (shown if EXPLAIN output present)
            let has_explain = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .and_then(|t| t.explain_plan_json.as_ref())
                .is_some();
            if has_explain {
                let is_explain = tabular.table_bottom_view
                    == crate::models::structs::TableBottomView::Explain
                    && !tabular.show_message_panel
                    && !tabular.show_lint_panel;
                let explain_bg = if is_explain {
                    window_egui::style::theme_accent(ui.ctx())
                } else if ui.visuals().dark_mode {
                    egui::Color32::from_rgb(45, 45, 50)
                } else {
                    egui::Color32::from_rgb(225, 225, 230)
                };
                let explain_text_color = if is_explain {
                    egui::Color32::WHITE
                } else {
                    ui.visuals().text_color()
                };

                let explain_btn = egui::Button::new(
                    egui::RichText::new(format!(
                        "{} Explain",
                        egui_icons::icons::ICON_INSIGHTS.codepoint
                    ))
                    .small()
                    .strong()
                    .color(explain_text_color),
                )
                .fill(explain_bg)
                .corner_radius(egui::CornerRadius::same(4u8))
                .min_size(egui::vec2(0.0, button_height));

                if ui.add(explain_btn).clicked() {
                    tabular.table_bottom_view = crate::models::structs::TableBottomView::Explain;
                    tabular.show_message_panel = false;
                    tabular.show_lint_panel = false;
                }
            }
        });
    });
}

pub fn update_pagination_data(tabular: &mut window_egui::Tabular, all_data: Vec<Vec<String>>) {
    debug!("=== UPDATE_PAGINATION_DATA DEBUG ===");
    debug!("Received data rows: {}", all_data.len());
    if !all_data.is_empty() {
        debug!("First row sample: {:?}", all_data[0]);
    }

    tabular.all_table_data = all_data;
    tabular.total_rows = tabular.all_table_data.len();
    tabular.current_page = 0; // Reset to first page

    debug!(
        "After assignment - all_table_data.len(): {}",
        tabular.all_table_data.len()
    );
    debug!("After assignment - total_rows: {}", tabular.total_rows);
    debug!("====================================");

    update_current_page_data(tabular);

    // Initialize column widths when new data is loaded
    initialize_column_widths(tabular);
}

// Column width management methods
pub(crate) fn initialize_column_widths(tabular: &mut window_egui::Tabular) {
    let num_columns = tabular.current_table_headers.len();
    if num_columns > 0 {
        // Calculate initial column width based on available space
        let base_width = 180.0; // Base width per column
        tabular.column_widths = vec![base_width; num_columns];
    } else {
        tabular.column_widths.clear();
    }
}

pub(crate) fn get_column_width(tabular: &window_egui::Tabular, column_index: usize) -> f32 {
    tabular
        .column_widths
        .get(column_index)
        .copied()
        .unwrap_or(180.0)
        .max(tabular.min_column_width)
}

pub(crate) fn set_column_width(
    tabular: &mut window_egui::Tabular,
    column_index: usize,
    width: f32,
) {
    if column_index < tabular.column_widths.len() {
        // Only enforce minimum width, allow unlimited maximum width
        let safe_width = width.max(tabular.min_column_width);
        // Ensure we never have invalid floating point values
        let final_width = if safe_width.is_finite() && safe_width > 0.0 {
            safe_width
        } else {
            tabular.min_column_width
        };
        tabular.column_widths[column_index] = final_width;
    }
}

pub(crate) fn update_current_page_data(tabular: &mut window_egui::Tabular) {
    let start_index = tabular.current_page * tabular.page_size;
    let end_index =
        ((tabular.current_page + 1) * tabular.page_size).min(tabular.all_table_data.len());

    if start_index < tabular.all_table_data.len() {
        tabular.current_table_data = tabular.all_table_data[start_index..end_index].to_vec();
    } else {
        tabular.current_table_data.clear();
    }
}

pub(crate) fn next_page(tabular: &mut window_egui::Tabular) {
    if tabular.grid_refuse_while_dirty("changing page") {
        return;
    }
    // Check if we have a base query in the active tab for server-side pagination
    let has_base_query = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|tab| !tab.base_query.is_empty())
        .unwrap_or(false);

    if tabular.use_server_pagination && has_base_query {
        // Server-side pagination
        let total_pages = get_total_pages_server(tabular);
        if tabular.current_page < total_pages.saturating_sub(1) {
            tabular.current_page += 1;
            tabular.execute_paginated_query();
            clear_table_selection(tabular);
        }
    } else {
        // Client-side pagination (original behavior)
        let max_page = (tabular.total_rows.saturating_sub(1)) / tabular.page_size;
        if tabular.current_page < max_page {
            tabular.current_page += 1;
            update_current_page_data(tabular);
            clear_table_selection(tabular);
        }
    }
}

pub(crate) fn previous_page(tabular: &mut window_egui::Tabular) {
    if tabular.grid_refuse_while_dirty("changing page") {
        return;
    }
    // Check if we have a base query in the active tab for server-side pagination
    let has_base_query = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|tab| !tab.base_query.is_empty())
        .unwrap_or(false);

    if tabular.use_server_pagination && has_base_query {
        // Server-side pagination
        if tabular.current_page > 0 {
            tabular.current_page -= 1;
            tabular.execute_paginated_query();
            clear_table_selection(tabular);
        }
    } else {
        // Client-side pagination (original behavior)
        if tabular.current_page > 0 {
            tabular.current_page -= 1;
            update_current_page_data(tabular);
            clear_table_selection(tabular);
        }
    }
}

pub(crate) fn go_to_page(tabular: &mut window_egui::Tabular, page: usize) {
    if tabular.grid_refuse_while_dirty("changing page") {
        return;
    }
    // Check if we have a base query in the active tab for server-side pagination
    let has_base_query = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|tab| !tab.base_query.is_empty())
        .unwrap_or(false);

    if tabular.use_server_pagination && has_base_query {
        // Server-side pagination
        let total_pages = get_total_pages_server(tabular);
        if page < total_pages || tabular.actual_total_rows.is_none() {
            tabular.current_page = page;
            tabular.execute_paginated_query();
            clear_table_selection(tabular);
        }
    } else {
        // Client-side pagination (original behavior)
        let max_page = (tabular.total_rows.saturating_sub(1)) / tabular.page_size;
        if page <= max_page {
            tabular.current_page = page;
            update_current_page_data(tabular);
            clear_table_selection(tabular);
        }
    }
}

pub(crate) fn get_total_pages_server(tabular: &mut window_egui::Tabular) -> usize {
    // Avoid division by zero if page_size was restored as 0 from an older tab/session
    let ps = if tabular.page_size == 0 {
        100
    } else {
        tabular.page_size
    };
    if let Some(actual_total) = tabular.actual_total_rows {
        actual_total.div_ceil(ps) // Ceiling division
    } else {
        // Total belum diketahui: halaman berikutnya dianggap ada jika halaman
        // saat ini terisi penuh.
        let page_is_full = tabular.current_table_data.len() >= ps;
        tabular.current_page + 1 + usize::from(page_is_full)
    }
}

pub(crate) fn get_total_pages(tabular: &window_egui::Tabular) -> usize {
    if tabular.total_rows == 0 {
        // Return 1 page if we have headers (table structure exists) but no data
        if !tabular.current_table_headers.is_empty() {
            1
        } else {
            0
        }
    } else if tabular.page_size == 0 {
        1 // Avoid division by zero, fallback to 1 page
    } else {
        tabular.total_rows.div_ceil(tabular.page_size)
    }
}
