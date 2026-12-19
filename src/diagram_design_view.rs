//! Modal editor design tabel (forward engineering). Pola sama dengan
//! `diagram_relation_editor`: draft disimpan di `DiagramState::design_editor`,
//! dirender tiap frame, dan diterapkan lewat `diagram_design` (headless).

use eframe::egui;

use crate::diagram_design::{self, ChangeKind};
use crate::models::enums::DatabaseType;
use crate::models::structs::{DesignForeignKey, DiagramColumn, DiagramState, TableDesign};
use crate::window_egui::style::{self, tokens};

#[derive(Clone, Debug, PartialEq)]
pub struct DesignDraft {
    /// Id node; bisa diubah hanya untuk tabel baru.
    pub table: String,
    pub is_new: bool,
    /// Posisi tabel baru (koordinat diagram).
    pub pos: egui::Pos2,
    pub columns: Vec<DiagramColumn>,
    pub foreign_keys: Vec<DesignForeignKey>,
    pub error: Option<String>,
    pub confirm_discard: bool,
}

impl DesignDraft {
    /// Draft tabel baru: nama "new_table" (unik), kolom id bertipe PK yang paling sering.
    pub fn for_new(state: &DiagramState, pos: egui::Pos2) -> Self {
        let mut table = "new_table".to_string();
        let mut n = 2;
        while state
            .nodes
            .iter()
            .any(|x| x.id.eq_ignore_ascii_case(&table))
        {
            table = format!("new_table_{n}");
            n += 1;
        }
        Self {
            table,
            is_new: true,
            pos,
            columns: vec![DiagramColumn {
                name: "id".into(),
                type_name: diagram_design::default_id_type(state),
                is_pk: true,
                nullable: Some(false),
            }],
            foreign_keys: Vec::new(),
            error: None,
            confirm_discard: false,
        }
    }

    /// Draft tabel yang ada: dari design yang tersimpan atau kolom/FK live.
    pub fn for_existing(state: &DiagramState, table: &str) -> Option<Self> {
        let node = state.nodes.iter().find(|n| n.id == table)?;
        if crate::diagram_links::is_linked_id(&node.id) {
            return None;
        }
        let mut probe = node.clone();
        let design = diagram_design::begin(&mut probe).ok()?.clone();
        Some(Self {
            table: node.id.clone(),
            is_new: false,
            pos: node.pos,
            columns: design.columns,
            foreign_keys: design.foreign_keys,
            error: None,
            confirm_discard: false,
        })
    }

    fn design(&self) -> TableDesign {
        TableDesign {
            columns: self.columns.clone(),
            foreign_keys: self
                .foreign_keys
                .iter()
                .filter(|fk| !fk.column.is_empty() && !fk.ref_table.is_empty())
                .cloned()
                .collect(),
            // Diisi `set_design` dari design yang tersimpan.
            created_here: false,
        }
    }
}

/// Terapkan draft: new_table/set_design; error masuk ke `draft.error` dan modal tetap terbuka.
pub fn commit(state: &mut DiagramState, draft: &mut DesignDraft) -> bool {
    let design = draft.design();
    if draft.is_new {
        let name = draft.table.trim().to_string();
        // Validasi dulu supaya tabel tidak tertinggal bila design ditolak.
        if let Err(e) = diagram_design::new_table(state, &name, draft.pos, "integer") {
            draft.error = Some(e.to_string());
            return false;
        }
        if let Err(e) = diagram_design::set_design(state, &name, design) {
            // Tabel baru yang ditolak dibuang lagi.
            diagram_design::discard(state, &name);
            draft.error = Some(e.to_string());
            return false;
        }
        draft.table = name;
        draft.is_new = false;
    } else if let Err(e) = diagram_design::set_design(state, &draft.table, design) {
        draft.error = Some(e.to_string());
        return false;
    }
    draft.error = None;
    state.save_requested = true;
    true
}

fn change_summary(state: &DiagramState, table: &str, db: &DatabaseType) -> Vec<String> {
    let Some(node) = state.nodes.iter().find(|n| n.id == table) else {
        return Vec::new();
    };
    diagram_design::changes(node, db)
        .into_iter()
        .map(|c| match c.kind {
            ChangeKind::Added => format!("+ {}", c.column),
            ChangeKind::Removed => format!("- {} (dropped)", c.column),
            ChangeKind::Changed(details) => format!("~ {}: {}", c.column, details.join(", ")),
        })
        .collect()
}

pub fn render_design_editor(ctx: &egui::Context, state: &mut DiagramState) {
    let Some(mut draft) = state.design_editor.take() else {
        return;
    };
    let engine = state.engine.clone().unwrap_or(DatabaseType::PostgreSQL);
    let suggestions = diagram_design::type_suggestions(state);
    let tables: Vec<String> = state
        .nodes
        .iter()
        .filter(|n| !crate::diagram_links::is_linked_id(&n.id))
        .map(|n| n.id.clone())
        .collect();
    let columns_of = |state: &DiagramState, table: &str, draft: &DesignDraft| -> Vec<String> {
        if table == draft.table {
            return draft.columns.iter().map(|c| c.name.clone()).collect();
        }
        state
            .nodes
            .iter()
            .find(|n| n.id == table)
            .map(|n| match &n.design {
                Some(d) => d.columns.iter().map(|c| c.name.clone()).collect(),
                None => n.columns.clone(),
            })
            .unwrap_or_default()
    };

    if draft.confirm_discard {
        match style::confirm_dialog(
            ctx,
            "diagram_design_discard",
            "Discard design?",
            &format!(
                "The design of {} is removed. A new table is removed from the diagram.",
                draft.table
            ),
            "Discard",
        ) {
            style::ConfirmChoice::Confirmed => {
                diagram_design::discard(state, &draft.table);
                return;
            }
            style::ConfirmChoice::Cancelled => draft.confirm_discard = false,
            style::ConfirmChoice::Pending => {
                state.design_editor = Some(draft);
                return;
            }
        }
    }

    let mut close = false;
    let mut save = false;
    style::render_modal_backdrop(ctx, "diagram_design_editor_backdrop", true);
    let screen = ctx.content_rect();
    let win_w = (screen.width() - 48.0).clamp(480.0, 820.0);
    let list_h = (screen.height() - 360.0).clamp(160.0, 420.0);
    let title = if draft.is_new {
        "New table"
    } else {
        "Design table"
    };

    egui::Window::new(title)
        .id(egui::Id::new("diagram_design_editor"))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .fixed_size(egui::vec2(win_w, 0.0))
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(win_w);
            style::render_modal_header(ui, title, &mut close);
            if draft.is_new {
                ui.horizontal(|ui| {
                    ui.label("Table name");
                    ui.text_edit_singleline(&mut draft.table);
                });
            } else {
                ui.label(egui::RichText::new(&draft.table).strong());
            }
            ui.add_space(tokens::SPACE_SM);

            ui.label(egui::RichText::new("Columns").strong());
            let mut remove: Option<usize> = None;
            let mut swap: Option<(usize, usize)> = None;
            let count = draft.columns.len();
            egui::ScrollArea::vertical()
                .id_salt("design_columns")
                .max_height(list_h)
                .show(ui, |ui| {
                    egui::Grid::new("design_columns_grid")
                        .num_columns(5)
                        .spacing([tokens::SPACE_MD, tokens::SPACE_XS])
                        .show(ui, |ui| {
                            ui.label("Name");
                            ui.label("Type");
                            ui.label("PK");
                            ui.label("Nullable");
                            ui.label("");
                            ui.end_row();
                            for (i, c) in draft.columns.iter_mut().enumerate() {
                                ui.add(
                                    egui::TextEdit::singleline(&mut c.name).desired_width(160.0),
                                );
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::TextEdit::singleline(&mut c.type_name)
                                            .desired_width(140.0),
                                    );
                                    egui::ComboBox::from_id_salt(("design_type", i))
                                        .selected_text("")
                                        .width(24.0)
                                        .show_ui(ui, |ui| {
                                            for t in &suggestions {
                                                if ui
                                                    .selectable_label(c.type_name == *t, t.as_str())
                                                    .clicked()
                                                {
                                                    c.type_name = t.clone();
                                                }
                                            }
                                        });
                                });
                                if ui.checkbox(&mut c.is_pk, "").changed() && c.is_pk {
                                    c.nullable = Some(false);
                                }
                                let mut nullable = c.nullable.unwrap_or(!c.is_pk);
                                if ui.checkbox(&mut nullable, "").changed() {
                                    c.nullable = Some(nullable);
                                }
                                ui.horizontal(|ui| {
                                    let up = ui
                                        .add_enabled(
                                            i > 0,
                                            egui::Button::new(
                                                egui_icons::icons::ICON_ARROW_UPWARD.codepoint,
                                            ),
                                        )
                                        .on_hover_text("Move up");
                                    if up.clicked() {
                                        swap = Some((i, i - 1));
                                    }
                                    let down = ui
                                        .add_enabled(
                                            i + 1 < count,
                                            egui::Button::new(
                                                egui_icons::icons::ICON_ARROW_DOWNWARD.codepoint,
                                            ),
                                        )
                                        .on_hover_text("Move down");
                                    if down.clicked() {
                                        swap = Some((i, i + 1));
                                    }
                                    if ui
                                        .button(egui_icons::icons::ICON_DELETE.codepoint)
                                        .on_hover_text("Remove column")
                                        .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                });
                                ui.end_row();
                            }
                        });
                });
            if let Some((a, b)) = swap {
                draft.columns.swap(a, b);
            }
            if let Some(i) = remove {
                let name = draft.columns.remove(i).name;
                draft.foreign_keys.retain(|fk| fk.column != name);
            }
            if ui.button("Add column").clicked() {
                draft.columns.push(DiagramColumn {
                    name: format!("column_{}", draft.columns.len() + 1),
                    type_name: suggestions
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "text".into()),
                    is_pk: false,
                    nullable: Some(true),
                });
            }

            ui.add_space(tokens::SPACE_MD);
            ui.label(egui::RichText::new("Foreign keys").strong());
            let own_columns: Vec<String> = draft.columns.iter().map(|c| c.name.clone()).collect();
            let mut remove_fk: Option<usize> = None;
            let snapshot = draft.clone();
            for (i, fk) in draft.foreign_keys.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("design_fk_col", i))
                        .selected_text(if fk.column.is_empty() {
                            "Column"
                        } else {
                            fk.column.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for c in &own_columns {
                                ui.selectable_value(&mut fk.column, c.clone(), c.as_str());
                            }
                        });
                    ui.label("references");
                    egui::ComboBox::from_id_salt(("design_fk_table", i))
                        .selected_text(if fk.ref_table.is_empty() {
                            "Table"
                        } else {
                            fk.ref_table.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for t in &tables {
                                ui.selectable_value(&mut fk.ref_table, t.clone(), t.as_str());
                            }
                        });
                    let ref_cols = columns_of(state, &fk.ref_table, &snapshot);
                    egui::ComboBox::from_id_salt(("design_fk_ref", i))
                        .selected_text(if fk.ref_column.is_empty() {
                            "Column"
                        } else {
                            fk.ref_column.as_str()
                        })
                        .show_ui(ui, |ui| {
                            for c in &ref_cols {
                                ui.selectable_value(&mut fk.ref_column, c.clone(), c.as_str());
                            }
                        });
                    if ui
                        .button(egui_icons::icons::ICON_DELETE.codepoint)
                        .on_hover_text("Remove foreign key")
                        .clicked()
                    {
                        remove_fk = Some(i);
                    }
                });
            }
            if let Some(i) = remove_fk {
                draft.foreign_keys.remove(i);
            }
            if ui.button("Add foreign key").clicked() {
                draft.foreign_keys.push(DesignForeignKey::default());
            }

            if !draft.is_new {
                let summary = change_summary(state, &draft.table, &engine);
                if !summary.is_empty() {
                    ui.add_space(tokens::SPACE_MD);
                    ui.label(egui::RichText::new("Saved changes against the database").strong());
                    for line in summary {
                        ui.label(egui::RichText::new(line).size(tokens::TEXT_SMALL));
                    }
                }
            }

            if let Some(err) = &draft.error {
                ui.add_space(tokens::SPACE_SM);
                ui.colored_label(style::tone_color(ui.ctx(), style::Tone::Danger), err);
            }
            ui.add_space(tokens::SPACE_MD);
            ui.horizontal(|ui| {
                if ui.button("Save design").clicked() {
                    save = true;
                }
                let has_design = state
                    .nodes
                    .iter()
                    .any(|n| n.id == draft.table && n.design.is_some());
                if has_design && ui.button("Discard design").clicked() {
                    draft.confirm_discard = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });

    if save {
        if commit(state, &mut draft) {
            return;
        }
    } else if close && !draft.confirm_discard {
        return;
    }
    state.design_editor = Some(draft);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::DiagramNode;

    fn col(name: &str, ty: &str, pk: bool) -> DiagramColumn {
        DiagramColumn {
            name: name.into(),
            type_name: ty.into(),
            is_pk: pk,
            nullable: Some(!pk),
        }
    }

    fn state() -> DiagramState {
        let cols = [col("id", "bigint", true), col("email", "text", false)];
        DiagramState {
            nodes: vec![DiagramNode {
                id: "users".into(),
                title: "users".into(),
                columns: cols.iter().map(|c| c.name.clone()).collect(),
                column_meta: cols.to_vec(),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn for_new_starts_with_id_column() {
        let s = state();
        let d = DesignDraft::for_new(&s, egui::pos2(5.0, 6.0));
        assert!(d.is_new);
        assert_eq!(d.table, "new_table");
        assert_eq!(d.columns, [col("id", "bigint", true)]);
        assert_eq!(d.pos, egui::pos2(5.0, 6.0));
    }

    #[test]
    fn for_existing_copies_live_columns() {
        let s = state();
        let d = DesignDraft::for_existing(&s, "users").expect("draft");
        assert!(!d.is_new);
        assert_eq!(d.columns.len(), 2);
        assert!(
            s.nodes[0].design.is_none(),
            "opening the editor changes nothing"
        );
        assert!(DesignDraft::for_existing(&s, "missing").is_none());
    }

    #[test]
    fn commit_new_table_adds_detached_node() {
        let mut s = state();
        let mut d = DesignDraft::for_new(&s, egui::Pos2::ZERO);
        d.table = "invoices".into();
        d.columns.push(col("total", "numeric", false));
        assert!(commit(&mut s, &mut d));
        let n = s.nodes.iter().find(|n| n.id == "invoices").expect("node");
        assert!(n.detached);
        assert_eq!(n.columns, ["id", "total"]);
    }

    #[test]
    fn commit_error_keeps_modal_open() {
        let mut s = state();
        let mut d = DesignDraft::for_existing(&s, "users").expect("draft");
        d.columns[1].type_name.clear();
        assert!(!commit(&mut s, &mut d));
        assert_eq!(d.error.as_deref(), Some("Column email has no type"));
        // Tabel baru yang ditolak tidak tertinggal.
        let mut d = DesignDraft::for_new(&s, egui::Pos2::ZERO);
        d.columns[0].type_name.clear();
        assert!(!commit(&mut s, &mut d));
        assert_eq!(s.nodes.len(), 1);
    }

    #[test]
    fn commit_requests_save() {
        let mut s = state();
        s.save_requested = false;
        let mut d = DesignDraft::for_existing(&s, "users").expect("draft");
        d.columns.push(col("name", "text", false));
        assert!(commit(&mut s, &mut d));
        assert!(s.save_requested);
        assert!(s.nodes[0].design.is_some());
    }
}
