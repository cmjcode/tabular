use super::utils::parse_enum_values;
use super::{
    apply_sql_filter, copy_selected_as_markdown, copy_selected_as_sql_inserts,
    copy_selected_block_as_csv, copy_selected_columns_as_csv, copy_selected_rows_as_csv,
    export_selected_to_markdown, export_selected_to_sql_inserts, get_column_width,
    handle_column_click, handle_row_click, infer_current_table_name, initialize_column_widths,
    refresh_current_table_data, render_pagination_bar, render_visual_filter_panel,
    set_column_width, sort_table_data,
};
use crate::{export, spreadsheet::SpreadsheetOperations, window_egui};
use chrono::Timelike;
use eframe::egui;

pub(crate) fn render_table_data(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    // 1. Sedang mengeksekusi query: tampilkan spinner dan info eksekusi interaktif
    if tabular.query_execution_in_progress {
        render_executing_query_state(tabular, ui);
        render_pagination_bar(tabular, ui);
        return;
    }

    // Ambil header dari tab aktif bila current_table_headers kosong
    if tabular.current_table_headers.is_empty()
        && let Some(tab) = tabular.query_tabs.get(tabular.active_tab_index)
        && !tab.result_headers.is_empty()
    {
        tabular.current_table_headers = tab.result_headers.clone();
    }

    // View Chart / Map / Explain menggantikan grid; bar paginasi tetap tampil untuk berpindah view.
    if super::render_alternate_result_view(tabular, ui) {
        render_pagination_bar(tabular, ui);
        return;
    }

    // 2. Jika ada kolom header: cek apakah 0 rows pada mode query atau ada data/browse mode
    if !tabular.current_table_headers.is_empty() {
        if tabular.current_table_data.is_empty() && !tabular.is_table_browse_mode {
            // SELECT dengan 0 rows: tampilkan empty state card khusus query
            render_empty_select_result_state(tabular, ui);
        } else {
            let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(
                ui.ctx(),
                tabular.ui_mode,
            );

            // Toolbar: filter + spreadsheet actions (only in table browse mode)
            if tabular.is_table_browse_mode {
                let toolbar_height = if metrics.is_touch { 40.0 } else { 32.0 };
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), toolbar_height),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
                        ui.add_space(2.0);

                        // Visual Filter toggle button
                        let cond_count = tabular.visual_filter.conditions.len();
                        let filter_btn_text = if cond_count > 0 {
                            format!(
                                "{} Filter ({})",
                                egui_icons::icons::ICON_FILTER_LIST.codepoint,
                                cond_count
                            )
                        } else {
                            format!("{} Filter", egui_icons::icons::ICON_FILTER_LIST.codepoint)
                        };
                        let is_filter_open = tabular.visual_filter.is_open;
                        if ui
                            .selectable_label(
                                is_filter_open,
                                egui::RichText::new(filter_btn_text).strong(),
                            )
                            .on_hover_text("Open Visual Filter Builder")
                            .clicked()
                        {
                            tabular.visual_filter.is_open = !tabular.visual_filter.is_open;
                        }

                        // Cell Value Inspector button
                        let has_sel_cell = tabular.selected_cell.is_some();
                        if ui
                            .add_enabled(
                                has_sel_cell,
                                egui::Button::new(format!(
                                    "{} Inspect",
                                    egui_icons::icons::ICON_SEARCH.codepoint
                                )),
                            )
                            .on_hover_text(
                                "Inspect selected cell (JSON, Hex, Image, Raw Text) — Shortcut: ⌘I",
                            )
                            .clicked()
                        {
                            if let Some((r, c)) = tabular.selected_cell {
                                if let Some(row_data) = tabular.current_table_data.get(r) {
                                    if let Some(val) = row_data.get(c) {
                                        let col_name = tabular
                                            .current_table_headers
                                            .get(c)
                                            .cloned()
                                            .unwrap_or_else(|| format!("Col {}", c + 1));
                                        tabular.cell_inspector.open(
                                            crate::models::structs::cell_display(val).to_string(),
                                            col_name,
                                            r,
                                            c,
                                        );
                                    }
                                }
                            }
                        }

                        ui.separator();

                        ui.label(
                            egui::RichText::new(format!(
                                "{} WHERE:",
                                egui_icons::icons::ICON_SEARCH.codepoint
                            ))
                            .strong()
                            .size(if metrics.is_touch {
                                14.5
                            } else {
                                13.0
                            }),
                        );
                        let filter_width = (ui.available_width()
                            - if metrics.is_touch { 270.0 } else { 220.0 })
                        .max(140.0);
                        let input_height = if metrics.is_touch { 34.0 } else { 26.0 };
                        let filter_response = ui.add_sized(
                            [filter_width, input_height],
                            egui::TextEdit::singleline(&mut tabular.sql_filter_text)
                                .hint_text("column = 'value' AND col2 > 0")
                                .interactive(true),
                        );

                        if filter_response.has_focus() || filter_response.hovered() {
                            let visuals = ui.visuals();
                            let accent = if filter_response.has_focus() {
                                visuals.selection.stroke.color
                            } else {
                                visuals.widgets.hovered.bg_stroke.color
                            };
                            let rect = filter_response.rect.expand(1.5);
                            ui.painter().rect_stroke(
                                rect,
                                4.0,
                                egui::Stroke::new(1.4, accent),
                                egui::StrokeKind::Outside,
                            );
                        }

                        // Apply filter when:
                        // - Enter is pressed while the field has focus, or
                        // - The field loses focus (more forgiving than requiring `changed()`)
                        let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (filter_response.has_focus() && enter_pressed)
                            || filter_response.lost_focus()
                        {
                            apply_sql_filter(tabular);
                        }
                        let clear_btn_size =
                            egui::vec2(if metrics.is_touch { 34.0 } else { 26.0 }, input_height);
                        if ui
                            .add_sized(
                                clear_btn_size,
                                crate::window_egui::style::btn_secondary(
                                    egui_icons::icons::ICON_CLOSE.codepoint,
                                ),
                            )
                            .on_hover_text("Clear filter")
                            .clicked()
                        {
                            tabular.sql_filter_text.clear();
                            tabular.visual_filter.conditions.clear();
                            tabular.grid_ext.find.server_filter_active = false;
                            apply_sql_filter(tabular);
                        }
                    },
                );
                ui.add_space(2.0);

                if tabular.visual_filter.is_open {
                    render_visual_filter_panel(tabular, ui);
                    super::grid_ui::render_saved_filters_bar(tabular, ui);
                    ui.add_space(4.0);
                }

                ui.separator();
                ui.add_space(2.0);
            }

            // Fitur grid: preferensi per tabel, action bar (find, kolom,
            // rules, undo/redo, review & save), dan find bar.
            let mut grid_req = super::grid_state::GridRequests::default();
            super::grid_state::sync_table_context(tabular);
            super::grid_ui::render_grid_action_bar(tabular, ui, &mut grid_req);
            super::grid_ui::render_find_bar(tabular, ui);
            ui.add_space(2.0);
            let grid_marks = super::grid_ui::GridMarks::compute(tabular);
            let has_custom_order = super::grid_state::column_order(tabular).is_some();
            let db_type_for_menu = tabular
                .current_connection_id
                .and_then(|cid| super::grid_state::connection_db_type(tabular, cid));
            // Menu dokumen hanya untuk hasil find MongoDB yang punya `_id` per baris.
            let mongo_menu = crate::window_egui::mongo_document_editor::menu_available(tabular);

            // Store sort state locally to avoid borrowing issues
            let current_sort_column = tabular.sort_column;
            let current_sort_ascending = tabular.sort_ascending;
            let headers = tabular.current_table_headers.clone();
            let mut sort_requests = Vec::new();
            let mut row_sel_requests: Vec<(usize, egui::Modifiers)> = Vec::new();
            let mut col_sel_requests: Vec<(usize, egui::Modifiers)> = Vec::new();
            let mut cell_sel_requests: Vec<(usize, usize)> = Vec::new();
            let mut select_all_rows_request = false;
            // Defer actions that would mutate tabular during borrow of iter
            let mut start_edit_request: Option<(usize, usize)> = None;
            let mut cell_edit_text_update: Option<String> = None;
            // Defer any column width updates to avoid mut borrow in closures
            let mut deferred_width_updates: Vec<(usize, f32)> = Vec::new();
            let mut add_row_request: Option<usize> = None;
            let mut open_csv_import = false;
            let mut pin_toggle_requests: Vec<(String, bool)> = Vec::new();
            let mut clear_all_pins_request = false;
            let mut fk_nav_request: Option<(i64, String, String, String, String)> = None;

            // Ensure column widths are initialized
            if tabular.column_widths.len() != headers.len() {
                initialize_column_widths(tabular);
            }

            // Detect Foreign Keys for active table and map to column indices
            let conn_id = tabular.current_connection_id;
            let db_name = tabular
                .query_tabs
                .get(tabular.active_tab_index)
                .and_then(|t| t.database_name.clone())
                .unwrap_or_default();
            let curr_table = infer_current_table_name(tabular);
            let clean_table = curr_table.trim_matches(|c| c == '`' || c == '"' || c == '\'');

            // Peta FK per kolom di-cache di state grid (bukan query SQLite
            // tiap frame); lihat `grid_state::fk_by_column`.
            let fk_by_col_idx = if conn_id.is_some() {
                super::grid_state::fk_by_column(tabular, &headers, &db_name, clean_table)
            } else {
                std::sync::Arc::default()
            };

            // Urutan tampil kolom: pinned dulu, kolom tersembunyi dibuang,
            // urutan kustom (drag header) dihormati.
            let display_col_indices: Vec<usize> = super::grid_model::display_order(
                &headers,
                &tabular.pinned_columns,
                &super::grid_state::hidden_columns(tabular),
                super::grid_state::column_order(tabular).as_deref(),
            );
            let pinned_count = display_col_indices
                .iter()
                .filter(|&&i| tabular.pinned_columns.contains(&headers[i]))
                .count();
            let mut header_rects: Vec<(usize, egui::Rect)> = Vec::new();
            let mut header_drag_started: Option<usize> = None;

            // If this is an error table (usually 1 column, header contains "error"), set error column width to max
            let mut error_column_index: Option<usize> = None;
            if headers.len() == 1 && headers[0].to_lowercase().contains("error") {
                error_column_index = Some(0);
            } else {
                // If there is a column named "error" (case-insensitive), set its width to max
                for (i, h) in headers.iter().enumerate() {
                    if h.to_lowercase().contains("error") {
                        error_column_index = Some(i);
                        break;
                    }
                }
            }

            // Tata letak: sticky header + data scroll + reserved pagination bar.
            let touch_first = crate::window_egui::device_profile::touch_first(ui.ctx());
            let select_mode = tabular.grid_select_mode;
            let header_h = if metrics.is_touch { 42.0_f32 } else { 34.0_f32 };

            // ── Sticky header row ──────────────────────────────────────────────────
            let header_w = ui.available_width();
            let (header_alloc_rect, _) =
                ui.allocate_exact_size(egui::vec2(header_w, header_h), egui::Sense::hover());
            {
                let total_content_w: f32 = 60.0
                    + display_col_indices
                        .iter()
                        .map(|&i| {
                            if Some(i) == error_column_index {
                                get_column_width(tabular, i).max(100.0)
                            } else {
                                get_column_width(tabular, i).max(30.0)
                            }
                        })
                        .sum::<f32>();
                let content_rect = egui::Rect::from_min_size(
                    egui::pos2(
                        header_alloc_rect.min.x - tabular.data_scroll_x,
                        header_alloc_rect.min.y,
                    ),
                    egui::vec2(total_content_w.max(header_w), header_h),
                );
                let mut hdr_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(content_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Min)),
                );
                hdr_ui.set_clip_rect(header_alloc_rect);
                hdr_ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

                let mut current_header_x = 0.0_f32;

                // "No" header cell
                let no_col_w = 60.0_f32;
                hdr_ui.allocate_ui_with_layout(
                    [no_col_w, header_h].into(),
                    egui::Layout::left_to_right(egui::Align::Min),
                    |ui| {
                        let rect = egui::Rect::from_min_size(
                            egui::pos2(content_rect.min.x + current_header_x, content_rect.min.y),
                            egui::vec2(no_col_w, header_h),
                        );
                        let border_color = if ui.visuals().dark_mode {
                            egui::Color32::from_gray(60)
                        } else {
                            egui::Color32::from_gray(200)
                        };
                        let thin_stroke = egui::Stroke::new(0.5, border_color);
                        let (hdr_fill, _) = crate::window_egui::style::table_header_colors(
                            ui.visuals().dark_mode,
                            false,
                        );
                        ui.painter().rect_filled(rect, 0.0, hdr_fill);
                        ui.painter()
                            .line_segment([rect.left_top(), rect.right_top()], thin_stroke);
                        ui.painter()
                            .line_segment([rect.right_top(), rect.right_bottom()], thin_stroke);
                        ui.painter()
                            .line_segment([rect.right_bottom(), rect.left_bottom()], thin_stroke);
                        ui.painter()
                            .line_segment([rect.left_bottom(), rect.left_top()], thin_stroke);
                        let text_color = if ui.visuals().dark_mode {
                            egui::Color32::from_rgb(148, 163, 184)
                        } else {
                            egui::Color32::from_rgb(100, 116, 139)
                        };
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "No",
                            egui::FontId::proportional(if metrics.is_touch { 14.5 } else { 13.5 }),
                            text_color,
                        );
                        let resp = ui.allocate_response(rect.size(), egui::Sense::click());
                        if resp.clicked() {
                            select_all_rows_request = true;
                        }
                    },
                );
                current_header_x += no_col_w;

                // Column header cells (in display order with pinned columns first)
                for (vis_idx, &col_index) in display_col_indices.iter().enumerate() {
                    let header = &headers[col_index];
                    let is_pinned = tabular.pinned_columns.contains(header);
                    let is_last_pinned = is_pinned && (vis_idx + 1 == pinned_count);
                    let fk_info = fk_by_col_idx.get(&col_index);

                    let column_width = if Some(col_index) == error_column_index {
                        if get_column_width(tabular, col_index) <= 180.0 {
                            set_column_width(tabular, col_index, 600.0);
                        }
                        get_column_width(tabular, col_index).max(100.0)
                    } else {
                        get_column_width(tabular, col_index).max(30.0)
                    };
                    let col_rect = egui::Rect::from_min_size(
                        egui::pos2(content_rect.min.x + current_header_x, content_rect.min.y),
                        egui::vec2(column_width, header_h),
                    );
                    hdr_ui.allocate_ui_with_layout(
                        [column_width, header_h].into(),
                        egui::Layout::left_to_right(egui::Align::Min),
                        |ui| {
                            let rect = col_rect;
                            let border_color = if ui.visuals().dark_mode {
                                egui::Color32::from_gray(60)
                            } else {
                                egui::Color32::from_gray(200)
                            };
                            let thin_stroke = egui::Stroke::new(0.5, border_color);
                            let (hdr_fill, header_text_color) =
                                crate::window_egui::style::table_header_colors(
                                    ui.visuals().dark_mode,
                                    is_pinned,
                                );
                            ui.painter().rect_filled(rect, 0.0, hdr_fill);
                            ui.painter()
                                .line_segment([rect.left_top(), rect.right_top()], thin_stroke);
                            ui.painter().line_segment(
                                [rect.right_bottom(), rect.left_bottom()],
                                thin_stroke,
                            );
                            ui.painter()
                                .line_segment([rect.left_bottom(), rect.left_top()], thin_stroke);

                            // Right border: freeze divider if last pinned column
                            if is_last_pinned {
                                let freeze_color =
                                    crate::window_egui::style::theme_accent(ui.ctx());
                                ui.painter().line_segment(
                                    [rect.right_top(), rect.right_bottom()],
                                    egui::Stroke::new(2.5, freeze_color),
                                );
                            } else {
                                ui.painter().line_segment(
                                    [rect.right_top(), rect.right_bottom()],
                                    thin_stroke,
                                );
                            }

                            let sort_button_width = if metrics.is_touch { 40.0 } else { 26.0 };
                            let pin_button_width = if metrics.is_touch { 40.0 } else { 22.0 };
                            let total_buttons_w = sort_button_width + pin_button_width;

                            let label_rect = egui::Rect::from_min_max(
                                rect.min,
                                egui::pos2(
                                    (rect.max.x - total_buttons_w).max(rect.min.x),
                                    rect.max.y,
                                ),
                            );

                            let text_color = header_text_color;
                            let font_size = if metrics.is_touch { 14.0 } else { 13.0 };
                            let mut header_display_title = header.clone();
                            let invisible_count =
                                grid_marks.invisible_cols.get(&col_index).copied();
                            if invisible_count.is_some() {
                                header_display_title = format!("{} {}", egui_icons::icons::ICON_WARNING.codepoint, header_display_title);
                            }
                            if fk_info.is_some() {
                                header_display_title = format!(
                                    "{} {}",
                                    egui_icons::icons::ICON_LINK.codepoint,
                                    header_display_title
                                );
                            }
                            let max_header_chars =
                                ((label_rect.width() / 8.0).floor() as usize).max(3);
                            let display_header =
                                if header_display_title.chars().count() > max_header_chars {
                                    format!(
                                        "{}...",
                                        header_display_title
                                            .chars()
                                            .take(max_header_chars.saturating_sub(3))
                                            .collect::<String>()
                                    )
                                } else {
                                    header_display_title
                                };
                            ui.painter().text(
                                label_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                &display_header,
                                egui::FontId::proportional(font_size),
                                text_color,
                            );

                            // Pin column button
                            let pin_rect = egui::Rect::from_min_max(
                                egui::pos2(
                                    (rect.max.x - total_buttons_w).max(rect.min.x),
                                    rect.min.y,
                                ),
                                egui::pos2(
                                    (rect.max.x - sort_button_width).max(rect.min.x),
                                    rect.max.y,
                                ),
                            );
                            let pin_response = ui.interact(
                                pin_rect,
                                egui::Id::new(("col_pin_btn", col_index)),
                                egui::Sense::click(),
                            );
                            if pin_response.hovered() {
                                ui.painter().rect_filled(
                                    pin_rect.shrink(2.0),
                                    3.0,
                                    if ui.visuals().dark_mode {
                                        egui::Color32::from_white_alpha(15)
                                    } else {
                                        egui::Color32::from_black_alpha(15)
                                    },
                                );
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let pin_icon_color = if is_pinned {
                                crate::window_egui::style::theme_accent(ui.ctx())
                            } else if pin_response.hovered() {
                                ui.visuals().text_color()
                            } else {
                                ui.visuals().text_color().gamma_multiply(0.2)
                            };
                            ui.painter().text(
                                pin_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                egui_icons::icons::ICON_PUSH_PIN.codepoint,
                                egui::FontId::proportional(11.0),
                                pin_icon_color,
                            );
                            let pin_tooltip = if is_pinned {
                                format!("Column '{}' is pinned (click to unpin)", header)
                            } else {
                                format!("Pin column '{}' to left (freeze column)", header)
                            };
                            let pin_response = pin_response.on_hover_text(pin_tooltip);
                            if pin_response.clicked() {
                                pin_toggle_requests.push((header.clone(), !is_pinned));
                            }

                            // Sort button
                            let (is_sorted_column, is_asc) =
                                if current_sort_column == Some(col_index) {
                                    (true, current_sort_ascending)
                                } else {
                                    (false, false)
                                };
                            let sort_rect = egui::Rect::from_min_max(
                                egui::pos2(
                                    (rect.max.x - sort_button_width).max(rect.min.x),
                                    rect.min.y,
                                ),
                                rect.max,
                            );
                            let sort_response = ui.interact(
                                sort_rect,
                                egui::Id::new(("col_sort_btn", col_index)),
                                egui::Sense::click(),
                            );
                            if sort_response.hovered() {
                                ui.painter().rect_filled(
                                    sort_rect.shrink(2.0),
                                    4.0,
                                    if ui.visuals().dark_mode {
                                        egui::Color32::from_white_alpha(10)
                                    } else {
                                        egui::Color32::from_black_alpha(10)
                                    },
                                );
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let icon_color = if is_sorted_column {
                                crate::window_egui::style::theme_accent(ui.ctx())
                            } else if sort_response.hovered() {
                                ui.visuals().text_color()
                            } else {
                                ui.visuals().text_color().gamma_multiply(0.3)
                            };
                            let center = sort_rect.center();
                            let icon_size = header_h.min(sort_button_width) * 0.5;
                            let half_sz = icon_size * 0.35;
                            if is_sorted_column {
                                if is_asc {
                                    ui.painter().add(egui::Shape::convex_polygon(
                                        vec![
                                            center + egui::vec2(0.0, -half_sz),
                                            center + egui::vec2(-half_sz, half_sz),
                                            center + egui::vec2(half_sz, half_sz),
                                        ],
                                        icon_color,
                                        egui::Stroke::NONE,
                                    ));
                                } else {
                                    ui.painter().add(egui::Shape::convex_polygon(
                                        vec![
                                            center + egui::vec2(0.0, half_sz),
                                            center + egui::vec2(-half_sz, -half_sz),
                                            center + egui::vec2(half_sz, -half_sz),
                                        ],
                                        icon_color,
                                        egui::Stroke::NONE,
                                    ));
                                }
                            } else {
                                let dash_rect = egui::Rect::from_center_size(
                                    center,
                                    egui::vec2(icon_size * 0.7, 2.5),
                                );
                                ui.painter().rect_filled(dash_rect, 1.0, icon_color);
                            }
                            if sort_response.clicked() {
                                let new_ascending = if current_sort_column == Some(col_index) {
                                    !current_sort_ascending
                                } else {
                                    true
                                };
                                sort_requests.push((col_index, new_ascending));
                            }
                            // Klik = pilih kolom; drag = ubah urutan kolom di grid.
                            let header_click_resp = ui.interact(
                                label_rect,
                                egui::Id::new(("col_hdr_s", col_index)),
                                egui::Sense::click_and_drag(),
                            );
                            header_rects.push((col_index, rect));
                            if header_click_resp.drag_started() {
                                header_drag_started = Some(col_index);
                            }
                            if let Some(fk) = fk_info {
                                header_click_resp.clone().on_hover_text(format!(
                                    "{} Foreign Key -> {}.{}",
                                    egui_icons::icons::ICON_LINK.codepoint,
                                    fk.referenced_table_name,
                                    fk.referenced_column_name
                                ));
                            }
                            if let Some(count) = invisible_count {
                                header_click_resp.clone().on_hover_text(format!(
                                    "{} {} loaded value(s) contain invisible characters (tab, CR, NBSP or zero-width)",
                                    egui_icons::icons::ICON_WARNING.codepoint,
                                    count
                                ));
                            }
                            if header_click_resp.clicked() {
                                let modifiers = ui.input(|i| i.modifiers);
                                col_sel_requests.push((col_index, modifiers));
                            }

                            // Header context menu
                            header_click_resp.context_menu(|ui| {
                                ui.set_min_width(160.0);
                                ui.vertical(|ui| {
                                    let pin_text = if is_pinned {
                                        format!("{} Unpin Column '{}'", egui_icons::icons::ICON_PUSH_PIN.codepoint, header)
                                    } else {
                                        format!("{} Pin Column '{}' to Left", egui_icons::icons::ICON_PUSH_PIN.codepoint, header)
                                    };
                                    if ui.button(pin_text).clicked() {
                                        pin_toggle_requests.push((header.clone(), !is_pinned));
                                        ui.close();
                                    }
                                    if !tabular.pinned_columns.is_empty()
                                        && ui.button(format!("{} Unpin All Columns", egui_icons::icons::ICON_PUSH_PIN.codepoint)).clicked()
                                    {
                                        clear_all_pins_request = true;
                                        ui.close();
                                    }
                                    ui.separator();
                                    if ui
                                        .button(
                                            if current_sort_column == Some(col_index)
                                                && current_sort_ascending
                                            {
                                                format!("{} Sort Descending", egui_icons::icons::ICON_ARROW_DROP_DOWN.codepoint)
                                            } else {
                                                format!("{} Sort Ascending", egui_icons::icons::ICON_ARROW_DROP_UP.codepoint)
                                            },
                                        )
                                        .clicked()
                                    {
                                        let new_ascending =
                                            if current_sort_column == Some(col_index) {
                                                !current_sort_ascending
                                            } else {
                                                true
                                            };
                                        sort_requests.push((col_index, new_ascending));
                                        ui.close();
                                    }
                                    super::grid_ui::render_header_menu_extras(
                                        ui,
                                        header,
                                        tabular.is_table_browse_mode,
                                        has_custom_order,
                                        &mut grid_req,
                                    );
                                    if let Some(fk) = fk_info {
                                        ui.separator();
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} FK -> {}.{}",
                                                egui_icons::icons::ICON_LINK.codepoint,
                                                fk.referenced_table_name, fk.referenced_column_name
                                            ))
                                            .italics()
                                            .weak(),
                                        );
                                    }
                                });
                            });

                            // Resize handle
                            // Sebagian kecil saja di header: sisanya tombol sort dan pin.
                            let grab = if touch_first { 16.0 } else { 8.0 };
                            let handle_x = rect.max.x;
                            let handle_y = rect.min.y;
                            let resize_handle_rect = egui::Rect::from_min_size(
                                egui::pos2(handle_x - grab, handle_y),
                                egui::vec2(grab, header_h),
                            );
                            let resize_response =
                                ui.allocate_rect(resize_handle_rect, egui::Sense::drag());
                            if resize_response.hovered() || resize_response.dragged() {
                                let indicator_color =
                                    crate::window_egui::style::theme_accent(ui.ctx());
                                let dot_size = 1.5;
                                let dot_spacing = 2.0_f32;
                                let start_y = handle_y + 2.0;
                                let end_y = handle_y + header_h - 2.0;
                                for y in
                                    (start_y as i32..end_y as i32).step_by(dot_spacing as usize)
                                {
                                    ui.painter().circle_filled(
                                        egui::pos2(handle_x, y as f32),
                                        dot_size,
                                        indicator_color,
                                    );
                                }
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeColumn);
                            }
                            if resize_response.dragged() {
                                let new_width = column_width + resize_response.drag_delta().x;
                                deferred_width_updates.push((col_index, new_width));
                            }
                        },
                    );
                    current_header_x += column_width;
                }

                // Drag header untuk mengubah urutan kolom (hanya tampilan grid).
                if let Some(col) = header_drag_started {
                    tabular.grid_ext.dragging_column = Some(col);
                }
                if let Some(moving) = tabular.grid_ext.dragging_column {
                    let (pointer, down) =
                        hdr_ui.input(|i| (i.pointer.interact_pos(), i.pointer.primary_down()));
                    // Hanya kolom yang terlihat di area header yang bisa jadi target.
                    let target = pointer.and_then(|p| {
                        header_rects
                            .iter()
                            .filter(|(_, r)| r.intersects(header_alloc_rect))
                            .find(|(_, r)| p.x >= r.min.x && p.x < r.max.x)
                            .map(|(c, r)| (*c, *r, p.x > r.center().x))
                    });
                    if down {
                        if let Some((target_col, r, after)) = target
                            && target_col != moving
                        {
                            let x = if after { r.max.x } else { r.min.x };
                            hdr_ui
                                .painter()
                                .with_clip_rect(header_alloc_rect)
                                .line_segment(
                                    [egui::pos2(x, r.min.y), egui::pos2(x, r.max.y)],
                                    egui::Stroke::new(
                                        3.0,
                                        crate::window_egui::style::theme_accent(hdr_ui.ctx()),
                                    ),
                                );
                        }
                        hdr_ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
                    } else {
                        if let Some((target_col, _, after)) = target
                            && target_col != moving
                            && pointer.is_some_and(|p| header_alloc_rect.contains(p))
                            && let (Some(m), Some(t)) =
                                (headers.get(moving), headers.get(target_col))
                        {
                            grid_req.reorder = Some((m.clone(), t.clone(), after));
                        }
                        tabular.grid_ext.dragging_column = None;
                    }
                }
            }
            // ── Data scroll area ────────────────────────────────────────────────────
            // Keep bottom scrollbar tight against the bottom pagination bar (zero gap)
            ui.spacing_mut().item_spacing.y = 0.0;
            let pagination_bar_h = 36.0_f32;
            let data_h = (ui.available_height() - pagination_bar_h).max(20.0);
            let (data_rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), data_h),
                egui::Sense::hover(),
            );
            let mut scroll_child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(data_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
            );
            // Defer refresh action to avoid mutable borrow inside UI closures
            let mut refresh_request_data = false;

            // Virtual scroll: only render rows visible in the viewport.
            // Previous frame's scroll offset drives row range — 1-frame lag is imperceptible.
            let row_height = metrics.table_row_height;
            let total_rows = tabular.current_table_data.len();
            let prev_scroll_y = tabular.data_scroll_y;
            let first_row = ((prev_scroll_y / row_height) as usize).saturating_sub(3);
            let last_row =
                (((prev_scroll_y + data_h) / row_height).ceil() as usize + 4).min(total_rows);

            // Pre-compute total content width (matches sticky header formula)
            let total_content_w: f32 = 60.0
                + display_col_indices
                    .iter()
                    .map(|&i| {
                        if Some(i) == error_column_index {
                            get_column_width(tabular, i).max(100.0)
                        } else {
                            get_column_width(tabular, i).max(30.0)
                        }
                    })
                    .sum::<f32>();

            let mut table_sel_anchor = tabular.table_sel_anchor;
            let mut selected_cell = tabular.selected_cell;
            let mut table_dragging = tabular.table_dragging;
            let mut inspect_value_request: Option<(String, String, usize, usize)> = None;
            let mut open_plugin_modal = false;
            let tab: &window_egui::Tabular = &*tabular;
            let resolved_rules = super::grid_model::resolve_rules(&grid_marks.rules, &headers);

            let scroll_out = egui::ScrollArea::both()
                .id_salt("table_data_scroll")
                .horizontal_scroll_offset(tab.data_scroll_x)
                .auto_shrink([false, false])
                .show(&mut scroll_child, |ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    // Establish full content width so horizontal scrollbar is correct
                    ui.set_min_width(total_content_w);

                    // Zero-copy borrow of table data and row sets
                    let current_table_data = &tab.current_table_data;
                    let selected_rows = &tab.selected_rows;
                    let selected_row = tab.selected_row;
                    let newly_created_rows = &tab.newly_created_rows;

                    // Top spacer: allocate space for rows above the viewport
                    if first_row > 0 {
                        ui.add_space(first_row as f32 * row_height);
                    }

                    for (row_index, row) in current_table_data
                        .iter()
                        .enumerate()
                        .take(last_row)
                        .skip(first_row)
                    {
                        let is_selected_row = selected_rows.contains(&row_index)
                            || selected_row == Some(row_index);
                        let is_pending_delete = grid_marks.deleted.contains(&row_index);
                        let is_pending_insert = grid_marks.inserted.contains(&row_index);
                        let is_newly_created =
                            newly_created_rows.contains(&row_index) || is_pending_insert;
                        let (rule_row_color, rule_cell_colors) =
                            super::grid_model::evaluate_row_highlight(&resolved_rules, row);

                        let row_color = if is_pending_delete {
                            super::grid_ui::pending_delete_tint(ui.visuals().dark_mode)
                        } else if is_newly_created {
                            if ui.visuals().dark_mode {
                                egui::Color32::from_rgba_unmultiplied(50, 200, 100, 40)
                            } else {
                                egui::Color32::from_rgba_unmultiplied(150, 255, 180, 100)
                            }
                        } else if is_selected_row {
                            if ui.visuals().dark_mode {
                                egui::Color32::from_rgba_unmultiplied(100, 150, 255, 30)
                            } else {
                                egui::Color32::from_rgba_unmultiplied(200, 220, 255, 80)
                            }
                        } else if let Some(color) = rule_row_color {
                            super::grid_ui::tint(color, ui.visuals().dark_mode, false)
                        } else {
                            egui::Color32::TRANSPARENT
                        };

                        // Each row is a horizontal strip of fixed height
                        ui.allocate_ui_with_layout(
                            egui::vec2(total_content_w, row_height),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

                                let row_rect = ui.max_rect();
                                // Hover detection for the entire row
                                let pointer_pos = ui.input(|i| i.pointer.hover_pos());
                                let is_row_hovered = pointer_pos.is_some_and(|p| row_rect.contains(p));

                                // Alternating stripe background
                                if row_index % 2 == 1 {
                                    let stripe = if ui.visuals().dark_mode {
                                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 8)
                                    } else {
                                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 8)
                                    };
                                    ui.painter().rect_filled(row_rect, 0.0, stripe);
                                }
                                // Hover highlight (subtle) when not selected
                                if is_row_hovered && row_color == egui::Color32::TRANSPARENT {
                                    let hover_col = if ui.visuals().dark_mode {
                                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 8)
                                    } else {
                                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 8)
                                    };
                                    ui.painter().rect_filled(row_rect, 0.0, hover_col);
                                }

                                // Selection / new-row highlight
                                if row_color != egui::Color32::TRANSPARENT {
                                    ui.painter().rect_filled(row_rect, 3.0, row_color);
                                }

                                // ── Row number cell ──────────────────────────────────
                                ui.allocate_ui_with_layout(
                                    [60.0, row_height].into(),
                                    egui::Layout::top_down(egui::Align::Center),
                                    |ui| {
                                        let rect = ui.available_rect_before_wrap();
                                        let border_color = if ui.visuals().dark_mode {
                                            egui::Color32::from_gray(60)
                                        } else {
                                            egui::Color32::from_gray(200)
                                        };
                                        let thin_stroke = egui::Stroke::new(0.5, border_color);
                                        ui.painter().line_segment(
                                            [rect.left_top(), rect.right_top()],
                                            thin_stroke,
                                        );
                                        ui.painter().line_segment(
                                            [rect.right_top(), rect.right_bottom()],
                                            thin_stroke,
                                        );
                                        ui.painter().line_segment(
                                            [rect.right_bottom(), rect.left_bottom()],
                                            thin_stroke,
                                        );
                                        ui.painter().line_segment(
                                            [rect.left_bottom(), rect.left_top()],
                                            thin_stroke,
                                        );
                                        // Draw row number text centered
                                        let text_color = ui.visuals().text_color();
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            (row_index + 1).to_string(),
                                            egui::FontId::proportional(13.0),
                                            text_color,
                                        );
                                        // Clickable overlay for row selection
                                        let resp =
                                            ui.allocate_response(rect.size(), egui::Sense::click());
                                        if resp.clicked() {
                                            let modifiers = super::selection::click_modifiers(
                                                ui.input(|i| i.modifiers),
                                                select_mode,
                                            );
                                            row_sel_requests.push((row_index, modifiers));
                                        }
                                    },
                                );
                                for (vis_idx, &col_index) in display_col_indices.iter().enumerate() {
                                    let cell: &str = row.get(col_index).map(String::as_str).unwrap_or("");
                                    let is_pinned = tab.pinned_columns.contains(&headers[col_index]);
                                    let is_last_pinned = is_pinned && (vis_idx + 1 == pinned_count);
                                    let is_selected_cell =
                                        selected_cell == Some((row_index, col_index));
                                    let is_selected_col =
                                        tab.selected_columns.contains(&col_index);
                                    let fk_info = fk_by_col_idx.get(&col_index);
                                    let is_raw_value = super::grid_model::as_raw_sql(cell).is_some();
                                    let is_fk_link = fk_info.is_some()
                                        && !cell.is_empty()
                                        && !super::grid_model::is_null_cell(cell)
                                        && !is_raw_value;
                                    let rule_cell_color = rule_cell_colors
                                        .iter()
                                        .find(|(c, _)| *c == col_index)
                                        .map(|(_, color)| *color);

                                    let column_width = if Some(col_index) == error_column_index {
                                        get_column_width(tab, col_index).max(100.0)
                                    } else {
                                        get_column_width(tab, col_index).max(50.0)
                                    };
                                    // Culling horizontal: sel di luar area terlihat hanya
                                    // mengalokasikan ruangnya (tata letak dan lebar scroll
                                    // tetap sama) tanpa membangun widget/teks. Sel yang sedang
                                    // diedit selalu dirender agar editornya tidak kehilangan fokus.
                                    let cell_size = egui::vec2(column_width, row_height);
                                    if tab.spreadsheet_state.editing_cell != Some((row_index, col_index))
                                        && !ui.is_rect_visible(egui::Rect::from_min_size(
                                            ui.cursor().min,
                                            cell_size,
                                        ))
                                    {
                                        ui.allocate_space(cell_size);
                                        if table_dragging && !ui.input(|i| i.pointer.primary_down()) {
                                            table_dragging = false;
                                        }
                                        continue;
                                    }
                                    ui.allocate_ui_with_layout(
                                        cell_size,
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            let rect = ui.available_rect_before_wrap();
                                            // Pinned column background tint
                                            if is_pinned && !is_selected_cell && !is_selected_col {
                                                let pin_bg = if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgba_unmultiplied(255, 255, 255, 5)
                                                } else {
                                                    egui::Color32::from_rgba_unmultiplied(0, 0, 0, 5)
                                                };
                                                ui.painter().rect_filled(rect, 0.0, pin_bg);
                                            }
                                            // Column-selection overlay (row highlight already on row_rect)
                                            if is_selected_col {
                                                let overlay = if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgba_unmultiplied(
                                                        100, 255, 150, 20,
                                                    )
                                                } else {
                                                    egui::Color32::from_rgba_unmultiplied(
                                                        100, 200, 150, 40,
                                                    )
                                                };
                                                ui.painter().rect_filled(rect, 0.0, overlay);
                                            }
                                            // Multi-cell block overlay (between anchor and current selected cell)
                                            if let (Some((ar, ac)), Some((br, bc))) =
                                                (table_sel_anchor, selected_cell)
                                            {
                                                let rmin = ar.min(br);
                                                let rmax = ar.max(br);
                                                let cmin = ac.min(bc);
                                                let cmax = ac.max(bc);
                                                if row_index >= rmin
                                                    && row_index <= rmax
                                                    && col_index >= cmin
                                                    && col_index <= cmax
                                                {
                                                    let sel_color = if ui.visuals().dark_mode {
                                                        egui::Color32::from_rgba_unmultiplied(
                                                            255, 120, 40, 36,
                                                        )
                                                    } else {
                                                        egui::Color32::from_rgba_unmultiplied(
                                                            255, 140, 60, 70,
                                                        )
                                                    };
                                                    ui.painter().rect_filled(rect, 0.0, sel_color);
                                                }
                                            }
                                            // Penanda grid: sel diubah, hasil find, highlight rule.
                                            super::grid_ui::paint_cell_marks(
                                                ui,
                                                rect,
                                                &grid_marks,
                                                rule_cell_color,
                                                row_index,
                                                col_index,
                                            );
                                            let border_color = if ui.visuals().dark_mode {
                                                egui::Color32::from_gray(60)
                                            } else {
                                                egui::Color32::from_gray(200)
                                            };
                                            let thin_stroke = egui::Stroke::new(0.5, border_color);
                                            ui.painter().line_segment(
                                                [rect.left_top(), rect.right_top()],
                                                thin_stroke,
                                            );
                                            ui.painter().line_segment(
                                                [rect.right_bottom(), rect.left_bottom()],
                                                thin_stroke,
                                            );
                                            ui.painter().line_segment(
                                                [rect.left_bottom(), rect.left_top()],
                                                thin_stroke,
                                            );
                                            // Right border: freeze divider if last pinned column
                                            if is_last_pinned {
                                                let freeze_color = crate::window_egui::style::theme_accent(ui.ctx());
                                                ui.painter().line_segment(
                                                    [rect.right_top(), rect.right_bottom()],
                                                    egui::Stroke::new(2.5, freeze_color),
                                                );
                                            } else {
                                                ui.painter().line_segment(
                                                    [rect.right_top(), rect.right_bottom()],
                                                    thin_stroke,
                                                );
                                            }

                                            if is_selected_cell {
                                                let stroke = egui::Stroke::new(
                                                    2.0,
                                                    ui.visuals().selection.stroke.color,
                                                );
                                                ui.painter().rect_filled(
                                                    rect,
                                                    0.0,
                                                    ui.visuals().selection.bg_fill,
                                                );
                                                ui.painter().line_segment([
                                                    rect.left_top(), rect.right_top(),
                                                ], stroke);
                                                ui.painter().line_segment([
                                                    rect.right_top(), rect.right_bottom(),
                                                ], stroke);
                                                ui.painter().line_segment([
                                                    rect.right_bottom(), rect.left_bottom(),
                                                ], stroke);
                                                ui.painter().line_segment([
                                                    rect.left_bottom(), rect.left_top(),
                                                ], stroke);
                                            }
                                            let max_chars =
                                                ((column_width / 8.0).floor() as usize).max(10);
                                            // Dipinjam dari data baris; string baru hanya dibuat
                                            // bila teks memang dipotong. Panjang dicek tanpa
                                            // menghitung seluruh karakter sel.
                                            let shown = super::grid_model::display_value(cell);
                                            let (display_text, is_truncated) =
                                                super::grid_model::truncate_for_cell(&shown, max_chars);
                                            let mut fk_arrow: Option<egui::Rect> = None;
                                            let cell_response = ui.allocate_response(
                                                rect.size(),
                                                crate::window_egui::device_profile::item_sense(
                                                    ui.ctx(),
                                                    select_mode,
                                                ),
                                            );

                                            // DETACHED double click check
                                            cell_response.double_clicked();

                                            // ALLOW EDITING ALWAYS (for custom queries too)
                                            if cell_response.double_clicked() {
                                                // queue edit start to avoid mutable borrow inside iteration
                                                start_edit_request = Some((row_index, col_index));
                                            } else if cell_response.clicked() {
                                                let is_cmd = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
                                                if is_cmd && is_fk_link && let Some(fk) = fk_info {
                                                    if let Some(cid) = conn_id {
                                                        fk_nav_request = Some((
                                                            cid,
                                                            db_name.clone(),
                                                            fk.referenced_table_name.clone(),
                                                            fk.referenced_column_name.clone(),
                                                            cell.to_string(),
                                                        ));
                                                    }
                                                } else {
                                                    let shift = select_mode
                                                        || ui.input(|i| i.modifiers.shift);
                                                    if shift {
                                                        if table_sel_anchor.is_none() {
                                                            table_sel_anchor = Some(
                                                                selected_cell
                                                                    .unwrap_or((row_index, col_index)),
                                                            );
                                                        }
                                                        selected_cell =
                                                            Some((row_index, col_index));
                                                    } else {
                                                        cell_sel_requests.push((row_index, col_index));
                                                        table_sel_anchor = None;
                                                    }
                                                }
                                            }

                                            // Tanpa Cmd+klik: panah di sel FK terpilih membuka barisnya.
                                            if touch_first
                                                && is_fk_link
                                                && is_selected_cell
                                                && let (Some(fk), Some(cid)) = (fk_info, conn_id)
                                            {
                                                let side = rect.height();
                                                let jump = egui::Rect::from_min_max(
                                                    egui::pos2(rect.right() - side, rect.top()),
                                                    rect.max,
                                                );
                                                let jump_resp = ui.interact(
                                                    jump,
                                                    ui.id().with(("fk_jump", row_index, col_index)),
                                                    egui::Sense::click(),
                                                );
                                                fk_arrow = Some(jump);
                                                if jump_resp.clicked() {
                                                    fk_nav_request = Some((
                                                        cid,
                                                        db_name.clone(),
                                                        fk.referenced_table_name.clone(),
                                                        fk.referenced_column_name.clone(),
                                                        cell.to_string(),
                                                    ));
                                                }
                                            }

                                            // Attach hover text and cursor
                                            let mut cell_resp = cell_response;
                                            if is_fk_link && let Some(fk) = fk_info {
                                                // Teks tooltip dibuat hanya saat sel di-hover.
                                                cell_resp = cell_resp.on_hover_ui(|ui| {
                                                    ui.label(format!(
                                                        "{} Foreign Key -> {}.{}\nValue: {}\n(Cmd/Ctrl+Click or right-click to jump to record)",
                                                        egui_icons::icons::ICON_LINK.codepoint, fk.referenced_table_name, fk.referenced_column_name, cell
                                                    ));
                                                });
                                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                            } else if let Some(original) =
                                                grid_marks.updated.get(&(row_index, col_index))
                                            {
                                                cell_resp = cell_resp.on_hover_ui(|ui| {
                                                    ui.label(format!(
                                                        "{}\n\nOriginal value: {}",
                                                        shown,
                                                        super::grid_model::display_value(original)
                                                    ));
                                                });
                                            } else if is_pending_delete {
                                                cell_resp = cell_resp.on_hover_text(
                                                    "Row marked for deletion — Review & Save to commit, or Restore Row",
                                                );
                                            } else if is_truncated || !shown.is_empty() {
                                                cell_resp = cell_resp.on_hover_text(&*shown);
                                            }

                                            // Drag-to-select lifecycle
                                            if cell_resp.drag_started() {
                                                if table_sel_anchor.is_none() || select_mode {
                                                    table_sel_anchor =
                                                        Some((row_index, col_index));
                                                }
                                                selected_cell =
                                                    Some((row_index, col_index));
                                                table_dragging = true;
                                            }
                                            if table_dragging
                                                && ui.input(|i| i.pointer.primary_down())
                                                && cell_resp.hovered()
                                            {
                                                selected_cell =
                                                    Some((row_index, col_index));
                                            }
                                            if table_dragging
                                                && !ui.input(|i| i.pointer.primary_down())
                                            {
                                                table_dragging = false;
                                            }
                                            // Check if this cell is being edited
                                            let is_editing_this_cell =
                                                tabular.spreadsheet_state.editing_cell
                                                    == Some((row_index, col_index));

                                            if is_editing_this_cell {
                                                // Show TextEdit overlay for editing
                                                let mut text_edit_rect = rect;
                                                text_edit_rect = text_edit_rect.shrink(2.0); // Small margin

                                                // Store cell edit text in a local variable to avoid borrow conflict
                                                let mut edit_text = tab
                                                    .spreadsheet_state
                                                    .cell_edit_text
                                                    .clone();

                                                    ui.scope_builder(
                                                        egui::UiBuilder::new().max_rect(text_edit_rect),
                                                        |ui| {
                                                            // Safety net: keep the cell editor (ComboBox,
                                                            // date pickers, etc.) from painting outside the
                                                            // row it belongs to.
                                                            ui.set_clip_rect(text_edit_rect);
                                                            let valid_options = tab.spreadsheet_state.enum_options.clone();
                                                            // Determine if column is Date/DateTime
                                                            let mut is_date_type = false;
                                                            let mut is_datetime_type = false;
                                                            if let Some(meta) = &tab.current_column_metadata
                                                                && let Some(col_meta) = meta.get(col_index)
                                                            {
                                                                let t = col_meta.type_name.to_uppercase();
                                                                if t.contains("DATE") && !t.contains("TIME") {
                                                                    is_date_type = true;
                                                                } else if t.contains("DATETIME") || t.contains("TIMESTAMP") {
                                                                    is_datetime_type = true;
                                                                }
                                                            }

                                                            if let Some(options) = valid_options {
                                                                // Render ComboBox for ENUM types
                                                                // Compact padding so the combo fits the row
                                                                // height instead of the toolbar-sized default.
                                                                ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
                                                                let mut current_val = edit_text.clone();
                                                                let combo = egui::ComboBox::from_id_salt("enum_combo")
                                                                    .selected_text(&current_val)
                                                                    .height(200.0)
                                                                    .show_ui(ui, |ui| {
                                                                        let mut changed = false;
                                                                        for opt in options {
                                                                             if ui.selectable_value(&mut current_val, opt.clone(), &opt).clicked() {
                                                                                 changed = true;
                                                                             }
                                                                        }
                                                                        changed
                                                                    });

                                                                if combo.inner.unwrap_or(false) {
                                                                    edit_text = current_val;
                                                                }
                                                            } else if is_date_type {
                                                                // DATE Picker
                                                                ui.horizontal(|ui| {
                                                                    // jiff Date parses/prints ISO "%Y-%m-%d" natively
                                                                    let mut date_val: jiff::civil::Date = edit_text.parse()
                                                                        .unwrap_or_else(|_| jiff::Zoned::now().date());

                                                                    let changed = ui.add(
                                                                        egui_extras::DatePickerButton::new(&mut date_val)
                                                                            .id_salt("date_picker")
                                                                    ).changed();

                                                                    if changed {
                                                                        edit_text = date_val.to_string();
                                                                    }
                                                                });
                                                            } else if is_datetime_type {
                                                                // DATETIME Picker
                                                                ui.horizontal(|ui| {
                                                                    ui.spacing_mut().item_spacing.x = 4.0;
                                                                    // Parse as NaiveDateTime
                                                                    let mut dt_val = chrono::NaiveDateTime::parse_from_str(&edit_text, "%Y-%m-%d %H:%M:%S")
                                                                        .or_else(|_| chrono::NaiveDateTime::parse_from_str(&edit_text, "%Y-%m-%d %H:%M:%S%.f"))
                                                                        .unwrap_or_else(|_| chrono::Local::now().naive_local());

                                                                    let mut date_part = dt_val.date();
                                                                    // Bridge to jiff just for the picker; chrono stays the source of truth
                                                                    let mut jiff_date: jiff::civil::Date = date_part.to_string().parse()
                                                                        .unwrap_or_else(|_| jiff::Zoned::now().date());
                                                                    // Date Picker
                                                                    if ui.add(
                                                                        egui_extras::DatePickerButton::new(&mut jiff_date)
                                                                            .id_salt("datetime_date_picker")
                                                                    ).changed()
                                                                        && let Ok(new_date) =
                                                                            chrono::NaiveDate::parse_from_str(&jiff_date.to_string(), "%Y-%m-%d")
                                                                    {
                                                                        date_part = new_date;
                                                                        dt_val = chrono::NaiveDateTime::new(date_part, dt_val.time());
                                                                        edit_text = dt_val.format("%Y-%m-%d %H:%M:%S").to_string();
                                                                    }

                                                                    // Time Inputs (H/M/S)
                                                                    let mut h = dt_val.hour();
                                                                    let mut m = dt_val.minute();
                                                                    let mut s = dt_val.second();

                                                                    let dh = ui.add(egui::DragValue::new(&mut h).range(0..=23).suffix("h"));
                                                                    let dm = ui.add(egui::DragValue::new(&mut m).range(0..=59).suffix("m"));
                                                                    let ds = ui.add(egui::DragValue::new(&mut s).range(0..=59).suffix("s"));

                                                                    if (dh.changed() || dm.changed() || ds.changed())
                                                                        && let Some(new_time) =
                                                                            chrono::NaiveTime::from_hms_opt(h, m, s)
                                                                    {
                                                                        dt_val = chrono::NaiveDateTime::new(date_part, new_time);
                                                                        edit_text = dt_val
                                                                            .format("%Y-%m-%d %H:%M:%S")
                                                                            .to_string();
                                                                    }
                                                                });

                                                            } else {
                                                                // Render standard TextEdit
                                                                let text_edit = egui::TextEdit::singleline(
                                                                    &mut edit_text,
                                                                )
                                                                .desired_width(text_edit_rect.width())
                                                                .margin(egui::vec2(2.0, 2.0));

                                                                let response = ui.add(text_edit);

                                                                // Auto-focus the text edit when we start editing
                                                                if !response.has_focus() {
                                                                    response.request_focus();
                                                                }
                                                            }
                                                        },
                                                    );

                                                // Store the updated text to apply later
                                                cell_edit_text_update = Some(edit_text);
                                            } else if is_fk_link {
                                                // Foreign key hyperlink styled text
                                                let fk_color = if is_selected_cell {
                                                    if ui.visuals().dark_mode {
                                                        egui::Color32::WHITE
                                                    } else {
                                                        egui::Color32::BLACK
                                                    }
                                                } else if ui.visuals().dark_mode {
                                                    egui::Color32::from_rgb(110, 185, 255)
                                                } else {
                                                    egui::Color32::from_rgb(20, 110, 225)
                                                };
                                                let text_pos = rect.left_top() + egui::vec2(5.0, rect.height() * 0.5);
                                                let font_id = egui::FontId::default();
                                                let text_galley = ui.painter().layout_no_wrap(
                                                    display_text.to_string(),
                                                    font_id.clone(),
                                                    fk_color,
                                                );
                                                let text_w = text_galley.size().x;
                                                let text_h = text_galley.size().y;
                                                let text_rect = egui::Rect::from_min_size(
                                                    egui::pos2(text_pos.x, text_pos.y - text_h * 0.5),
                                                    egui::vec2(text_w, text_h),
                                                );
                                                ui.painter().galley(text_rect.min, text_galley, fk_color);

                                                // Hyperlink underline
                                                let underline_y = text_rect.max.y + 1.0;
                                                ui.painter().line_segment(
                                                    [egui::pos2(text_rect.min.x, underline_y), egui::pos2(text_rect.min.x + text_w, underline_y)],
                                                    egui::Stroke::new(1.0, fk_color.gamma_multiply(0.7)),
                                                );

                                                // Small ↗ icon
                                                if rect.width() > text_w + 24.0 {
                                                    ui.painter().text(
                                                        egui::pos2(text_rect.max.x + 3.0, text_pos.y),
                                                        egui::Align2::LEFT_CENTER,
                                                        "↗",
                                                        egui::FontId::proportional(11.0),
                                                        fk_color.gamma_multiply(0.75),
                                                    );
                                                }
                                            } else {
                                                // Show normal cell text
                                                let col_type_hint = tab
                                                    .current_column_metadata
                                                    .as_ref()
                                                    .and_then(|meta| meta.get(col_index))
                                                    .map(|m| m.type_name.as_str());

                                                let (type_color, is_null) =
                                                    crate::window_egui::style::table_cell_style(
                                                        cell,
                                                        col_type_hint,
                                                        ui.visuals().dark_mode,
                                                    );

                                                let draw_color = if is_selected_cell {
                                                    if ui.visuals().dark_mode {
                                                        egui::Color32::WHITE
                                                    } else {
                                                        egui::Color32::BLACK
                                                    }
                                                } else {
                                                    type_color
                                                };

                                                if is_null {
                                                    super::grid_ui::paint_cell_text(
                                                        ui,
                                                        rect,
                                                        &display_text,
                                                        egui::FontId::proportional(12.5),
                                                        draw_color,
                                                        true,
                                                        false,
                                                        is_pending_delete,
                                                    );
                                                } else if is_raw_value {
                                                    // DEFAULT / NOW() / '' belum dikirim ke server.
                                                    super::grid_ui::paint_cell_text(
                                                        ui,
                                                        rect,
                                                        &display_text,
                                                        egui::FontId::proportional(12.5),
                                                        crate::window_egui::style::theme_accent(ui.ctx()),
                                                        true,
                                                        false,
                                                        is_pending_delete,
                                                    );
                                                } else {
                                                    super::grid_ui::paint_cell_text(
                                                        ui,
                                                        rect,
                                                        &display_text,
                                                        egui::FontId::default(),
                                                        draw_color,
                                                        false,
                                                        grid_marks.show_invisibles,
                                                        is_pending_delete,
                                                    );
                                                }
                                            }
                                            if let Some(jump) = fk_arrow {
                                                ui.painter().text(
                                                    jump.center(),
                                                    egui::Align2::CENTER_CENTER,
                                                    egui_icons::icons::ICON_ARROW_FORWARD.codepoint,
                                                    egui::FontId::proportional(
                                                        crate::window_egui::style::tokens::TEXT_HEADING,
                                                    ),
                                                    crate::window_egui::style::theme_accent(ui.ctx()),
                                                );
                                            }
                                            cell_resp.context_menu(|ui| {
                                                ui.set_min_width(160.0);
                                                ui.vertical(|ui| {
                                                    let column_name = headers
                                                        .get(col_index)
                                                        .cloned()
                                                        .unwrap_or_default();
                                                    super::grid_ui::render_cell_menu_extras(
                                                        ui,
                                                        &super::grid_ui::CellMenuCtx {
                                                            row: row_index,
                                                            col: col_index,
                                                            column: &column_name,
                                                            value: cell,
                                                            browse: tab.is_table_browse_mode,
                                                            fk: fk_info,
                                                            pending_delete: is_pending_delete,
                                                            pending_insert: is_pending_insert,
                                                            db_type: db_type_for_menu.as_ref(),
                                                            selected_rows: &tab.selected_rows,
                                                        },
                                                        &mut grid_req,
                                                    );
                                                    if is_fk_link && let Some(fk) = fk_info && let Some(cid) = conn_id {
                                                        if ui.button(format!("{} Open {}.{} = '{}'", egui_icons::icons::ICON_LINK.codepoint, fk.referenced_table_name, fk.referenced_column_name, cell)).clicked() {
                                                            fk_nav_request = Some((
                                                                cid,
                                                                db_name.clone(),
                                                                fk.referenced_table_name.clone(),
                                                                fk.referenced_column_name.clone(),
                                                                cell.to_string(),
                                                            ));
                                                            ui.close();
                                                        }
                                                        ui.separator();
                                                    }
                                                    let col_name = headers.get(col_index).cloned().unwrap_or_default();
                                                    if tab.pinned_columns.contains(&col_name) {
                                                        if ui.button(format!("{} Unpin Column '{}'", egui_icons::icons::ICON_PUSH_PIN.codepoint, col_name)).clicked() {
                                                            pin_toggle_requests.push((col_name.clone(), false));
                                                            ui.close();
                                                        }
                                                    } else {
                                                        if ui.button(format!("{} Pin Column '{}' to Left", egui_icons::icons::ICON_PUSH_PIN.codepoint, col_name)).clicked() {
                                                            pin_toggle_requests.push((col_name.clone(), true));
                                                            ui.close();
                                                        }
                                                    }
                                                    ui.separator();
                                                    if mongo_menu {
                                                        use crate::window_egui::mongo_document_editor::MongoDocAction as Doc;
                                                        for (action, icon, label) in [
                                                            (Doc::Edit, egui_icons::icons::ICON_EDIT, "Edit Document…"),
                                                            (Doc::Duplicate, egui_icons::icons::ICON_CONTENT_COPY, "Duplicate Document…"),
                                                            (Doc::Delete, egui_icons::icons::ICON_DELETE, "Delete Document…"),
                                                        ] {
                                                            if ui.button(format!("{} {label}", icon.codepoint)).clicked() {
                                                                grid_req.mongo_doc = Some((action, Some(row_index)));
                                                                ui.close();
                                                            }
                                                        }
                                                        ui.separator();
                                                    }
                                                    if ui.button(format!("{} Refresh Data", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                                                        refresh_request_data = true;
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if tab.is_table_browse_mode
                                                        && ui.button(format!("{} Add New Row", egui_icons::icons::ICON_ADD.codepoint)).clicked()
                                                    {
                                                        add_row_request = Some(0);
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if ui.button(format!("{} Inspect Value (JSON / Hex / Image)…", egui_icons::icons::ICON_SEARCH.codepoint)).clicked() {
                                                        let col_title = tab.current_table_headers.get(col_index).cloned().unwrap_or_else(|| format!("Col {}", col_index + 1));
                                                        inspect_value_request = Some((cell.to_string(), col_title, row_index, col_index));
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Copy Cell Value", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked() {
                                                        ui.ctx().copy_text(shown.to_string());
                                                        ui.close();
                                                    }
                                                    if table_sel_anchor.is_some()
                                                        && selected_cell.is_some()
                                                        && ui
                                                            .button(format!("{} Copy Selection as CSV", egui_icons::icons::ICON_DESCRIPTION.codepoint))
                                                            .clicked()
                                                    {
                                                        if let (Some(a), Some(b)) = (
                                                            table_sel_anchor,
                                                            selected_cell,
                                                        ) && let Some(csv) = copy_selected_block_as_csv(tab, a, b)
                                                        {
                                                            ui.ctx().copy_text(csv);
                                                        }
                                                        ui.close();
                                                    }
                                                    let db_type = tab
                                                        .current_connection_id
                                                        .and_then(|cid| {
                                                            tab
                                                                .connections
                                                                .iter()
                                                                .find(|c| c.id == Some(cid))
                                                        })
                                                        .map(|c| c.connection_type.clone());
                                                    if ui.button(format!("{} Copy Selection as SQL INSERTs", egui_icons::icons::ICON_DATABASE.codepoint)).clicked() {
                                                        if let Some(sql) = copy_selected_as_sql_inserts(tab, db_type.as_ref()) {
                                                            ui.ctx().copy_text(sql);
                                                        }
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Copy Selection as Markdown Table", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                                        if let Some(md) = copy_selected_as_markdown(tab) {
                                                            ui.ctx().copy_text(md);
                                                        }
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export Selection as SQL INSERTs...", egui_icons::icons::ICON_DATABASE.codepoint)).clicked() {
                                                        export_selected_to_sql_inserts(tab, db_type.as_ref());
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export Selection as Markdown Table…", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                                        export_selected_to_markdown(tab);
                                                        ui.close();
                                                    }
                                                    if let Some(selected_row_idx) =
                                                        tab.selected_row
                                                        && ui.button(format!("{} Copy Row as CSV", egui_icons::icons::ICON_DESCRIPTION.codepoint)).clicked()
                                                    {
                                                        if let Some(row_data) = tab
                                                            .current_table_data
                                                            .get(selected_row_idx)
                                                        {
                                                            let csv_row = row_data
                                                                .iter()
                                                                .map(|cell| super::grid_model::display_value(cell))
                                                                .map(|cell| {
                                                                    if cell.contains(',')
                                                                        || cell.contains('"')
                                                                        || cell.contains('\n')
                                                                    {
                                                                        format!(
                                                                            "\"{}\"",
                                                                            cell.replace(
                                                                                '"', "\"\""
                                                                            )
                                                                        )
                                                                    } else {
                                                                        cell.into_owned()
                                                                    }
                                                                })
                                                                .collect::<Vec<_>>()
                                                                .join(",");
                                                            ui.ctx().copy_text(csv_row);
                                                        }
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    if tab.use_server_pagination {
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "Server pagination: export covers the loaded page only",
                                                            )
                                                            .small()
                                                            .weak(),
                                                        );
                                                    }
                                                    if ui.button(format!("{} Export to CSV", egui_icons::icons::ICON_DESCRIPTION.codepoint)).clicked() {
                                                        export::export_to_csv(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export to XLSX", egui_icons::icons::ICON_TABLE_CHART.codepoint)).clicked() {
                                                        export::export_to_xlsx(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export to JSON", egui_icons::icons::ICON_DATA_OBJECT.codepoint)).clicked() {
                                                        export::export_to_json(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export to Markdown", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked()
                                                    {
                                                        export::export_to_markdown(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui
                                                        .button(format!("{} Export as SQL INSERTs", egui_icons::icons::ICON_DATABASE.codepoint))
                                                        .clicked()
                                                    {
                                                        let db_type = tab
                                                            .current_connection_id
                                                            .and_then(|cid| {
                                                                tab
                                                                    .connections
                                                                    .iter()
                                                                    .find(|c| c.id == Some(cid))
                                                            })
                                                            .map(|c| c.connection_type.clone());
                                                        export::export_to_sql_inserts(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                            db_type.as_ref(),
                                                        );
                                                        ui.close();
                                                    }
                                                    if ui.button(format!("{} Export SQL Dump", egui_icons::icons::ICON_SAVE.codepoint)).clicked() {
                                                        let db_type = tab
                                                            .current_connection_id
                                                            .and_then(|cid| {
                                                                tab
                                                                    .connections
                                                                    .iter()
                                                                    .find(|c| c.id == Some(cid))
                                                            })
                                                            .map(|c| c.connection_type.clone());
                                                        export::export_to_sql_dump(
                                                            &tab.all_table_data,
                                                            &tab.current_table_headers,
                                                            &tab.current_table_name,
                                                            db_type.as_ref(),
                                                            tab.current_column_metadata.as_deref(),
                                                            Some(&tab.structure_columns),
                                                        );
                                                        ui.close();
                                                    }
                                                    ui.separator();
                                                    crate::window_egui::transfer_ui::result_menu_items(ui);
                                                    if ui.button(format!("{} Plugins & Code Generators (WASM)…", egui_icons::icons::ICON_EXTENSION.codepoint)).clicked() {
                                                        open_plugin_modal = true;
                                                        ui.close();
                                                    }
                                                    if tabular.is_table_browse_mode
                                                        && ui.button(format!("{} Import Data (CSV, JSON, Excel)…", egui_icons::icons::ICON_DOWNLOAD.codepoint)).clicked()
                                                    {
                                                        open_csv_import = true;
                                                        ui.close();
                                                    }
                                                });
                                            });
                                        },
                                    );
                                }
                            }, // end row allocate_ui_with_layout
                        ); // end row wrapper
                    } // end for row_index in first_row..last_row

                    // Bottom spacer: allocate space for rows below the viewport
                    let remaining_rows = total_rows.saturating_sub(last_row);
                    if remaining_rows > 0 {
                        ui.add_space(remaining_rows as f32 * row_height);
                    }

                    // Context menu on the scroll area background
                    let bg_resp = ui.interact(
                        ui.min_rect(),
                        egui::Id::new("table_data_bg"),
                        egui::Sense::hover(),
                    );
                    bg_resp.context_menu(|ui| {
                        ui.set_min_width(150.0);
                        ui.vertical(|ui| {
                            if ui.button(format!("{} Refresh Data", egui_icons::icons::ICON_REFRESH.codepoint)).clicked() {
                                refresh_request_data = true;
                                ui.close();
                            }
                            if mongo_menu
                                && ui.button(format!("{} Insert Document…", egui_icons::icons::ICON_ADD.codepoint)).clicked()
                            {
                                grid_req.mongo_doc = Some((
                                    crate::window_egui::mongo_document_editor::MongoDocAction::Insert,
                                    None,
                                ));
                                ui.close();
                            }
                            if table_sel_anchor.is_some()
                                && selected_cell.is_some()
                                && ui.button(format!("{} Copy Selection as CSV", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked()
                            {
                                if let (Some(a), Some(b)) =
                                    (table_sel_anchor, selected_cell)
                                    && let Some(csv) = copy_selected_block_as_csv(tab, a, b)
                                {
                                    ui.ctx().copy_text(csv);
                                }
                                ui.close();
                            }
                            let db_type_bg = tab
                                .current_connection_id
                                .and_then(|cid| {
                                    tab.connections.iter().find(|c| c.id == Some(cid))
                                })
                                .map(|c| c.connection_type.clone());
                            if ui.button(format!("{} Copy Selection as SQL INSERTs", egui_icons::icons::ICON_DATABASE.codepoint)).clicked() {
                                if let Some(sql) = copy_selected_as_sql_inserts(tab, db_type_bg.as_ref()) {
                                    ui.ctx().copy_text(sql);
                                }
                                ui.close();
                            }
                            if ui.button(format!("{} Copy Selection as Markdown Table", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                if let Some(md) = copy_selected_as_markdown(tab) {
                                    ui.ctx().copy_text(md);
                                }
                                ui.close();
                            }
                            if ui.button(format!("{} Export Selection as SQL INSERTs...", egui_icons::icons::ICON_DATABASE.codepoint)).clicked() {
                                export_selected_to_sql_inserts(tab, db_type_bg.as_ref());
                                ui.close();
                            }
                            if ui.button(format!("{} Export Selection as Markdown Table…", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                export_selected_to_markdown(tab);
                                ui.close();
                            }
                            if ui.button(format!("{} Export to CSV", egui_icons::icons::ICON_DESCRIPTION.codepoint)).clicked() {
                                export::export_to_csv(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                );
                                ui.close();
                            }
                            if ui.button(format!("{} Export to XLSX", egui_icons::icons::ICON_TABLE_CHART.codepoint)).clicked() {
                                export::export_to_xlsx(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                );
                                ui.close();
                            }
                            if ui.button(format!("{} Export to JSON", egui_icons::icons::ICON_DATA_OBJECT.codepoint)).clicked() {
                                export::export_to_json(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                );
                                ui.close();
                            }
                            if ui.button(format!("{} Export to Markdown", egui_icons::icons::ICON_EDIT_NOTE.codepoint)).clicked() {
                                export::export_to_markdown(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                );
                                ui.close();
                            }
                            if ui.button(format!("{} Export as SQL INSERTs", egui_icons::icons::ICON_DATABASE.codepoint)).clicked() {
                                let db_type = tab
                                    .current_connection_id
                                    .and_then(|cid| {
                                        tab.connections.iter().find(|c| c.id == Some(cid))
                                    })
                                    .map(|c| c.connection_type.clone());
                                export::export_to_sql_inserts(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                    db_type.as_ref(),
                                );
                                ui.close();
                            }
                            if ui.button(format!("{} Export SQL Dump", egui_icons::icons::ICON_SAVE.codepoint)).clicked() {
                                let db_type = tab
                                    .current_connection_id
                                    .and_then(|cid| {
                                        tab.connections.iter().find(|c| c.id == Some(cid))
                                    })
                                    .map(|c| c.connection_type.clone());
                                export::export_to_sql_dump(
                                    &tab.all_table_data,
                                    &tab.current_table_headers,
                                    &tab.current_table_name,
                                    db_type.as_ref(),
                                    tab.current_column_metadata.as_deref(),
                                    Some(&tab.structure_columns),
                                );
                                ui.close();
                            }
                            ui.separator();
                            crate::window_egui::transfer_ui::result_menu_items(ui);
                                                    if ui.button(format!("{} Plugins & Code Generators (WASM)…", egui_icons::icons::ICON_EXTENSION.codepoint)).clicked() {
                                open_plugin_modal = true;
                                ui.close();
                            }
                            if tab.is_table_browse_mode
                                && ui.button(format!("{} Import Data (CSV, JSON, Excel)…", egui_icons::icons::ICON_DOWNLOAD.codepoint)).clicked()
                            {
                                open_csv_import = true;
                                ui.close();
                            }
                            ui.separator();
                            if !tab.selected_rows.is_empty()
                                && ui.button(format!("{} Copy Selected Rows as CSV", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked()
                            {
                                if let Some(csv) = copy_selected_rows_as_csv(tab) {
                                    ui.ctx().copy_text(csv);
                                }
                                ui.close();
                            }
                            if !tab.selected_columns.is_empty()
                                && ui.button(format!("{} Copy Selected Columns as CSV", egui_icons::icons::ICON_CONTENT_COPY.codepoint)).clicked()
                            {
                                if let Some(csv) = copy_selected_columns_as_csv(tab) {
                                    ui.ctx().copy_text(csv);
                                }
                                ui.close();
                            }
                        });
                    });

                    // Scroll to selected cell — computed geometrically so it works
                    // even when the target cell is outside the rendered viewport.
                    if tab.scroll_to_selected_cell
                        && let Some((sel_row, sel_col)) = selected_cell {
                            let vis_pos = display_col_indices.iter().position(|&idx| idx == sel_col).unwrap_or(sel_col);
                            let col_x: f32 = 60.0
                                + display_col_indices[..vis_pos]
                                    .iter()
                                    .map(|&i| get_column_width(tab, i).max(50.0))
                                    .sum::<f32>();
                            let col_w = get_column_width(tab, sel_col).max(50.0);
                            let rect = egui::Rect::from_min_size(
                                egui::pos2(col_x, sel_row as f32 * row_height),
                                egui::vec2(col_w, row_height),
                            );
                            ui.scroll_to_rect(rect, Some(egui::Align::Center));
                        }
                });
            // Sync scroll offsets and deferred state mutations
            tabular.data_scroll_x = scroll_out.state.offset.x;
            tabular.data_scroll_y = scroll_out.state.offset.y;
            tabular.table_sel_anchor = table_sel_anchor;
            tabular.selected_cell = selected_cell;
            tabular.table_dragging = table_dragging;
            if let Some((val, col_title, r, c)) = inspect_value_request {
                tabular.cell_inspector.open(
                    crate::models::structs::cell_display(&val).to_string(),
                    col_title,
                    r,
                    c,
                );
            }
            if open_plugin_modal {
                tabular.settings_active_pref_tab = crate::window_egui::PrefTab::Plugins;
                tabular.show_settings_window = true;
            }
            // Execute deferred refresh after UI borrows are released
            if refresh_request_data {
                refresh_current_table_data(tabular);
            }
            // If editing a cell, support keyboard-only editing/navigation
            if let Some((erow, ecol)) = tabular.spreadsheet_state.editing_cell {
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let right = ui.input(|i| i.key_pressed(egui::Key::ArrowRight));
                let left = ui.input(|i| i.key_pressed(egui::Key::ArrowLeft));
                let down = ui.input(|i| i.key_pressed(egui::Key::ArrowDown));
                let up = ui.input(|i| i.key_pressed(egui::Key::ArrowUp));

                // Enter/Escape behavior (commit/cancel)
                if enter {
                    // Apply in-flight text from the overlay before committing
                    if let Some(new_text) = cell_edit_text_update.take() {
                        tabular.spreadsheet_state.cell_edit_text = new_text;
                    }
                    tabular.spreadsheet_finish_cell_edit(true);
                } else if esc {
                    tabular.spreadsheet_finish_cell_edit(false);
                }

                // Arrow key navigation while editing: commit current and move edit focus
                let mut target: Option<(usize, usize)> = None;
                if right {
                    if let Some(row_vec) = tabular.current_table_data.get(erow)
                        && ecol + 1 < row_vec.len()
                    {
                        target = Some((erow, ecol + 1));
                    }
                } else if left {
                    if ecol > 0 {
                        target = Some((erow, ecol - 1));
                    }
                } else if down {
                    if erow + 1 < tabular.current_table_data.len()
                        && let Some(next_row) = tabular.current_table_data.get(erow + 1)
                    {
                        let tcol = ecol.min(next_row.len().saturating_sub(1));
                        target = Some((erow + 1, tcol));
                    }
                } else if up
                    && erow > 0
                    && let Some(prev_row) = tabular.current_table_data.get(erow - 1)
                {
                    let tcol = ecol.min(prev_row.len().saturating_sub(1));
                    target = Some((erow - 1, tcol));
                }

                if let Some((tr, tc)) = target {
                    // Apply in-flight overlay text and commit current edit before moving
                    if let Some(new_text) = cell_edit_text_update.take() {
                        tabular.spreadsheet_state.cell_edit_text = new_text;
                    }
                    tabular.spreadsheet_finish_cell_edit(true);
                    tabular.selected_row = Some(tr);
                    tabular.selected_cell = Some((tr, tc));
                    tabular.table_recently_clicked = true;
                    tabular.scroll_to_selected_cell = true;
                    tabular.spreadsheet_start_cell_edit(tr, tc);
                }
            }
            // First, apply any live text changes captured from the TextEdit overlay
            // so that if we switch to a different cell, the previous cell's final text is preserved.
            if let Some(new_text) = cell_edit_text_update.take() {
                tabular.spreadsheet_state.cell_edit_text = new_text;
            }

            // Apply deferred pin requests
            for (col_name, should_pin) in pin_toggle_requests {
                if should_pin {
                    tabular.pinned_columns.insert(col_name.clone());
                    if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                        active_tab.pinned_columns.insert(col_name);
                    }
                } else {
                    tabular.pinned_columns.remove(&col_name);
                    if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                        active_tab.pinned_columns.remove(&col_name);
                    }
                }
            }
            if clear_all_pins_request {
                tabular.pinned_columns.clear();
                if let Some(active_tab) = tabular.query_tabs.get_mut(tabular.active_tab_index) {
                    active_tab.pinned_columns.clear();
                }
            }

            // Apply deferred selection changes after UI borrow ends
            if select_all_rows_request {
                if tabular.selected_rows.len() == tabular.current_table_data.len() {
                    tabular.selected_rows.clear();
                } else {
                    tabular.selected_rows.clear();
                    for r in 0..tabular.current_table_data.len() {
                        tabular.selected_rows.insert(r);
                    }
                }
            }
            for (row_idx, modifiers) in row_sel_requests {
                handle_row_click(tabular, row_idx, modifiers);
            }
            for (col_idx, modifiers) in col_sel_requests {
                handle_column_click(tabular, col_idx, modifiers);
                tabular.table_sel_anchor = None;
                tabular.table_dragging = false;
            }

            if let Some((r, c)) = cell_sel_requests.last().copied() {
                // If currently editing a different cell, commit and finish editing first
                if let Some(editing) = tabular.spreadsheet_state.editing_cell
                    && editing != (r, c)
                {
                    if let Some(new_text) = cell_edit_text_update.take() {
                        tabular.spreadsheet_state.cell_edit_text = new_text;
                    }
                    tabular.spreadsheet_finish_cell_edit(true);
                }
                tabular.selected_row = Some(r);
                tabular.selected_cell = Some((r, c));
                tabular.table_sel_anchor = None;
                tabular.table_dragging = false;
                tabular.table_recently_clicked = true; // Mark that table was clicked
            }

            // Keyboard shortcut for Value Inspector (Cmd+I / Ctrl+I)
            let is_cell_editing = tabular.spreadsheet_state.editing_cell.is_some();
            let inspect_shortcut = ui.input(|i| {
                (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::I)
            });
            if !is_cell_editing && inspect_shortcut {
                if let Some((r, c)) = tabular.selected_cell {
                    if let Some(row_data) = tabular.current_table_data.get(r) {
                        if let Some(val) = row_data.get(c) {
                            let col_name = tabular
                                .current_table_headers
                                .get(c)
                                .cloned()
                                .unwrap_or_else(|| format!("Col {}", c + 1));
                            tabular.cell_inspector.open(
                                crate::models::structs::cell_display(val).to_string(),
                                col_name,
                                r,
                                c,
                            );
                        }
                    }
                }
            }

            // Handle Foreign Key Navigation request
            if let Some((cid, dbn, target_table, target_col, filter_val)) = fk_nav_request {
                let conn = tabular
                    .connections
                    .iter()
                    .find(|c| c.id == Some(cid))
                    .cloned();
                let db_type = conn.as_ref().map(|c| &c.connection_type);
                let val_escaped = filter_val.replace('\'', "''");

                let query_sql = match db_type {
                    Some(crate::models::enums::DatabaseType::PostgreSQL) => {
                        if !dbn.is_empty() && dbn != "public" {
                            format!(
                                "SELECT * FROM \"{}\".\"{}\" WHERE \"{}\" = '{}' LIMIT 100;",
                                dbn, target_table, target_col, val_escaped
                            )
                        } else {
                            format!(
                                "SELECT * FROM \"{}\" WHERE \"{}\" = '{}' LIMIT 100;",
                                target_table, target_col, val_escaped
                            )
                        }
                    }
                    Some(crate::models::enums::DatabaseType::MySQL) => {
                        if !dbn.is_empty() {
                            format!(
                                "USE `{}`;\nSELECT * FROM `{}` WHERE `{}` = '{}' LIMIT 100;",
                                dbn, target_table, target_col, val_escaped
                            )
                        } else {
                            format!(
                                "SELECT * FROM `{}` WHERE `{}` = '{}' LIMIT 100;",
                                target_table, target_col, val_escaped
                            )
                        }
                    }
                    Some(crate::models::enums::DatabaseType::MsSQL) => {
                        if !dbn.is_empty() {
                            format!(
                                "USE [{}];\nSELECT TOP 100 * FROM [{}] WHERE [{}] = '{}';",
                                dbn, target_table, target_col, val_escaped
                            )
                        } else {
                            format!(
                                "SELECT TOP 100 * FROM [{}] WHERE [{}] = '{}';",
                                target_table, target_col, val_escaped
                            )
                        }
                    }
                    _ => {
                        format!(
                            "SELECT * FROM `{}` WHERE `{}` = '{}' LIMIT 100;",
                            target_table, target_col, val_escaped
                        )
                    }
                };

                let tab_title = format!("FK: {} ({}={})", target_table, target_col, filter_val);
                crate::editor::create_new_tab_with_connection_and_database(
                    tabular,
                    tab_title.clone(),
                    query_sql.clone(),
                    Some(cid),
                    if dbn.is_empty() {
                        None
                    } else {
                        Some(dbn.clone())
                    },
                );
                tabular.current_connection_id = Some(cid);
                tabular.reset_spreadsheet_state();
                tabular.current_table_name = format!(
                    "Table: {} (FK: {} = {})",
                    target_table, target_col, filter_val
                );

                tabular.is_table_browse_mode = false;
                tabular.run_query_for_active_tab(cid, query_sql.clone());
                tabular.toasts.info(format!(
                    "Navigated to FK: {}.{} = {}",
                    target_table, target_col, filter_val
                ));
            }

            if let Some((r, c)) = start_edit_request.take() {
                // If we're switching from one editing cell to another, commit the previous edit first
                if tabular.spreadsheet_state.editing_cell.is_some()
                    && tabular.spreadsheet_state.editing_cell != Some((r, c))
                {
                    tabular.scroll_to_selected_cell = true;
                    tabular.spreadsheet_finish_cell_edit(true);
                }
                tabular.selected_row = Some(r);
                tabular.selected_cell = Some((r, c));
                tabular.table_recently_clicked = true;

                tabular.spreadsheet_start_cell_edit(r, c);

                // Fetch ENUM options if applicable
                tabular.spreadsheet_state.enum_options = None;
                if let Some(conn_id) = tabular.current_connection_id {
                    // Check if we have precise metadata for this column (from query result)
                    // This allows ENUM lookup even for complex queries or when table name isn't in the tab title
                    let mut type_might_be_enum = false;
                    let table_name = if let Some(meta) = &tabular.current_column_metadata
                        && let Some(col_meta) = meta.get(c)
                    {
                        if let Some(t_name) = &col_meta.table_name
                            && !t_name.is_empty()
                        {
                            // Check type name if available
                            let t_type = col_meta.type_name.to_lowercase();
                            if t_type.contains("enum") || t_type.contains("set") {
                                type_might_be_enum = true;
                            }
                            t_name.clone()
                        } else {
                            // fallback
                            infer_current_table_name(tabular)
                        }
                    } else {
                        infer_current_table_name(tabular)
                    };

                    if !table_name.is_empty() && type_might_be_enum {
                        let clean_table =
                            table_name.trim_matches(|c| c == '`' || c == '"' || c == '\'');
                        let db_name = tabular
                            .query_tabs
                            .get(tabular.active_tab_index)
                            .and_then(|t| t.database_name.clone())
                            .unwrap_or_default();
                        if let (Some(cols), Some(col_name)) = (
                            crate::cache_data::get_columns_from_cache(
                                tabular,
                                conn_id,
                                &db_name,
                                clean_table,
                            ),
                            tabular.current_table_headers.get(c),
                        ) {
                            if cols.is_empty() {
                                tabular.cache_miss_request =
                                    Some((conn_id, db_name.clone(), clean_table.to_string()));
                            } else {
                                if let Some((_, type_str)) =
                                    cols.iter().find(|(name, _)| name == col_name)
                                {
                                    let lower_type = type_str.to_lowercase();
                                    if lower_type.starts_with("enum")
                                        || lower_type.starts_with("set")
                                    {
                                        tabular.spreadsheet_state.enum_options =
                                            parse_enum_values(type_str);
                                    }
                                }
                            }
                        } else {
                            tabular.cache_miss_request =
                                Some((conn_id, db_name.clone(), clean_table.to_string()));
                        }
                    }
                }
            }
            // (Cell edit text updates already applied above before changing edit target)

            // Open CSV import dialog for the current table
            if open_csv_import
                && let Some(conn_id) = tabular.current_connection_id
                && let Some(conn) = tabular.connections.iter().find(|c| c.id == Some(conn_id))
            {
                let db_type = conn.connection_type.clone();
                // Extract bare table name (strip "Table: " prefix if present)
                let raw = tabular.current_table_name.trim();
                let table_name = raw
                    .strip_prefix("Table:")
                    .map(str::trim)
                    .unwrap_or(raw)
                    .to_string();
                // Use current database from cache_miss_request context or best-effort
                // Walk items_tree recursively to find the database_name for this table
                fn find_db_name(
                    nodes: &[crate::models::structs::TreeNode],
                    conn_id: i64,
                    table: &str,
                ) -> Option<String> {
                    for n in nodes {
                        if n.connection_id == Some(conn_id)
                            && n.table_name
                                .as_deref()
                                .is_some_and(|t| t.eq_ignore_ascii_case(table))
                            && n.database_name.is_some()
                        {
                            return n.database_name.clone();
                        }
                        if let Some(found) = find_db_name(&n.children, conn_id, table) {
                            return Some(found);
                        }
                    }
                    None
                }
                let database_name: Option<String> =
                    find_db_name(&tabular.items_tree, conn_id, &table_name);
                let table_cols: Vec<String> = database_name
                    .as_deref()
                    .and_then(|db| {
                        crate::cache_data::get_columns_from_cache(tabular, conn_id, db, &table_name)
                    })
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(name, _)| name)
                    .collect();
                tabular.csv_import_state = Some(crate::models::structs::CsvImportState {
                    source: Default::default(),
                    connection_id: conn_id,
                    database_name,
                    table_name,
                    db_type,
                    file_path: None,
                    delimiter: ',',
                    has_header_row: true,
                    null_value: String::new(),
                    preview_headers: vec![],
                    preview_rows: vec![],
                    table_columns: table_cols,
                    column_mappings: vec![],
                    status: crate::models::structs::CsvImportStatus::Idle,
                    progress_message: String::new(),
                });
                tabular.show_csv_import_dialog = true;
            }

            if let Some(_ri) = add_row_request.take() {
                tabular.spreadsheet_add_row();
            }

            // Aksi fitur grid (menu, shortcut, drag header) setelah borrow render selesai.
            super::grid_ui::handle_grid_shortcuts(tabular, ui, &mut grid_req);
            super::grid_state::apply_grid_requests(tabular, grid_req);

            for (column_index, ascending) in sort_requests {
                sort_table_data(tabular, column_index, ascending);
            }
            // Apply any deferred column width updates now
            for (ci, w) in deferred_width_updates {
                set_column_width(tabular, ci, w);
            }

            // Reset scroll request flag after attempting scroll inside the ScrollArea
            if tabular.scroll_to_selected_cell {
                tabular.scroll_to_selected_cell = false;
            }
            // If there are no rows, display an explicit message under the header grid
            // if tabular.current_table_data.is_empty() {
            //     ui.add_space(4.0);
            //     ui.label(egui::RichText::new("0 rows").italics().weak());
            // }

            // (Pagination dipindahkan & kini dirender terpisah secara universal di akhir fungsi)
        }
    } else {
        // Tidak ada header: query non-SELECT (INSERT/UPDATE/DELETE/DDL), error, atau tab baru
        render_empty_or_status_state(tabular, ui);
    }

    render_pagination_bar(tabular, ui);
}

/// Helper badge kecil untuk metadata query (tipe statement, durasi, jumlah baris)
fn render_badge(ui: &mut egui::Ui, text: &str, color: egui::Color32) {
    let bg = if ui.visuals().dark_mode {
        color.linear_multiply(0.18)
    } else {
        color.linear_multiply(0.10)
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(egui::Stroke::new(1.0, color.linear_multiply(0.4)))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.0).color(color).strong());
        });
}

/// Potong string ke maksimal `max_chars` karakter tanpa memotong di tengah UTF-8
fn truncate_chars(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}...", &text[..idx]),
        None => text.to_string(),
    }
}

/// Wadah flat untuk state panel hasil (0 rows, error, sukses, idle): tanpa kartu berwarna,
/// menyatu dengan latar panel, dan scrollbar vertikal hanya muncul bila konten benar-benar overflow
fn render_flat_state_body<R>(
    ui: &mut egui::Ui,
    id_salt: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) {
    egui::ScrollArea::vertical()
        .id_salt(id_salt)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 14,
                    right: 14,
                    top: 10,
                    bottom: 10,
                })
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    add_contents(ui);
                });
        });
}

/// Helper kotak kode SQL monospace; tinggi dibatasi agar SQL panjang tidak mendorong panel hasil
fn render_sql_code_box(ui: &mut egui::Ui, sql: &str) {
    let bg = if ui.visuals().dark_mode {
        egui::Color32::from_rgb(18, 20, 25)
    } else {
        egui::Color32::from_rgb(244, 245, 248)
    };
    let stroke = if ui.visuals().dark_mode {
        egui::Stroke::new(1.0, egui::Color32::from_rgb(42, 45, 54))
    } else {
        egui::Stroke::new(1.0, egui::Color32::from_rgb(220, 224, 230))
    };
    egui::Frame::new()
        .fill(bg)
        .stroke(stroke)
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let display_sql = truncate_chars(sql, 600);
            egui::ScrollArea::both()
                .id_salt("sql_code_box_scroll")
                .max_height(96.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(display_sql)
                                .family(egui::FontFamily::Monospace)
                                .size(11.5),
                        )
                        .extend(),
                    );
                });
        });
}

/// Tampilan saat query sedang aktif dieksekusi di database
fn render_executing_query_state(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_millis(100));

    egui::ScrollArea::both()
        .id_salt("executing_query_scroll")
        .show(ui, |ui| {
            ui.add_space(36.0);
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Spinner::new()
                        .size(32.0)
                        .color(crate::window_egui::style::theme_accent(ui.ctx())),
                );
                ui.add_space(12.0);

                ui.label(
                    egui::RichText::new("Executing query...")
                        .strong()
                        .size(16.0),
                );

                let has_active_jobs = !tabular.jobs.active.is_empty();
                if has_active_jobs {
                    let min_start = tabular.jobs.active.values().map(|s| s.started_at).min();
                    if let Some(start) = min_start {
                        let elapsed = start.elapsed();
                        let elapsed_sec = elapsed.as_secs();
                        let elapsed_ms = elapsed.subsec_millis();
                        ui.label(
                            egui::RichText::new(format!(
                                "Elapsed: {}.{:01}s",
                                elapsed_sec,
                                elapsed_ms / 100
                            ))
                            .weak()
                            .size(12.5),
                        );
                    }
                }
                ui.add_space(12.0);

                let sql_preview = if !tabular.last_executed_sql.is_empty() {
                    &tabular.last_executed_sql
                } else if !tabular.editor.text.is_empty() {
                    &tabular.editor.text
                } else {
                    ""
                };

                if !sql_preview.is_empty() {
                    let display_sql = truncate_chars(sql_preview, 300);

                    let bg = if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(22, 24, 30)
                    } else {
                        egui::Color32::from_rgb(245, 246, 250)
                    };
                    let stroke = if ui.visuals().dark_mode {
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(45, 48, 58))
                    } else {
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(220, 224, 230))
                    };

                    egui::Frame::new()
                        .fill(bg)
                        .stroke(stroke)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.set_max_width(540.0);
                            ui.label(
                                egui::RichText::new(display_sql)
                                    .monospace()
                                    .size(11.5)
                                    .weak(),
                            );
                        });
                }

                ui.add_space(14.0);
                if ui
                    .add(egui::Button::new(
                        egui::RichText::new(format!(
                            "{} Cancel Query",
                            egui_icons::icons::ICON_CLOSE.codepoint
                        ))
                        .color(crate::window_egui::style::theme_danger(ui.ctx()))
                        .size(12.0),
                    ))
                    .clicked()
                {
                    tabular.cancel_all_active_query_jobs();
                }

                ui.add_space(24.0);
            });
        });
}

/// Tampilan saat query SELECT selesai dieksekusi tetapi mengembalikan 0 baris data
fn render_empty_select_result_state(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    render_flat_state_body(ui, "empty_select_scroll", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(egui::RichText::new(egui_icons::icons::ICON_SEARCH.codepoint).size(15.0));
            ui.label(egui::RichText::new("0 rows returned").strong().size(14.0));
            ui.add_space(4.0);
            render_badge(
                ui,
                "SELECT",
                crate::window_egui::style::theme_accent(ui.ctx()),
            );
            if tabular.last_execution_duration_ms > 0 {
                let dur_str = format!(
                    "{} {}",
                    egui_icons::icons::ICON_TIMER.codepoint,
                    crate::window_egui::query_jobs::format_duration_human(
                        tabular.last_execution_duration_ms
                    )
                );
                render_badge(ui, &dur_str, egui::Color32::from_rgb(100, 116, 139));
            }
            let col_count = tabular.current_table_headers.len();
            let col_str = format!(
                "{} column{}",
                col_count,
                if col_count == 1 { "" } else { "s" }
            );
            render_badge(
                ui,
                &col_str,
                crate::window_egui::style::theme_info(ui.ctx()),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !tabular.last_executed_sql.is_empty()
                    && ui
                        .add(crate::window_egui::style::btn_secondary(format!(
                            "{} Copy SQL",
                            egui_icons::icons::ICON_CONTENT_COPY.codepoint
                        )))
                        .clicked()
                {
                    ui.ctx().copy_text(tabular.last_executed_sql.clone());
                }
            });
        });

        if !tabular.last_executed_sql.is_empty() {
            ui.add_space(8.0);
            render_sql_code_box(ui, &tabular.last_executed_sql);
        }

        if !tabular.current_table_headers.is_empty() {
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new("Columns:").size(11.5).weak());
                ui.label(
                    egui::RichText::new(tabular.current_table_headers.join(", "))
                        .family(egui::FontFamily::Monospace)
                        .size(11.5)
                        .weak(),
                );
            });
        }
    });
}

/// Tampilan empty/status saat tidak ada header: query non-SELECT, DDL, error, atau tab baru
fn render_empty_or_status_state(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    let is_error =
        tabular.query_message_is_error || tabular.current_table_name.starts_with("Failed");
    let has_executed = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .map(|t| t.has_executed_query)
        .unwrap_or(false)
        || !tabular.last_executed_sql.is_empty();

    if is_error {
        render_error_card(tabular, ui);
        return;
    }

    if has_executed {
        render_mutation_success_card(tabular, ui);
        return;
    }

    render_idle_state(tabular, ui);
}

/// Tampilan flat ketika query gagal dieksekusi
fn render_error_card(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    render_flat_state_body(ui, "error_card_scroll", |ui| {
        let danger = crate::window_egui::style::theme_danger(ui.ctx());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(egui::RichText::new(egui_icons::icons::ICON_ERROR.codepoint).size(15.0));
            ui.label(
                egui::RichText::new("Query Execution Error")
                    .strong()
                    .size(14.0)
                    .color(danger),
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add(crate::window_egui::style::btn_secondary(format!("{} Copy Error", egui_icons::icons::ICON_CONTENT_COPY.codepoint)))
                    .clicked()
                {
                    ui.ctx().copy_text(tabular.query_message.clone());
                }
                if crate::window_egui::ai_fix::can_fix(tabular)
                    && ui
                        .add(crate::window_egui::style::btn_secondary(format!(
                            "{} Fix with AI",
                            egui_icons::icons::ICON_AUTO_FIX_HIGH.codepoint
                        )))
                        .on_hover_text(
                            "Ask AI for a corrected statement and review it as a diff before applying",
                        )
                        .clicked()
                {
                    crate::window_egui::ai_fix::start_fix(tabular);
                }
                if tabular.error_location_in_editor().is_some()
                    && ui
                        .add(crate::window_egui::style::btn_primary_ctx(
                            ui.ctx(),
                            "↪ Go to error in editor",
                        ))
                        .clicked()
                {
                    tabular.jump_to_error_location();
                }
            });
        });

        let err_text = if let Some(stripped) = tabular.query_message.strip_prefix("Error: ") {
            stripped.to_string()
        } else if !tabular.query_message.is_empty() {
            tabular.query_message.clone()
        } else {
            tabular.current_table_name.clone()
        };

        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(err_text)
                    .family(egui::FontFamily::Monospace)
                    .size(12.0)
                    .color(if ui.visuals().dark_mode {
                        egui::Color32::from_rgb(250, 160, 160)
                    } else {
                        egui::Color32::from_rgb(180, 20, 20)
                    }),
            )
            .wrap(),
        );

        if !tabular.last_executed_sql.is_empty() {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Executed SQL:").size(11.5).weak());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} Copy SQL",
                                    egui_icons::icons::ICON_CONTENT_COPY.codepoint
                                ))
                                .size(11.0)
                                .weak(),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(tabular.last_executed_sql.clone());
                    }
                });
            });
            ui.add_space(4.0);
            render_sql_code_box(ui, &tabular.last_executed_sql);
        }
    });
}

/// Tampilan flat ketika query non-SELECT / mutasi / DDL sukses
fn render_mutation_success_card(tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    render_flat_state_body(ui, "mutation_success_scroll", |ui| {
        let type_label = match tabular.last_statement_type {
            crate::models::structs::StatementType::Insert => "Insert statement completed",
            crate::models::structs::StatementType::Update => "Update statement completed",
            crate::models::structs::StatementType::Delete => "Delete statement completed",
            crate::models::structs::StatementType::Ddl => "DDL statement completed",
            crate::models::structs::StatementType::Transaction => "Transaction completed",
            _ => "Statement executed successfully",
        };

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.label(
                egui::RichText::new(egui_icons::icons::ICON_CHECK.codepoint)
                    .size(16.0)
                    .color(crate::window_egui::style::theme_success(ui.ctx()))
                    .strong(),
            );
            ui.label(egui::RichText::new(type_label).strong().size(14.0));
            ui.add_space(4.0);
            render_badge(
                ui,
                tabular.last_statement_type.as_str(),
                crate::window_egui::style::theme_accent(ui.ctx()),
            );
            if tabular.last_execution_duration_ms > 0 {
                let dur_str = format!(
                    "{} {}",
                    egui_icons::icons::ICON_TIMER.codepoint,
                    crate::window_egui::query_jobs::format_duration_human(
                        tabular.last_execution_duration_ms
                    )
                );
                render_badge(ui, &dur_str, egui::Color32::from_rgb(100, 116, 139));
            }
            if let Some(affected) = tabular.last_affected_rows {
                let aff_str = format!("{} row(s) affected", affected);
                render_badge(
                    ui,
                    &aff_str,
                    crate::window_egui::style::theme_success(ui.ctx()),
                );
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !tabular.last_executed_sql.is_empty()
                    && ui
                        .add(crate::window_egui::style::btn_secondary(format!(
                            "{} Copy SQL",
                            egui_icons::icons::ICON_CONTENT_COPY.codepoint
                        )))
                        .clicked()
                {
                    ui.ctx().copy_text(tabular.last_executed_sql.clone());
                }
            });
        });

        if !tabular.last_executed_sql.is_empty() {
            ui.add_space(8.0);
            render_sql_code_box(ui, &tabular.last_executed_sql);
        }

        if !tabular.query_message.is_empty() {
            ui.add_space(8.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&tabular.query_message)
                        .weak()
                        .size(11.5),
                )
                .wrap(),
            );
        }
    });
}

/// Tampilan idle ketika tab baru dibuka dan belum ada query yang dijalankan
fn render_idle_state(_tabular: &mut window_egui::Tabular, ui: &mut egui::Ui) {
    render_flat_state_body(ui, "idle_state_scroll", |ui| {
        ui.add_space(12.0);
        ui.vertical_centered(|ui| {
            ui.label(
                egui::RichText::new(egui_icons::icons::ICON_BOLT.codepoint)
                    .size(22.0)
                    .color(crate::window_egui::style::theme_accent(ui.ctx())),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Ready to execute query")
                    .strong()
                    .size(15.0),
            );
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(
                    "Write your SQL statement in the editor above and run it to view results here.",
                )
                .weak()
                .size(12.0),
            );
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(
                    "⌘+Enter / Ctrl+Enter  Execute query     ⌘+Shift+F / Ctrl+Shift+F  Format SQL",
                )
                .weak()
                .size(11.5),
            );
        });
    });
}

// Helper baru: render pagination bar (dipakai baik ada data maupun kosong)

#[cfg(test)]
mod tests {
    use super::truncate_chars;

    #[test]
    fn truncate_chars_tidak_memotong_di_tengah_utf8() {
        // "é" berukuran 2 byte; slicing byte ke-1 akan panic, versi karakter harus aman
        assert_eq!(truncate_chars("éé", 1), "é...");
        assert_eq!(truncate_chars("SELECT 1", 100), "SELECT 1");
        assert_eq!(truncate_chars("abcdef", 3), "abc...");
    }
}
