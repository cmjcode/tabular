//! Menu klik kanan editor SQL (quick fix, potong/salin/tempel, format, dll.).

use super::*;

/// Menu klik kanan editor SQL.
pub(super) fn show(tabular: &mut window_egui::Tabular, response: &egui::Response) {
    response.context_menu(|ui| {
        // Quick fix untuk diagnostik di kursor.
        let pos = tabular.cursor_position;
        let fixes: Vec<(crate::query_tools::LintMessage, String)> = tabular
            .diagnostics
            .items
            .iter()
            .filter(|m| m.span.as_ref().is_some_and(|r| r.start <= pos && pos <= r.end))
            .flat_map(|m| m.suggestions.iter().take(3).map(move |s| (m.clone(), s.clone())))
            .collect();
        if !fixes.is_empty() {
            for (item, suggestion) in fixes {
                let label = match item.code {
                    Some(c) => format!("Quick fix: {}", c.fix_label(&suggestion)),
                    None if suggestion.is_empty() => "Quick fix: remove".to_string(),
                    None => format!("Quick fix: use {suggestion}"),
                };
                if ui
                    .button(format!("{} {label}", egui_icons::icons::ICON_LIGHTBULB.codepoint))
                    .clicked()
                {
                    window_egui::diagnostics_jobs::apply_quick_fix(tabular, &item, &suggestion);
                    ui.close();
                }
            }
            ui.separator();
        }
        if ui
            .button(format!("{} Go to DDL / Structure ({})", egui_icons::icons::ICON_SEARCH.codepoint, tabular.keymap.label(crate::keymap::Action::GoToDefinition)))
            .clicked()
        {
            jump_to_definition_at_cursor(tabular);
            ui.close();
        }
        ui.separator();
        if ui.button(format!("{} Execute Statement ({})", egui_icons::icons::ICON_BOLT.codepoint, tabular.keymap.label(crate::keymap::Action::RunQuery))).clicked() {
            execute_selected_command(tabular);
            ui.close();
        }
        if ui.button(format!("{} Format SQL ({})", egui_icons::icons::ICON_FORMAT_ALIGN_LEFT.codepoint, tabular.keymap.label(crate::keymap::Action::FormatSql))).clicked() {
            reformat_current_sql(tabular, ui);
            ui.close();
        }
        // Diagram alur query + saran optimasi AI di panel kanan.
        let is_sql = tabular
            .query_tabs
            .get(tabular.active_tab_index)
            .is_none_or(crate::gui_glue::ai::is_sql_tab);
        if is_sql {
            ui.separator();
            let label = format!(
                "{}  Show Query Diagram",
                String::from(egui_icons::icons::ICON_ACCOUNT_TREE)
            );
            if ui
                .button(label)
                .on_hover_text(
                    "Explain the selected statement (or the one at the cursor) as an animated diagram, with AI suggestions to make it faster",
                )
                .clicked()
            {
                crate::window_egui::query_insight::open_query_insight(tabular);
                ui.close();
            }
            let label = format!(
                "{}  Review with AI",
                String::from(egui_icons::icons::ICON_RATE_REVIEW)
            );
            if ui
                .button(label)
                .on_hover_text(
                    "Send the selected SQL (or the statement at the cursor) to the AI Assistant for a correctness, performance, safety and style review",
                )
                .clicked()
            {
                let selected = tabular.selected_text.clone();
                ai_review_sql(tabular, selected);
                ui.close();
            }
        }
    });
}
