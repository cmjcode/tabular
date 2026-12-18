//! Editor baris bersama untuk aturan respons: "simpan dari respons"
//! (extract), checks (assertion) dan "before send" (set variabel). Dipakai
//! oleh editor langkah integration test dan tab Scripts di REST client.

use eframe::egui;
use egui_icons::icons as ic;

use super::style::{self, tokens};
use crate::http_script::{ScriptOutcome, SetVar};
use crate::http_tests::{AssertOp, AssertResult, Assertion, Extract};

/// Petunjuk teks untuk satu editor baris.
#[derive(Clone, Copy)]
pub(crate) struct RowHints<'a> {
    /// Hint kolom pertama (nama variabel / field).
    pub first: &'a str,
    /// Hint kolom nilai (sumber / nilai harapan).
    pub second: &'a str,
    /// Penjelasan sintaks di ikon bantuan kolom sumber / field.
    pub help: &'a str,
}

/// Penjelasan target respons untuk REST client dan langkah HTTP.
pub(crate) const RESPONSE_FIELD_HELP: &str = "What to check in the response:\n\
status: the HTTP status code\n\
time_ms: the response time in ms\n\
body: the whole response body\n\
header:Content-Type: a response header\n\
cookie:session: a cookie set by the response\n\
json:$.data.id: a value in the JSON body";

/// Nama operator yang mudah dibaca untuk daftar pilihan.
pub(crate) fn op_text(op: AssertOp) -> &'static str {
    match op {
        AssertOp::LessThan => "is less than",
        AssertOp::GreaterThan => "is greater than",
        AssertOp::Equals => "equals",
        AssertOp::NotEquals => "does not equal",
        AssertOp::Contains => "contains",
        AssertOp::NotContains => "does not contain",
        AssertOp::Exists => "exists",
        AssertOp::NotExists => "does not exist",
        AssertOp::Matches => "matches regex",
        AssertOp::Approx => "is about (number)",
        AssertOp::MatchesSchema => "matches JSON schema",
    }
}

/// Jumlah check yang lulus dan gagal. Extract yang hilang sudah tercatat
/// sebagai check gagal di `outcome.assertions`.
pub(crate) fn results_summary(outcome: &ScriptOutcome) -> (usize, usize) {
    let failed = outcome.failed();
    (outcome.assertions.len() - failed, failed)
}

fn weak(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .small()
            .color(ui.visuals().weak_text_color()),
    );
}

fn help_icon(ui: &mut egui::Ui, text: &str) {
    if text.is_empty() {
        return;
    }
    ui.label(
        egui::RichText::new(ic::ICON_HELP_OUTLINE.codepoint)
            .size(tokens::TEXT_BODY)
            .color(ui.visuals().weak_text_color()),
    )
    .on_hover_text(text);
}

fn remove_button(ui: &mut egui::Ui, tip: &str) -> bool {
    ui.add(
        egui::Button::new(egui::RichText::new(ic::ICON_CLOSE.codepoint).size(tokens::TEXT_BODY))
            .frame(false),
    )
    .on_hover_text(tip)
    .clicked()
}

/// Grid "nama ← sumber" untuk extract. Tidak menggambar apa pun bila kosong.
pub(crate) fn extract_rows(
    ui: &mut egui::Ui,
    id_salt: &str,
    rows: &mut Vec<Extract>,
    hints: RowHints<'_>,
) -> bool {
    if rows.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut remove: Option<usize> = None;
    egui::Grid::new((id_salt, "extract"))
        .num_columns(4)
        .spacing([tokens::SPACE_SM, tokens::SPACE_SM])
        .show(ui, |ui| {
            weak(ui, "Name");
            ui.label("");
            ui.horizontal(|ui| {
                weak(ui, "Taken from");
                help_icon(ui, hints.help);
            });
            ui.label("");
            ui.end_row();
            for (n, ex) in rows.iter_mut().enumerate() {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut ex.var)
                            .desired_width(110.0)
                            .hint_text(hints.first),
                    )
                    .changed();
                ui.label(
                    egui::RichText::new(ic::ICON_ARROW_BACK.codepoint)
                        .size(tokens::TEXT_BODY)
                        .color(ui.visuals().weak_text_color()),
                );
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut ex.from)
                            .desired_width(170.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(hints.second),
                    )
                    .changed();
                if remove_button(ui, "Remove this value") {
                    remove = Some(n);
                }
                ui.end_row();
            }
        });
    if let Some(n) = remove {
        rows.remove(n);
        changed = true;
    }
    changed
}

/// Grid checks: status hasil terakhir, field, operator, nilai. `results`
/// sejajar dengan `rows` (index yang sama). Tidak menggambar apa pun bila kosong.
pub(crate) fn assertion_rows(
    ui: &mut egui::Ui,
    id_salt: &str,
    rows: &mut Vec<Assertion>,
    results: Option<&[AssertResult]>,
    hints: RowHints<'_>,
) -> bool {
    if rows.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut remove: Option<usize> = None;
    egui::Grid::new((id_salt, "asserts"))
        .num_columns(5)
        .spacing([tokens::SPACE_SM, tokens::SPACE_SM])
        .show(ui, |ui| {
            ui.label("");
            ui.horizontal(|ui| {
                weak(ui, "Field");
                help_icon(ui, hints.help);
            });
            weak(ui, "Condition");
            weak(ui, "Value");
            ui.label("");
            ui.end_row();
            for (n, a) in rows.iter_mut().enumerate() {
                match results.and_then(|r| r.get(n)) {
                    Some(r) => {
                        let (g, tone, tip) = if r.passed {
                            (
                                ic::ICON_CHECK_CIRCLE.codepoint,
                                style::Tone::Success,
                                "Held in the last run",
                            )
                        } else {
                            (
                                ic::ICON_CANCEL.codepoint,
                                style::Tone::Danger,
                                "Did not hold in the last run",
                            )
                        };
                        ui.label(egui::RichText::new(g).color(style::tone_color(ui.ctx(), tone)))
                            .on_hover_text(format!(
                                "{tip}. Actual: {}",
                                r.actual.clone().unwrap_or_else(|| "(missing)".into())
                            ));
                    }
                    None => {
                        ui.label("");
                    }
                }
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut a.target)
                            .desired_width(110.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(hints.first),
                    )
                    .changed();
                egui::ComboBox::from_id_salt((id_salt, "op", n))
                    .selected_text(op_text(a.op))
                    .width(110.0)
                    .show_ui(ui, |ui| {
                        for op in AssertOp::ALL {
                            changed |= ui.selectable_value(&mut a.op, op, op_text(op)).changed();
                        }
                    });
                if matches!(a.op, AssertOp::Exists | AssertOp::NotExists) {
                    ui.label("");
                } else if a.op == AssertOp::MatchesSchema {
                    // Editor skema lebar di bawah tabel; sel grid terlalu sempit.
                    weak(ui, "Schema below");
                } else {
                    changed |= ui
                        .add(
                            egui::TextEdit::singleline(&mut a.value)
                                .desired_width(80.0)
                                .hint_text(hints.second),
                        )
                        .changed();
                }
                if remove_button(ui, "Remove this check") {
                    remove = Some(n);
                }
                ui.end_row();
            }
        });
    for (n, a) in rows.iter_mut().enumerate() {
        if a.op != AssertOp::MatchesSchema {
            continue;
        }
        ui.add_space(tokens::SPACE_XS);
        weak(
            ui,
            &format!("Schema for check {} ({})", n + 1, a.target.trim()),
        );
        changed |= schema_value_editor(ui, &mut a.value);
    }
    if let Some(n) = remove {
        rows.remove(n);
        changed = true;
    }
    changed
}

/// Grid "Before send": aktif, variabel, nilai (template).
pub(crate) fn set_var_rows(
    ui: &mut egui::Ui,
    id_salt: &str,
    rows: &mut Vec<SetVar>,
    hints: RowHints<'_>,
) -> bool {
    if rows.is_empty() {
        return false;
    }
    let mut changed = false;
    let mut remove: Option<usize> = None;
    egui::Grid::new((id_salt, "set_vars"))
        .num_columns(4)
        .spacing([tokens::SPACE_SM, tokens::SPACE_SM])
        .show(ui, |ui| {
            ui.label("");
            weak(ui, "Variable");
            ui.horizontal(|ui| {
                weak(ui, "Value");
                help_icon(ui, hints.help);
            });
            ui.label("");
            ui.end_row();
            for (n, row) in rows.iter_mut().enumerate() {
                changed |= ui
                    .checkbox(&mut row.enabled, "")
                    .on_hover_text("Use this row when sending")
                    .changed();
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut row.var)
                            .desired_width(110.0)
                            .hint_text(hints.first),
                    )
                    .changed();
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut row.value)
                            .desired_width(220.0)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(hints.second),
                    )
                    .changed();
                if remove_button(ui, "Remove this variable") {
                    remove = Some(n);
                }
                ui.end_row();
            }
        });
    if let Some(n) = remove {
        rows.remove(n);
        changed = true;
    }
    changed
}

/// Batas teks skema di editor assertion.
const SCHEMA_MAX_CHARS: usize = 64 * 1024;

/// Editor JSON Schema multi-baris; galat parse ditampilkan di bawahnya
/// (parse ≤ 64 KiB per frame hanya CPU, tanpa I/O).
pub(crate) fn schema_value_editor(ui: &mut egui::Ui, value: &mut String) -> bool {
    let mut changed = false;
    ui.vertical(|ui| {
        changed = ui
            .add(
                egui::TextEdit::multiline(value)
                    .code_editor()
                    .desired_rows(6)
                    .desired_width(f32::INFINITY)
                    .char_limit(SCHEMA_MAX_CHARS)
                    .hint_text(r#"{"type": "object", "required": ["id"]}"#),
            )
            .on_hover_text("JSON Schema (Draft 2020-12 keywords). Variables are not substituted.")
            .changed();
        if let Err(e) = serde_json::from_str::<serde_json::Value>(value) {
            ui.label(
                egui::RichText::new(format!("Not valid JSON: {e}"))
                    .small()
                    .color(style::tone_color(ui.ctx(), style::Tone::Danger)),
            );
        }
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_summary_counts_missing_extracts_as_failed() {
        let script = crate::http_script::RequestScript {
            extract: vec![Extract {
                var: "tok".into(),
                from: "json:$.nope".into(),
            }],
            assertions: vec![Assertion {
                target: "status".into(),
                op: AssertOp::Equals,
                value: "200".into(),
            }],
            ..Default::default()
        };
        let resp = crate::models::structs::HttpClientResponse {
            status: 200,
            body: "{}".into(),
            ..Default::default()
        };
        let out = crate::http_script::run_after(&script, &resp, &Default::default());
        assert_eq!(results_summary(&out), (1, 1));
        assert_eq!(results_summary(&ScriptOutcome::default()), (0, 0));
    }
}
