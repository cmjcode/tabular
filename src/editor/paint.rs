//! Lapisan gambar editor SQL sesudah `TextEdit` dibangun: sorotan find,
//! sorotan kemunculan, multi-cursor, dan kursor cadangan. Dipisah dari
//! `render_advanced_editor`.

use super::*;

/// Sorotan gaya VS Code saat editor fokus (kemunculan kata, pasangan kurung).
pub(super) fn occurrence_highlights(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    response: &egui::Response,
    galley: &std::sync::Arc<egui::Galley>,
    galley_pos: egui::Pos2,
) {
    if response.has_focus() {
        let text = &tabular.editor.text;
        let text_len = text.len();
        let cur = tabular.cursor_position.min(text_len);

        // Check if cursor is on an empty line
        let line_start = text[..cur].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let line_end = text[cur..].find('\n').map(|i| cur + i).unwrap_or(text_len);
        let is_empty_line = text[line_start..line_end].trim().is_empty();

        if is_empty_line {
            // Single line highlight for empty areas
            let char_idx = text[..cur].chars().count();
            let cursor = CCursor::new(char_idx);
            let layout = galley.layout_from_cursor(cursor);

            if layout.row < galley.rows.len() {
                let placed_row = &galley.rows[layout.row];
                let row_min_y = galley_pos.y + placed_row.min_y();
                let row_max_y = galley_pos.y + placed_row.max_y();

                let rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left(), row_min_y),
                    egui::pos2(response.rect.right(), row_max_y),
                );
                let col = egui::Color32::from_rgba_unmultiplied(100, 100, 140, 30);
                ui.painter().rect_filled(rect, 0.0, col);
            }
        } else if text_len <= 50_000 {
            // Block highlight for statements
            // Quick parse to find statement boundaries with robust comment handling
            // Only run if text is reasonably sized to avoid lags on huge files every frame
            // Rentang statement hanya berubah bila teks atau kursor berubah;
            // tanpa cache, pemindaian dari awal teks berjalan setiap frame.
            //
            // Catatan: `revision` baru di-bump di bawah (mark_text_modified) SETELAH
            // blok ini, jadi pada frame saat egui sendiri mengubah teks (mis. Forward
            // Delete) kunci (revision, cur) masih sama dengan frame sebelumnya padahal
            // teks sudah lebih pendek. Rentang basi itu dulu dipakai untuk slicing dan
            // membuat aplikasi panic. Karena itu: cache dilewati bila teks berubah
            // pada frame ini, panjang teks ikut jadi kunci, dan rentang divalidasi
            // terhadap batas char sebelum dipakai.
            let block_cache_id = egui::Id::new("stmt_block_range");
            let block_cache_key = (tabular.editor.revision, text_len, cur);
            let cached_range = if response.changed() {
                None
            } else {
                ui.data(|d| d.get_temp::<((u64, usize, usize), (usize, usize))>(block_cache_id))
                    .filter(|(key, _)| *key == block_cache_key)
                    .map(|(_, range)| range)
                    .filter(|(s, e)| {
                        s <= e
                            && *e <= text_len
                            && text.is_char_boundary(*s)
                            && text.is_char_boundary(*e)
                    })
            };
            let (start_byte, end_byte) = if let Some(range) = cached_range {
                range
            } else {
                let mut stmt_start = 0;
                let mut found_range = (0, text_len);

                let mut chars = text.char_indices().peekable();
                let mut in_quote = None; // None, Some('\''), Some('"'), Some('`')
                let mut in_line_comment = false;
                let mut in_block_comment = false;
                let mut found = false;

                while let Some((i, c)) = chars.next() {
                    // 1. Handle String Literals
                    if let Some(q) = in_quote {
                        if c == '\\' {
                            // Skip next char (escape)
                            let _ = chars.next();
                        } else if c == q {
                            in_quote = None;
                        }
                        continue;
                    }

                    // 2. Handle Block Comments
                    if in_block_comment && c == '*' {
                        if let Some(&(_, '/')) = chars.peek() {
                            chars.next(); // consume '/'
                            in_block_comment = false;
                        }
                        continue;
                    }

                    // 3. Handle Line Comments
                    if in_line_comment {
                        if c == '\n' || c == '\r' {
                            in_line_comment = false;
                        }
                        continue;
                    }

                    // 4. Normal Mode
                    match c {
                        '\'' | '"' | '`' => in_quote = Some(c),
                        '-' => {
                            if let Some(&(_, '-')) = chars.peek() {
                                chars.next(); // consume second '-'
                                in_line_comment = true;
                            }
                        }
                        '#' => in_line_comment = true,
                        '/' => {
                            if let Some(&(_, '*')) = chars.peek() {
                                chars.next(); // consume '*'
                                in_block_comment = true;
                            }
                        }
                        ';' => {
                            // Statement ends here
                            let stmt_end = i + 1;
                            if cur >= stmt_start && cur <= stmt_end {
                                found_range = (stmt_start, stmt_end);
                                found = true;
                                break;
                            }
                            stmt_start = stmt_end;
                        }
                        _ => {}
                    }
                }
                // Handle last statement if cursor is past the last semicolon
                if !found && cur >= stmt_start {
                    found_range = (stmt_start, text_len);
                }
                ui.data_mut(|d| d.insert_temp(block_cache_id, (block_cache_key, found_range)));
                found_range
            };

            let (raw_start, raw_end) = (start_byte, end_byte);
            // Trim leading whitespace so highlight starts at text
            let start_byte = text[raw_start..raw_end]
                .char_indices()
                .find(|(_, c)| !c.is_whitespace())
                .map(|(i, _)| raw_start + i)
                .unwrap_or(raw_start);
            let end_byte = raw_end;

            // Convert byte range to char indices for the galley
            let start_char_idx = text[..start_byte].chars().count();
            let end_char_idx = text[..end_byte].chars().count();

            let start_cursor = CCursor::new(start_char_idx);
            let end_cursor = CCursor::new(end_char_idx);

            let start_layout = galley.layout_from_cursor(start_cursor);
            let end_layout = galley.layout_from_cursor(end_cursor);

            // Paint the block from start row to end row
            // We use min/max to be safe, though start should be <= end
            let first_row_idx = start_layout.row.min(galley.rows.len().saturating_sub(1));
            let last_row_idx = end_layout.row.min(galley.rows.len().saturating_sub(1));

            if first_row_idx < galley.rows.len() && last_row_idx < galley.rows.len() {
                let first_row = &galley.rows[first_row_idx];
                let last_row = &galley.rows[last_row_idx];

                let block_top = galley_pos.y + first_row.min_y();
                let block_bottom = galley_pos.y + last_row.max_y();

                let rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left(), block_top),
                    egui::pos2(response.rect.right(), block_bottom),
                );

                let col = egui::Color32::from_rgba_unmultiplied(100, 100, 140, 30);
                ui.painter().rect_filled(rect, 0.0, col);
            }
        }
    }
}

/// Sorot hasil Find & Replace; hasil pencarian di-cache per teks + pola.
pub(super) fn find_matches(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    response: &egui::Response,
    galley: &std::sync::Arc<egui::Galley>,
    galley_pos: egui::Pos2,
    text_clip_rect: egui::Rect,
) {
    if tabular.advanced_editor.show_find_replace && !tabular.advanced_editor.find_text.is_empty() {
        // Regex dan pencarian seluruh teks hanya diulang bila teks, pola,
        // atau opsinya berubah; sebelumnya berjalan setiap frame selama
        // panel find terbuka.
        // `revision` belum di-bump pada frame saat egui mengubah teks (lihat catatan
        // di cache rentang statement), jadi panjang teks ikut jadi kunci dan cache
        // dilewati bila teks berubah pada frame ini.
        let find_cache_id = egui::Id::new("find_matches_cache");
        let find_key = (
            tabular.editor.revision,
            tabular.editor.text.len(),
            tabular.advanced_editor.find_text.clone(),
            tabular.advanced_editor.case_sensitive,
            tabular.advanced_editor.whole_word,
            tabular.advanced_editor.use_regex,
            tabular.advanced_editor.in_selection,
            tabular.advanced_editor.selection_range,
        );
        type FindKey = (
            u64,
            usize,
            String,
            bool,
            bool,
            bool,
            bool,
            Option<(usize, usize)>,
        );
        type FindCache = (FindKey, Result<Vec<EditorSearchMatch>, String>);
        let matches_res = match ui
            .data(|d| d.get_temp::<FindCache>(find_cache_id))
            .filter(|(key, _)| !response.changed() && *key == find_key)
        {
            Some((_, cached)) => cached,
            None => {
                let computed = get_search_matches(
                    &tabular.editor.text,
                    &tabular.advanced_editor.find_text,
                    tabular.advanced_editor.case_sensitive,
                    tabular.advanced_editor.whole_word,
                    tabular.advanced_editor.use_regex,
                    tabular.advanced_editor.in_selection,
                    tabular.advanced_editor.selection_range,
                );
                ui.data_mut(|d| d.insert_temp(find_cache_id, (find_key, computed.clone())));
                computed
            }
        };

        match matches_res {
            Ok(matches) => {
                tabular.advanced_editor.regex_error = None;
                tabular.advanced_editor.match_count = matches.len();

                let match_painter = ui.painter().with_clip_rect(text_clip_rect);
                let to_char_index = |s: &str, byte_idx: usize| -> usize {
                    let clamped = byte_idx.min(s.len());
                    s[..clamped].chars().count()
                };

                // Draw scope background if in_selection is enabled
                if tabular.advanced_editor.in_selection {
                    if let Some((sel_s, sel_e)) = tabular.advanced_editor.selection_range {
                        let sel_s = sel_s.min(tabular.editor.text.len());
                        let sel_e = sel_e.min(tabular.editor.text.len());
                        if sel_s < sel_e {
                            let s_ci = to_char_index(&tabular.editor.text, sel_s);
                            let e_ci = to_char_index(&tabular.editor.text, sel_e);
                            let r = CCursorRange::two(CCursor::new(s_ci), CCursor::new(e_ci));
                            let [min_c, max_c] = r.sorted_cursors();
                            let min_l = galley.layout_from_cursor(min_c);
                            let max_l = galley.layout_from_cursor(max_c);
                            for row_idx in min_l.row..=max_l.row {
                                if row_idx < galley.rows.len() {
                                    let placed_row = &galley.rows[row_idx];
                                    let row = &placed_row.row;
                                    let left_local = if row_idx == min_l.row {
                                        row.x_offset(min_l.column)
                                    } else {
                                        0.0
                                    };
                                    let right_local = if row_idx == max_l.row {
                                        row.x_offset(max_l.column)
                                    } else {
                                        row.size.x
                                    };
                                    let row_top = galley_pos.y + placed_row.min_y();
                                    let row_bottom = galley_pos.y + placed_row.max_y();
                                    let left = galley_pos.x + placed_row.pos.x + left_local;
                                    let right = galley_pos.x + placed_row.pos.x + right_local;
                                    let scope_rect = egui::Rect::from_min_max(
                                        egui::pos2(left, row_top),
                                        egui::pos2(right, row_bottom),
                                    );
                                    if scope_rect.is_positive() {
                                        match_painter.rect_filled(
                                            scope_rect,
                                            1.0,
                                            egui::Color32::from_rgba_unmultiplied(59, 130, 246, 30),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }

                // Draw each match highlight
                for (idx, m) in matches.iter().enumerate() {
                    let is_active = idx == tabular.advanced_editor.current_match_index;
                    let fill_color = if is_active {
                        egui::Color32::from_rgba_unmultiplied(245, 158, 11, 170) // Amber bright
                    } else {
                        egui::Color32::from_rgba_unmultiplied(234, 179, 8, 75) // Translucent yellow
                    };
                    let stroke = if is_active {
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(251, 191, 36))
                    } else {
                        egui::Stroke::NONE
                    };

                    let start_ci = to_char_index(&tabular.editor.text, m.start);
                    let end_ci = to_char_index(&tabular.editor.text, m.end);
                    let range = CCursorRange::two(CCursor::new(start_ci), CCursor::new(end_ci));
                    let [min_c, max_c] = range.sorted_cursors();
                    let min_l = galley.layout_from_cursor(min_c);
                    let max_l = galley.layout_from_cursor(max_c);

                    for row_idx in min_l.row..=max_l.row {
                        if row_idx < galley.rows.len() {
                            let placed_row = &galley.rows[row_idx];
                            let row = &placed_row.row;
                            let left_local = if row_idx == min_l.row {
                                row.x_offset(min_l.column)
                            } else {
                                0.0
                            };
                            let right_local = if row_idx == max_l.row {
                                row.x_offset(max_l.column)
                            } else {
                                let newline_size = if placed_row.ends_with_newline {
                                    row.height() / 2.0
                                } else {
                                    0.0
                                };
                                row.size.x + newline_size
                            };

                            let row_top = galley_pos.y + placed_row.min_y();
                            let row_bottom = galley_pos.y + placed_row.max_y();
                            let left = galley_pos.x + placed_row.pos.x + left_local;
                            let right = galley_pos.x + placed_row.pos.x + right_local;

                            let h_rect = egui::Rect::from_min_max(
                                egui::pos2(left, row_top),
                                egui::pos2(right, row_bottom),
                            );
                            if h_rect.is_positive() {
                                match_painter.rect(
                                    h_rect,
                                    2.0,
                                    fill_color,
                                    stroke,
                                    egui::StrokeKind::Outside,
                                );
                            }
                        }
                    }
                }
            }
            Err(e) => {
                tabular.advanced_editor.regex_error = Some(e);
                tabular.advanced_editor.match_count = 0;
            }
        }
    }
}

/// Kursor dan seleksi tambahan multi-cursor, di atas teks.
pub(super) fn multi_cursors(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    galley: &std::sync::Arc<egui::Galley>,
    galley_pos: egui::Pos2,
    text_clip_rect: egui::Rect,
) {
    if !tabular.multi_selection.is_empty() {
        let galley = galley.clone();
        let selection_painter = ui.painter().with_clip_rect(text_clip_rect);

        if log::log_enabled!(log::Level::Trace) {
            log::trace!(
                "🎨 Rendering multi-cursor highlights using galley_pos=({}, {})",
                galley_pos.x,
                galley_pos.y
            );
        }

        let to_char_index = |s: &str, byte_idx: usize| -> usize {
            let clamped = byte_idx.min(s.len());
            s[..clamped].chars().count()
        };

        // First pass: Draw selection highlights for all regions
        for (idx, r) in tabular.multi_selection.regions().iter().enumerate() {
            let start_pos = r.min();
            let end_pos = r.max();

            if start_pos < end_pos {
                let start_ci = to_char_index(&tabular.editor.text, start_pos);
                let end_ci = to_char_index(&tabular.editor.text, end_pos);
                let start_cursor = CCursor::new(start_ci);
                let end_cursor = CCursor::new(end_ci);
                let range = CCursorRange::two(start_cursor, end_cursor);
                let [min_cursor, max_cursor] = range.sorted_cursors();
                let min_layout = galley.layout_from_cursor(min_cursor);
                let max_layout = galley.layout_from_cursor(max_cursor);

                let is_primary = idx == 0;
                let highlight_color = if is_primary {
                    egui::Color32::from_rgba_unmultiplied(70, 130, 180, 100)
                } else {
                    egui::Color32::from_rgba_unmultiplied(100, 150, 200, 80)
                };

                if log::log_enabled!(log::Level::Trace) {
                    log::trace!(
                        "   Region [{}]: bytes {}..{} -> rows {}..{} (cols {} -> {})",
                        idx,
                        start_pos,
                        end_pos,
                        min_layout.row,
                        max_layout.row,
                        min_layout.column,
                        max_layout.column
                    );
                }

                for (row_idx, placed_row) in galley
                    .rows
                    .iter()
                    .enumerate()
                    .take(max_layout.row + 1)
                    .skip(min_layout.row)
                {
                    let row = &placed_row.row;

                    let left_local = if row_idx == min_layout.row {
                        row.x_offset(min_layout.column)
                    } else {
                        0.0
                    };
                    let right_local = if row_idx == max_layout.row {
                        row.x_offset(max_layout.column)
                    } else {
                        let newline_size = if placed_row.ends_with_newline {
                            row.height() / 2.0
                        } else {
                            0.0
                        };
                        row.size.x + newline_size
                    };

                    let row_top = galley_pos.y + placed_row.min_y();
                    let row_bottom = galley_pos.y + placed_row.max_y();
                    let left = galley_pos.x + placed_row.pos.x + left_local;
                    let right = galley_pos.x + placed_row.pos.x + right_local;

                    let highlight_rect = egui::Rect::from_min_max(
                        egui::pos2(left, row_top),
                        egui::pos2(right, row_bottom),
                    );

                    if highlight_rect.is_positive() {
                        selection_painter.rect_filled(highlight_rect, 2.0, highlight_color);
                    }
                }
            }
        }

        // Second pass: Draw cursors on top of highlights
        for r in tabular.multi_selection.regions() {
            let caret_char_idx = to_char_index(&tabular.editor.text, r.max());
            let caret_cursor = CCursor::new(caret_char_idx);
            let caret_line_rect = galley
                .pos_from_cursor(caret_cursor)
                .translate(galley_pos.to_vec2());

            if caret_line_rect.height() > 0.0 {
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(caret_line_rect.left(), caret_line_rect.top()),
                    egui::pos2(caret_line_rect.left() + 2.0, caret_line_rect.bottom()),
                );
                let color = egui::Color32::from_rgba_unmultiplied(100, 150, 255, 220);
                selection_painter.rect_filled(caret_rect, 1.0, color);
            } else {
                // Fallback: draw a caret using line height when galley returns zero height
                let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(caret_line_rect.left(), caret_line_rect.top()),
                    egui::pos2(
                        caret_line_rect.left() + 2.0,
                        caret_line_rect.top() + line_height,
                    ),
                );
                let color = egui::Color32::from_rgba_unmultiplied(100, 150, 255, 220);
                selection_painter.rect_filled(caret_rect, 1.0, color);
            }
        }
    }
}

/// Kursor cadangan saat tidak ada multi-cursor (caret bawaan egui kadang tidak tergambar).
pub(super) fn fallback_caret(
    tabular: &mut window_egui::Tabular,
    ui: &mut egui::Ui,
    response: &egui::Response,
    galley: &std::sync::Arc<egui::Galley>,
    galley_pos: egui::Pos2,
    request_scroll_to_cursor: bool,
) {
    if tabular.multi_selection.is_empty() {
        let has_focus = response.has_focus() || ui.ctx().memory(|m| m.has_focus(response.id));

        // Only paint when editor has focus or during focus boost window
        if has_focus || tabular.editor_focus_boost_frames > 0 {
            let caret_b = tabular.cursor_position.min(tabular.editor.text.len());
            let caret_char_idx = {
                let s = &tabular.editor.text;
                let clamp = caret_b.min(s.len());
                s[..clamp].chars().count()
            };
            let caret_cursor = CCursor::new(caret_char_idx);
            let caret_layout = galley.layout_from_cursor(caret_cursor);

            // Use simple fallback if galley layout fails - paint at top-left as last resort
            if caret_layout.row < galley.rows.len() && !galley.rows.is_empty() {
                let placed_row = &galley.rows[caret_layout.row];
                let row = &placed_row.row;
                let x_offset = row.x_offset(caret_layout.column);
                let caret_x = galley_pos.x + placed_row.pos.x + x_offset;
                let caret_top = galley_pos.y + placed_row.min_y();
                let mut caret_bottom = galley_pos.y + placed_row.max_y();

                // FIX: If galley gives zero height, use text style height as fallback
                if (caret_bottom - caret_top).abs() < 1.0 {
                    let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                    caret_bottom = caret_top + line_height;
                }

                let caret_width = 2.0;
                let caret_shape = egui::Rect::from_min_max(
                    egui::pos2(caret_x, caret_top),
                    egui::pos2(caret_x + caret_width, caret_bottom),
                );

                // Paint cursor regardless of height (we already fixed it above)
                let painter = ui.painter();
                let color = if ui.visuals().dark_mode {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::BLACK
                };
                painter.rect_filled(caret_shape, 0.0, color);
                if request_scroll_to_cursor {
                    ui.scroll_to_rect(caret_shape, None);
                }
            } else {
                let line_height = ui.text_style_height(&egui::TextStyle::Monospace);
                let caret_rect = egui::Rect::from_min_max(
                    egui::pos2(response.rect.left() + 6.0, response.rect.top() + 6.0),
                    egui::pos2(
                        response.rect.left() + 8.0,
                        response.rect.top() + 6.0 + line_height,
                    ),
                );
                let color = if ui.visuals().dark_mode {
                    egui::Color32::WHITE
                } else {
                    egui::Color32::BLACK
                };
                ui.painter().rect_filled(caret_rect, 0.0, color);
                log::debug!("✏️ Painted FALLBACK cursor at editor top");
            }
        }
    }
}
