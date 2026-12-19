//! Bagian editor Integration Tests untuk kondisi skip, retry, data set, dan
//! kontrak OpenAPI (ADR 0012: UI baru di modul terpisah).

use std::collections::BTreeMap;

use eframe::egui;
use egui_icons::icons as ic;

use super::integration_test_ui::IntegrationTestTabState;
use super::style::{self, tokens};
use crate::http_test_control::{MAX_RETRY_ATTEMPTS, MAX_RETRY_DELAY_MS, RetryOn, RetryPolicy};
use crate::http_tests::{AssertOp, Assertion, HttpTestStep, StepOutcome};

/// Jumlah baris yang ditampilkan di pratinjau data set.
pub(crate) const PREVIEW_ROWS: usize = 5;

/// Pratinjau data set terakhir. Nilai kolom bernama rahasia sudah disamarkan.
#[derive(Debug, Clone, Default)]
pub(crate) struct DataPreview {
    pub columns: Vec<String>,
    pub row_count: usize,
    /// Paling banyak [`PREVIEW_ROWS`] baris, urutan kolom = `columns`.
    pub sample: Vec<Vec<String>>,
    pub error: Option<String>,
}

/// Aksi dari jendela data set; dijalankan di luar render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DataAction {
    PickFile,
    ClearData,
    Preview,
}

/// Bangun pratinjau dari hasil `load_rows` (dipanggil di job latar).
pub(crate) fn build_preview(rows: Result<Vec<BTreeMap<String, String>>, String>) -> DataPreview {
    match rows {
        Err(e) => DataPreview {
            error: Some(e),
            ..Default::default()
        },
        Ok(rows) => {
            let columns = crate::http_test_data::columns(&rows);
            let sample = rows
                .iter()
                .take(PREVIEW_ROWS)
                .map(|row| {
                    columns
                        .iter()
                        .map(|c| {
                            let v = row.get(c).map(String::as_str).unwrap_or("");
                            crate::http_tests::display_var_value(c, v)
                        })
                        .collect()
                })
                .collect();
            DataPreview {
                columns,
                row_count: rows.len(),
                sample,
                error: None,
            }
        }
    }
}

/// Bentuk target kondisi skip di editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CondKind {
    Var,
    Outcome,
    Status,
}

fn split_target(target: &str) -> (CondKind, String) {
    let t = target.trim();
    if let Some(rest) = t.strip_prefix("step:")
        && let Some((id, field)) = rest.rsplit_once('.')
    {
        let kind = if field == "status" {
            CondKind::Status
        } else {
            CondKind::Outcome
        };
        return (kind, id.to_string());
    }
    (
        CondKind::Var,
        t.strip_prefix("var:").unwrap_or(t).to_string(),
    )
}

fn join_target(kind: CondKind, name: &str) -> String {
    match kind {
        CondKind::Var => format!("var:{name}"),
        CondKind::Outcome => format!("step:{name}.outcome"),
        CondKind::Status => format!("step:{name}.status"),
    }
}

const SKIP_OPS: [AssertOp; 6] = [
    AssertOp::Equals,
    AssertOp::NotEquals,
    AssertOp::Contains,
    AssertOp::Exists,
    AssertOp::NotExists,
    AssertOp::Matches,
];

const RETRY_TRIGGERS: [(RetryOn, &str, &str); 4] = [
    (
        RetryOn::Error,
        "No response",
        "Connection errors and timeouts",
    ),
    (RetryOn::Status5xx, "HTTP 5xx", "Server errors"),
    (RetryOn::Status429, "HTTP 429", "Too many requests"),
    (
        RetryOn::AssertionFailed,
        "Failed checks",
        "A response arrived but a check did not hold",
    ),
];

/// Bagian "Conditions and retry" di panel langkah. `true` = berubah.
pub(crate) fn skip_retry_section(
    ui: &mut egui::Ui,
    suite_step_ids: &[String],
    step: &mut HttpTestStep,
) -> bool {
    let mut changed = false;
    let open = step.skip_if.is_some() || step.retry.is_some();
    egui::CollapsingHeader::new(format!(
        "{} Conditions and retry",
        ic::ICON_SKIP_NEXT.codepoint
    ))
    .id_salt(("it_skip_retry", step.id.as_str()))
    .default_open(open)
    .show(ui, |ui| {
        changed |= skip_editor(ui, suite_step_ids, step);
        ui.add_space(tokens::SPACE_MD);
        changed |= retry_editor(ui, step);
    });
    changed
}

fn skip_editor(ui: &mut egui::Ui, suite_step_ids: &[String], step: &mut HttpTestStep) -> bool {
    let mut changed = false;
    let mut on = step.skip_if.is_some();
    if ui
        .checkbox(&mut on, "Skip this step when")
        .on_hover_text(
            "A skipped step is not sent and does not fail the run; steps that need its values are blocked",
        )
        .changed()
    {
        step.skip_if = on.then(|| Assertion {
            target: "var:".into(),
            op: AssertOp::Equals,
            value: String::new(),
        });
        changed = true;
    }
    let Some(cond) = step.skip_if.as_mut() else {
        return changed;
    };
    let (mut kind, mut name) = split_target(&cond.target);
    let before = (kind, name.clone());
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("it_skip_kind", step.id.as_str()))
            .selected_text(match kind {
                CondKind::Var => "Variable",
                CondKind::Outcome => "Result of step",
                CondKind::Status => "HTTP status of step",
            })
            .width(140.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut kind, CondKind::Var, "Variable");
                ui.selectable_value(&mut kind, CondKind::Outcome, "Result of step");
                ui.selectable_value(&mut kind, CondKind::Status, "HTTP status of step");
            });
        if kind == CondKind::Var {
            ui.add(
                egui::TextEdit::singleline(&mut name)
                    .desired_width(110.0)
                    .font(egui::TextStyle::Monospace)
                    .hint_text("env"),
            );
        } else {
            egui::ComboBox::from_id_salt(("it_skip_step", step.id.as_str()))
                .selected_text(if name.is_empty() {
                    "Choose a step".to_string()
                } else {
                    name.clone()
                })
                .width(140.0)
                .show_ui(ui, |ui| {
                    for id in suite_step_ids {
                        ui.selectable_value(&mut name, id.clone(), id);
                    }
                });
        }
        egui::ComboBox::from_id_salt(("it_skip_op", step.id.as_str()))
            .selected_text(cond.op.label())
            .width(100.0)
            .show_ui(ui, |ui| {
                for op in SKIP_OPS {
                    changed |= ui.selectable_value(&mut cond.op, op, op.label()).changed();
                }
            });
        if !matches!(cond.op, AssertOp::Exists | AssertOp::NotExists) {
            if kind == CondKind::Outcome {
                egui::ComboBox::from_id_salt(("it_skip_outcome", step.id.as_str()))
                    .selected_text(cond.value.as_str())
                    .width(90.0)
                    .show_ui(ui, |ui| {
                        for o in [
                            StepOutcome::Passed,
                            StepOutcome::Failed,
                            StepOutcome::Error,
                            StepOutcome::Blocked,
                            StepOutcome::Skipped,
                        ] {
                            let label = o.label().to_ascii_lowercase();
                            changed |= ui
                                .selectable_value(&mut cond.value, label.clone(), label)
                                .changed();
                        }
                    });
            } else {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut cond.value)
                            .desired_width(90.0)
                            .hint_text(if kind == CondKind::Status {
                                "404"
                            } else {
                                "staging"
                            }),
                    )
                    .changed();
            }
        }
    });
    if (kind, name.clone()) != before {
        cond.target = join_target(kind, name.trim());
        changed = true;
    }
    changed
}

fn retry_editor(ui: &mut egui::Ui, step: &mut HttpTestStep) -> bool {
    let mut changed = false;
    if step.is_db() || step.concurrent().is_some() {
        ui.label(
            egui::RichText::new(format!(
                "{} Retry applies to plain HTTP steps only; database steps poll with \"wait until\".",
                ic::ICON_REFRESH.codepoint
            ))
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
        );
        return false;
    }
    let mut attempts = step.retry.as_ref().map(|r| r.attempts).unwrap_or(0);
    ui.horizontal(|ui| {
        ui.label(format!("{} Retry", ic::ICON_REFRESH.codepoint))
            .on_hover_text("Extra attempts after the first one; 0 turns retry off");
        if ui
            .add(egui::DragValue::new(&mut attempts).range(0..=MAX_RETRY_ATTEMPTS))
            .changed()
        {
            changed = true;
            match (attempts, step.retry.as_mut()) {
                (0, _) => step.retry = None,
                (n, Some(r)) => r.attempts = n,
                (n, None) => {
                    step.retry = Some(RetryPolicy {
                        attempts: n,
                        ..Default::default()
                    })
                }
            }
        }
        ui.label("times");
    });
    let mutates = step.mutates();
    let Some(r) = step.retry.as_mut() else {
        return changed;
    };
    egui::Grid::new(("it_retry", step.id.as_str()))
        .num_columns(2)
        .spacing([tokens::SPACE_LG, tokens::SPACE_SM])
        .show(ui, |ui| {
            ui.label("First delay (ms)");
            changed |= ui
                .add(
                    egui::DragValue::new(&mut r.delay_ms)
                        .range(0..=MAX_RETRY_DELAY_MS)
                        .speed(50),
                )
                .changed();
            ui.end_row();
            ui.label("Backoff").on_hover_text(
                "Each next delay is multiplied by this factor (capped at 60 seconds)",
            );
            changed |= ui
                .add(
                    egui::DragValue::new(&mut r.backoff)
                        .range(1.0..=4.0)
                        .speed(0.1)
                        .max_decimals(1),
                )
                .changed();
            ui.end_row();
            ui.label("Retry on");
            ui.vertical(|ui| {
                for (on, label, tip) in RETRY_TRIGGERS {
                    let mut checked = r.on.contains(&on);
                    if ui
                        .checkbox(&mut checked, label)
                        .on_hover_text(tip)
                        .changed()
                    {
                        if checked {
                            r.on.push(on);
                        } else {
                            r.on.retain(|o| *o != on);
                        }
                        changed = true;
                    }
                }
            });
            ui.end_row();
        });
    let risky = r.on.iter().any(|o| !matches!(o, RetryOn::Error));
    if mutates && risky {
        ui.label(
            egui::RichText::new(
                "Retrying a write after a server answer can create duplicate data.",
            )
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(ui.ctx(), style::Tone::Warning)),
        );
    }
    if r.on.is_empty() {
        ui.label(
            egui::RichText::new("Choose at least one trigger, or the step is never retried.")
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Warning)),
        );
    }
    changed
}

/// Jendela data set suite. Mengembalikan aksi yang perlu I/O (dijalankan di
/// luar render: dialog file, pratinjau di job latar).
pub(crate) fn data_set_window(
    ctx: &egui::Context,
    st: &mut IntegrationTestTabState,
) -> Option<DataAction> {
    if !st.data_window {
        return None;
    }
    let mut open = true;
    // Pratinjau pertama otomatis saat jendela dibuka (dibaca di job latar).
    let mut action = (st.suite.data.is_some() && st.data_preview.is_none() && !st.data_loading)
        .then_some(DataAction::Preview);
    let mut changed = false;
    egui::Window::new(format!("{} Data set", ic::ICON_TABLE_ROWS.codepoint))
        .id(egui::Id::new(("it_data_window", st.suite_id().to_string())))
        .open(&mut open)
        .resizable(true)
        .default_width(520.0)
        .default_pos(ctx.content_rect().center() - egui::vec2(260.0, 160.0))
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "Run the whole suite once per row. Each column becomes a variable {{column}}, plus {{iteration}}. Cleanup runs after every row.",
                )
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
            );
            ui.add_space(tokens::SPACE_SM);
            match st.suite.data.as_mut() {
                None => {
                    ui.label("This suite runs once, without a data set.");
                }
                Some(data) => {
                    let source = if data.file.trim().is_empty() {
                        format!("{} inline rows", data.rows.len())
                    } else {
                        data.file.clone()
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Source").strong());
                        ui.label(egui::RichText::new(source).family(egui::FontFamily::Monospace));
                    });
                    changed |= ui
                        .checkbox(&mut data.stop_on_failure, "Stop after a failed iteration")
                        .on_hover_text("Later rows are not run once one row has a failed test step")
                        .changed();
                }
            }
            ui.add_space(tokens::SPACE_SM);
            ui.horizontal(|ui| {
                #[cfg(not(target_os = "ios"))]
                if ui
                    .button(format!("{} Choose file…", ic::ICON_FOLDER_OPEN.codepoint))
                    .on_hover_text("A .csv file with a header row, or a .json array of objects")
                    .clicked()
                {
                    action = Some(DataAction::PickFile);
                }
                if st.suite.data.is_some() {
                    if ui
                        .button(format!("{} Preview", ic::ICON_REFRESH.codepoint))
                        .clicked()
                    {
                        action = Some(DataAction::Preview);
                    }
                    if ui
                        .button(format!("{} Remove data set", ic::ICON_DELETE.codepoint))
                        .clicked()
                    {
                        action = Some(DataAction::ClearData);
                    }
                }
            });
            if st.data_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the data set…");
                });
            } else if let Some(p) = &st.data_preview {
                ui.add_space(tokens::SPACE_SM);
                preview_table(ui, p);
            }
        });
    if changed {
        st.mark_dirty();
    }
    if !open {
        st.data_window = false;
    }
    action
}

fn preview_table(ui: &mut egui::Ui, p: &DataPreview) {
    if let Some(e) = &p.error {
        ui.label(
            egui::RichText::new(e)
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Danger)),
        );
        return;
    }
    ui.label(format!(
        "{} rows, columns: {}",
        p.row_count,
        p.columns.join(", ")
    ));
    if p.sample.is_empty() {
        return;
    }
    egui::ScrollArea::horizontal()
        .id_salt("it_data_preview")
        .show(ui, |ui| {
            egui::Grid::new("it_data_preview_grid")
                .striped(true)
                .num_columns(p.columns.len() + 1)
                .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("#").strong());
                    for c in &p.columns {
                        ui.label(egui::RichText::new(c).strong());
                    }
                    ui.end_row();
                    for (n, row) in p.sample.iter().enumerate() {
                        ui.label((n + 1).to_string());
                        for cell in row {
                            ui.label(crate::repo_scan::truncate_chars(cell, 60));
                        }
                        ui.end_row();
                    }
                });
        });
    if p.row_count > p.sample.len() {
        ui.label(
            egui::RichText::new(format!("First {} rows shown", p.sample.len()))
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
        );
    }
}

/// Aksi dari jendela kontrak OpenAPI; dijalankan di luar render.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContractAction {
    PickFile,
    Remove,
    Validate,
}

/// Ringkasan validasi spesifikasi: "12 operations (OpenAPI 3.0)" atau pesan galat.
pub(crate) fn describe_spec(
    spec: Result<crate::openapi_spec::OpenApiSpec, String>,
) -> Result<String, String> {
    spec.map(|s| {
        format!(
            "{} operation{} ({})",
            s.operations.len(),
            if s.operations.len() == 1 { "" } else { "s" },
            s.dialect.label()
        )
    })
}

/// Jendela kontrak OpenAPI suite. Mengembalikan aksi yang perlu I/O.
pub(crate) fn contract_window(
    ctx: &egui::Context,
    st: &mut IntegrationTestTabState,
) -> Option<ContractAction> {
    if !st.contract_window {
        return None;
    }
    let mut open = true;
    // Validasi pertama otomatis saat jendela dibuka (dibaca di job latar).
    let mut action =
        (st.suite.contract.is_some() && st.contract_info.is_none() && !st.contract_loading)
            .then_some(ContractAction::Validate);
    let mut changed = false;
    egui::Window::new(format!("{} OpenAPI contract", ic::ICON_POLICY.codepoint))
        .id(egui::Id::new(("it_contract_window", st.suite_id().to_string())))
        .open(&mut open)
        .resizable(true)
        .default_width(480.0)
        .default_pos(ctx.content_rect().center() - egui::vec2(240.0, 120.0))
        .collapsible(false)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "Check every response against an OpenAPI 3.x or Swagger 2.0 document: the status must be documented and the body must match its schema.",
                )
                .size(tokens::TEXT_SMALL)
                .color(style::tone_color(ui.ctx(), style::Tone::Muted)),
            );
            ui.add_space(tokens::SPACE_SM);
            match st.suite.contract.as_mut() {
                None => {
                    ui.label("This suite has no contract.");
                }
                Some(c) => {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("File").strong());
                        ui.label(
                            egui::RichText::new(&c.spec_path).family(egui::FontFamily::Monospace),
                        );
                    });
                    changed |= ui
                        .checkbox(&mut c.enforce, "Fail the step when the response breaks the contract")
                        .on_hover_text("When off, contract problems are reported as warnings only")
                        .changed();
                }
            }
            ui.add_space(tokens::SPACE_SM);
            ui.horizontal(|ui| {
                #[cfg(not(target_os = "ios"))]
                if ui
                    .button(format!("{} Choose file…", ic::ICON_FOLDER_OPEN.codepoint))
                    .on_hover_text("An OpenAPI or Swagger document in JSON or YAML")
                    .clicked()
                {
                    action = Some(ContractAction::PickFile);
                }
                if st.suite.contract.is_some() {
                    if ui
                        .button(format!("{} Validate", ic::ICON_REFRESH.codepoint))
                        .clicked()
                    {
                        action = Some(ContractAction::Validate);
                    }
                    if ui
                        .button(format!("{} Remove contract", ic::ICON_DELETE.codepoint))
                        .clicked()
                    {
                        action = Some(ContractAction::Remove);
                    }
                }
            });
            if st.contract_loading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading the contract…");
                });
            } else if let Some(info) = &st.contract_info {
                ui.add_space(tokens::SPACE_SM);
                let (text, tone) = match info {
                    Ok(s) => (s.as_str(), style::Tone::Success),
                    Err(e) => (e.as_str(), style::Tone::Danger),
                };
                ui.label(
                    egui::RichText::new(text)
                        .size(tokens::TEXT_SMALL)
                        .color(style::tone_color(ui.ctx(), tone)),
                );
            }
        });
    if changed {
        st.mark_dirty();
    }
    if !open {
        st.contract_window = false;
    }
    action
}

/// Kartu cakupan kontrak di Results: empat hitungan, daftar operasi yang
/// belum diuji, dan panggilan ke operasi yang tidak ada di kontrak.
pub(crate) fn contract_coverage_card(
    ui: &mut egui::Ui,
    suite_id: &str,
    cov: &crate::http_test_contract::ContractCoverage,
) {
    style::theme_card_frame(ui.ctx()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(ic::ICON_POLICY.codepoint).size(tokens::ICON_INLINE));
            ui.label(egui::RichText::new("Contract coverage").strong());
        });
        ui.add_space(tokens::SPACE_XS);
        if let Some(e) = &cov.error {
            ui.label(
                egui::RichText::new(e)
                    .size(tokens::TEXT_SMALL)
                    .color(style::tone_color(ui.ctx(), style::Tone::Danger)),
            );
            return;
        }
        ui.horizontal_wrapped(|ui| {
            let muted = style::tone_color(ui.ctx(), style::Tone::Muted);
            for (n, label, tone) in [
                (cov.documented, "documented", None),
                (cov.exercised.len(), "exercised", Some(style::Tone::Success)),
                (cov.missing.len(), "not exercised", None),
                (
                    cov.undocumented.len(),
                    "not in the contract",
                    (!cov.undocumented.is_empty()).then_some(style::Tone::Warning),
                ),
            ] {
                let color = tone
                    .map(|t| style::tone_color(ui.ctx(), t))
                    .unwrap_or(muted);
                ui.label(egui::RichText::new(n.to_string()).strong().color(color));
                ui.label(egui::RichText::new(label).color(muted));
                ui.add_space(tokens::SPACE_MD);
            }
        });
        if !cov.undocumented.is_empty() {
            ui.add_space(tokens::SPACE_XS);
            let warn = style::tone_color(ui.ctx(), style::Tone::Warning);
            for op in cov.undocumented.iter().take(COVERAGE_LIST_MAX) {
                // Ikon di label terpisah: font ikon tidak selalu ada di family Monospace.
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(ic::ICON_WARNING.codepoint)
                            .size(tokens::TEXT_SMALL)
                            .color(warn),
                    );
                    ui.label(
                        egui::RichText::new(op)
                            .family(egui::FontFamily::Monospace)
                            .size(tokens::TEXT_SMALL)
                            .color(warn),
                    );
                });
            }
        }
        if !cov.missing.is_empty() {
            egui::CollapsingHeader::new(format!("Not exercised ({})", cov.missing.len()))
                .id_salt(("it_contract_missing", suite_id))
                .default_open(false)
                .show(ui, |ui| {
                    for op in cov.missing.iter().take(COVERAGE_LIST_MAX) {
                        ui.label(
                            egui::RichText::new(op)
                                .family(egui::FontFamily::Monospace)
                                .size(tokens::TEXT_SMALL),
                        );
                    }
                    if cov.missing.len() > COVERAGE_LIST_MAX {
                        ui.label(format!(
                            "…and {} more",
                            cov.missing.len() - COVERAGE_LIST_MAX
                        ));
                    }
                });
        }
    });
}

/// Batas baris daftar di kartu cakupan.
const COVERAGE_LIST_MAX: usize = 100;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_redacts_sensitive_columns_and_caps_rows() {
        let rows: Vec<BTreeMap<String, String>> = (0..8)
            .map(|i| {
                BTreeMap::from([
                    ("email".to_string(), format!("u{i}@x")),
                    ("password".to_string(), "S3cret!".to_string()),
                ])
            })
            .collect();
        let p = build_preview(Ok(rows));
        assert_eq!(p.row_count, 8);
        assert_eq!(p.sample.len(), PREVIEW_ROWS);
        assert_eq!(p.columns, ["email", "password"]);
        assert!(p.sample.iter().flatten().all(|c| c != "S3cret!"));
        assert_eq!(p.sample[0][0], "u0@x");
        let e = build_preview(Err("bad".into()));
        assert_eq!(e.error.as_deref(), Some("bad"));
    }

    #[test]
    fn spec_summary_names_count_and_dialect() {
        let spec = crate::openapi_spec::parse(
            r#"{"openapi":"3.0.3","paths":{"/a":{"get":{"responses":{"200":{"description":"ok"}}}}}}"#,
        );
        assert_eq!(describe_spec(spec).unwrap(), "1 operation (OpenAPI 3.0)");
        assert!(describe_spec(Err("bad".into())).is_err());
    }

    #[test]
    fn skip_targets_round_trip() {
        for t in ["var:env", "step:login.outcome", "step:login.status"] {
            let (k, n) = split_target(t);
            assert_eq!(join_target(k, &n), t);
        }
    }
}
