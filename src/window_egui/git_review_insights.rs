//! Kartu "Review checks" di tab merge request: hasil cek Tabular (merge
//! lokal, perubahan schema, SQL, tabel, API, test) sebelum dan sesudah review AI.

use eframe::egui;
use egui_icons::icons as ic;

use super::git_jobs::{self, GitTabState};
use crate::git::review::api_impact::CoverageKind;
use crate::git::review::insights::ReviewInsights;
use crate::query_tools::LintSeverity;
use crate::window_egui::{Tabular, style};

/// Tinggi maksimum isi kartu; sisanya di-scroll.
const MAX_CARD_HEIGHT: f32 = 220.0;
/// Batas item per daftar (file konflik, DDL, temuan, endpoint).
const MAX_LIST: usize = 12;

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Satu baris ringkas untuk header kartu (mis. "2 conflicts · 1 breaking
/// schema change · 3 endpoints").
pub fn summary_line(i: &ReviewInsights) -> String {
    let mut parts = Vec::new();
    let conflicts = i
        .local
        .as_ref()
        .and_then(|l| l.conflicts.as_ref())
        .map_or(0, Vec::len);
    if conflicts > 0 {
        parts.push(plural(conflicts, "conflict", "conflicts"));
    }
    if let Some(l) = &i.local
        && l.behind > 50
    {
        parts.push(format!("{} behind", l.behind));
    }
    let breaking = i.ddl.iter().filter(|d| d.kind.is_breaking()).count();
    if breaking > 0 {
        parts.push(plural(
            breaking,
            "breaking schema change",
            "breaking schema changes",
        ));
    }
    let other = i.ddl.len() - breaking;
    if other > 0 {
        parts.push(plural(other, "schema change", "schema changes"));
    }
    if !i.lint.is_empty() {
        parts.push(plural(i.lint.len(), "SQL finding", "SQL findings"));
    }
    if !i.route_warnings.is_empty() {
        parts.push(plural(
            i.route_warnings.len(),
            "removed route in use",
            "removed routes in use",
        ));
    }
    if !i.endpoints.is_empty() {
        parts.push(plural(i.endpoints.len(), "endpoint", "endpoints"));
    }
    if parts.is_empty() {
        "No findings".to_string()
    } else {
        parts.join(" · ")
    }
}

/// Label kecil berbingkai yang bisa di-hover (badge `style::render_badge`
/// tidak mengembalikan response).
fn chip(ui: &mut egui::Ui, text: &str, hover: &str) {
    let fill = ui.visuals().faint_bg_color;
    egui::Frame::new()
        .fill(fill)
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(11.0));
        })
        .response
        .on_hover_text(hover);
}

/// Baris kartu: ikon + judul di kolom kiri, isi di kanan.
fn card_row(ui: &mut egui::Ui, icon: &str, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(90.0, 18.0),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                ui.set_min_width(90.0);
                ui.label(egui::RichText::new(format!("{icon} {title}")).strong());
            },
        );
        ui.vertical(body);
    });
    ui.add_space(2.0);
}

fn more(ui: &mut egui::Ui, total: usize, muted: egui::Color32) {
    if total > MAX_LIST {
        ui.label(
            egui::RichText::new(format!("… and {} more", total - MAX_LIST))
                .size(11.0)
                .color(muted),
        );
    }
}

/// Kartu "Review checks" di tab MR: peringatan, lalu baris Merge / Schema /
/// SQL / Tables / API / Tests; tombol Refresh checks dan Check out branch.
pub fn render_insights(t: &mut Tabular, ui: &mut egui::Ui, tab_id: usize, st: &mut GitTabState) {
    let ctx = ui.ctx().clone();
    let muted = style::theme_muted_text(&ctx);
    let danger = style::theme_danger(&ctx);
    let warning = style::theme_warning(&ctx);
    let success = style::theme_success(&ctx);
    let has_local = st.insights.as_ref().is_some_and(|i| i.local.is_some());

    ui.horizontal(|ui| {
        let arrow = if st.show_insights {
            ic::ICON_EXPAND_MORE.codepoint
        } else {
            ic::ICON_CHEVRON_RIGHT.codepoint
        };
        if ui
            .add(
                egui::Button::new(
                    egui::RichText::new(format!(
                        "{arrow} {} Review checks",
                        ic::ICON_FACT_CHECK.codepoint
                    ))
                    .strong(),
                )
                .frame(false),
            )
            .clicked()
        {
            st.show_insights = !st.show_insights;
        }
        if let Some(i) = &st.insights {
            let color = if i.warnings.is_empty() {
                muted
            } else {
                warning
            };
            ui.label(egui::RichText::new(summary_line(i)).size(11.0).color(color));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(
                    has_local,
                    style::btn_secondary(format!(
                        "{} Check out branch",
                        ic::ICON_SOURCE_BRANCH.codepoint
                    )),
                )
                .on_hover_text("Check out the request's head as branch review/<number>")
                .on_disabled_hover_text("Needs the request fetched into your local clone")
                .clicked()
            {
                git_jobs::start_checkout(t, st);
            }
            if ui
                .add_enabled(
                    !st.insights_loading,
                    style::btn_secondary(format!("{} Refresh checks", ic::ICON_REFRESH.codepoint)),
                )
                .clicked()
            {
                git_jobs::start_insights(t, tab_id, st);
            }
        });
    });
    if !st.show_insights {
        return;
    }
    if st.insights_loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(egui::RichText::new("Checking merge, schema and API impact…").color(muted));
        });
    }
    if let Some(e) = &st.insights_error {
        ui.colored_label(danger, e);
    }
    let Some(i) = st.insights.clone() else {
        return;
    };

    egui::ScrollArea::vertical()
        .id_salt(("git_mr_insights", tab_id))
        .max_height(MAX_CARD_HEIGHT)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for w in &i.warnings {
                ui.colored_label(warning, format!("{} {w}", ic::ICON_WARNING.codepoint));
            }
            if !i.warnings.is_empty() {
                ui.add_space(4.0);
            }

            card_row(
                ui,
                ic::ICON_SOURCE_MERGE.codepoint,
                "Merge",
                |ui| match &i.local {
                    Some(f) => {
                        ui.horizontal_wrapped(|ui| {
                            match &f.conflicts {
                                Some(c) if !c.is_empty() => {
                                    ui.colored_label(
                                        danger,
                                        plural(c.len(), "conflicting file", "conflicting files"),
                                    );
                                }
                                Some(_) => {
                                    ui.colored_label(success, "Clean merge");
                                }
                                None => {
                                    ui.colored_label(muted, "Conflicts unknown (git too old)");
                                }
                            }
                            ui.label(format!("· {} ahead", f.ahead));
                            let behind = format!("· {} behind", f.behind);
                            if f.behind > 50 {
                                ui.colored_label(warning, behind);
                            } else {
                                ui.label(behind);
                            }
                        });
                        if let Some(c) = &f.conflicts {
                            for file in c.iter().take(MAX_LIST) {
                                ui.label(egui::RichText::new(file).size(11.0).color(danger));
                            }
                            more(ui, c.len(), muted);
                        }
                    }
                    None => {
                        let note = i.local_note.as_deref().unwrap_or("Not checked");
                        ui.colored_label(muted, note);
                    }
                },
            );

            card_row(ui, ic::ICON_SCHEMA.codepoint, "Schema", |ui| {
                if i.ddl.is_empty() {
                    ui.colored_label(muted, "No schema changes");
                    return;
                }
                let breaking = i.ddl.iter().filter(|d| d.kind.is_breaking()).count();
                ui.label(format!(
                    "{} ({breaking} breaking)",
                    plural(i.ddl.len(), "schema change", "schema changes")
                ));
                for d in i.ddl.iter().take(MAX_LIST) {
                    let target = match &d.column {
                        Some(c) => format!("{}.{c}", d.table),
                        None => d.table.clone(),
                    };
                    let text = format!("{} {target} ({}:{})", d.kind.label(), d.file, d.line);
                    let color = if d.kind.is_breaking() { danger } else { muted };
                    ui.label(egui::RichText::new(text).size(11.0).color(color));
                }
                more(ui, i.ddl.len(), muted);
            });

            card_row(ui, ic::ICON_DATABASE.codepoint, "SQL", |ui| {
                if i.sql.is_empty() {
                    ui.colored_label(muted, "No SQL in the diff");
                    return;
                }
                ui.label(format!(
                    "{} · {}",
                    plural(i.sql.len(), "statement", "statements"),
                    plural(i.lint.len(), "finding", "findings")
                ));
                for f in i.lint.iter().take(MAX_LIST) {
                    let color = match f.severity {
                        LintSeverity::Error => danger,
                        LintSeverity::Warning => warning,
                        LintSeverity::Info => muted,
                    };
                    ui.label(
                        egui::RichText::new(format!("{}:{}: {}", f.file, f.line, f.message))
                            .size(11.0)
                            .color(color),
                    );
                }
                more(ui, i.lint.len(), muted);
            });

            card_row(ui, ic::ICON_TABLE.codepoint, "Tables", |ui| {
                if i.tables.is_empty() {
                    ui.colored_label(muted, "No known tables touched");
                    return;
                }
                ui.horizontal_wrapped(|ui| {
                    for tt in &i.tables {
                        let hover = format!("{} (via {})", tt.connection_name, tt.via.join(", "));
                        chip(ui, &tt.table, &hover);
                    }
                });
            });

            card_row(ui, ic::ICON_API.codepoint, "API", |ui| {
                let r = &i.routes;
                if r.is_empty() {
                    ui.colored_label(muted, "No route changes");
                } else {
                    ui.label(format!(
                        "+{} -{} ~{} routes",
                        r.added.len(),
                        r.removed.len(),
                        r.touched.len()
                    ));
                    for h in r.removed.iter().take(MAX_LIST) {
                        ui.label(
                            egui::RichText::new(format!(
                                "removed {} {} ({})",
                                h.method, h.path, h.file
                            ))
                            .size(11.0)
                            .color(danger),
                        );
                    }
                }
                for w in &i.route_warnings {
                    ui.colored_label(warning, w);
                }
                for e in i.endpoints.iter().take(MAX_LIST) {
                    ui.label(
                        egui::RichText::new(format!("{} {} ({})", e.method, e.path, e.folder))
                            .size(11.0),
                    );
                }
                more(ui, i.endpoints.len(), muted);
            });

            card_row(ui, ic::ICON_FACT_CHECK.codepoint, "Tests", |ui| {
                if i.coverage.is_empty() {
                    ui.colored_label(muted, "No saved test covers this change");
                    return;
                }
                for c in &i.coverage {
                    ui.horizontal(|ui| match c.kind {
                        CoverageKind::Suite => {
                            ui.label(format!(
                                "Suite: {} ({})",
                                c.name,
                                plural(c.matched_steps, "step", "steps")
                            ));
                            if ui.small_button("Open").clicked() {
                                super::integration_test_ui::open_suite(t, &c.id);
                            }
                        }
                        CoverageKind::Flow => {
                            let project = c
                                .project_id
                                .as_deref()
                                .and_then(|pid| t.projects.list.iter().find(|p| p.id == pid))
                                .map(|p| format!(" in {}", p.name))
                                .unwrap_or_default();
                            ui.label(format!("Flow: {}{project}", c.name));
                        }
                    });
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::api_impact::EndpointRef;
    use crate::git::review::insights::ReviewInsights;
    use crate::git::review::local::MergeFacts;
    use crate::git::review::sql_in_diff::{DdlChange, DdlKind};

    fn endpoint(path: &str) -> EndpointRef {
        EndpointRef {
            folder: "API".into(),
            request_id: path.into(),
            name: path.into(),
            method: "GET".into(),
            path: path.into(),
            tables: vec![],
        }
    }

    #[test]
    fn summary_line_lists_non_zero_parts() {
        let i = ReviewInsights {
            local: Some(MergeFacts {
                head_sha: "h".into(),
                target_sha: "t".into(),
                merge_base: "b".into(),
                behind: 0,
                ahead: 1,
                conflicts: Some(vec!["a".into(), "b".into()]),
            }),
            ddl: vec![DdlChange {
                file: "m.sql".into(),
                line: 1,
                kind: DdlKind::DropTable,
                table: "users".into(),
                column: None,
            }],
            endpoints: vec![endpoint("/a"), endpoint("/b"), endpoint("/c")],
            ..Default::default()
        };
        assert_eq!(
            summary_line(&i),
            "2 conflicts · 1 breaking schema change · 3 endpoints"
        );
        assert_eq!(summary_line(&ReviewInsights::default()), "No findings");
    }
}
