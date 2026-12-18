//! Tab Schema Compare: pilih dua database, bandingkan seluruh skema di latar
//! belakang, tinjau perubahan per objek, lalu lihat/salin/simpan/terapkan
//! skrip maju (Up) atau rollback (Down).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use eframe::egui;
use egui_icons::icons as i;
use serde::{Deserialize, Serialize};

use super::Tabular;
use super::background_tasks::TaskId;
use super::style::{self, Tone, tokens};
use super::transfer_ui::{EndpointPick, error_label, muted_label};
use crate::models::enums::DatabaseType;
use crate::models::structs::ConnectionConfig;
use crate::schema_compare::apply::{ApplyReport, Preflight};
use crate::schema_compare::diff::{ChangeKind, ObjectSnapshot, SchemaCompareOptions, SchemaDiff};
use crate::schema_compare::script::{ScriptOptions, ScriptPair, script_pair};
use crate::schema_compare::{ObjectKind, SchemaModel};

pub(crate) use super::schema_compare_jobs::{start_apply, start_compare};

/// Satu sisi perbandingan. Hanya id koneksi dan nama; tidak pernah memuat
/// `ConnectionConfig`, jadi aman disimpan ke sesi.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompareSide {
    pub connection_id: Option<i64>,
    pub database: Option<String>,
    pub schema: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CompareStatus {
    Idle,
    Running { started: Instant },
    Done,
    Error(String),
    Applying,
    Applied(ApplyReport),
}

/// Dialog konfirmasi "Apply to Target" yang sedang terbuka.
#[derive(Clone, Debug)]
pub(crate) struct ApplyConfirm {
    pub down: bool,
    pub preflight: Preflight,
    pub target_label: String,
    /// Nama database tujuan yang harus diketik bila skrip men-drop sesuatu.
    pub expected_name: String,
    pub warnings: Vec<String>,
}

/// State tab Schema Compare (disimpan di `QueryTab::schema_compare_state`).
#[derive(Clone)]
pub struct SchemaCompareTabState {
    pub source: CompareSide,
    pub target: CompareSide,
    pub options: SchemaCompareOptions,
    pub script_opts: ScriptOptions,
    pub status: CompareStatus,
    pub result: Option<(SchemaDiff, ScriptPair)>,
    pub selected: Option<usize>,
    pub filter: String,
    pub show_down: bool,
    /// Model kedua sisi dari compare terakhir; dipakai menyusun ulang skrip
    /// saat opsi skrip berubah tanpa membaca ulang database.
    pub(crate) models: Option<Arc<(SchemaModel, SchemaModel)>>,
    /// Teks skrip Up/Down yang sudah dirender untuk engine tujuan.
    pub(crate) rendered: Option<(String, String)>,
    pub(crate) cancel: Arc<AtomicBool>,
    pub(crate) task: Option<TaskId>,
    /// Naik setiap compare baru; hasil job lama diabaikan.
    pub(crate) run_id: u64,
    pub(crate) confirm: Option<ApplyConfirm>,
    source_pick: EndpointPick,
    target_pick: EndpointPick,
}

impl std::fmt::Debug for SchemaCompareTabState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SchemaCompareTabState")
            .field("source", &self.source)
            .field("target", &self.target)
            .field("status", &self.status)
            .field(
                "changes",
                &self.result.as_ref().map(|(d, _)| d.changes.len()),
            )
            .finish_non_exhaustive()
    }
}

impl Default for SchemaCompareTabState {
    fn default() -> Self {
        Self::new(CompareSide::default(), CompareSide::default())
    }
}

impl SchemaCompareTabState {
    pub fn new(source: CompareSide, target: CompareSide) -> Self {
        let pick =
            |side: &CompareSide| EndpointPick::new(side.connection_id, side.database.clone());
        Self {
            source_pick: pick(&source),
            target_pick: pick(&target),
            source,
            target,
            options: SchemaCompareOptions::default(),
            script_opts: ScriptOptions::default(),
            status: CompareStatus::Idle,
            result: None,
            selected: None,
            filter: String::new(),
            show_down: false,
            models: None,
            rendered: None,
            cancel: Arc::new(AtomicBool::new(false)),
            task: None,
            run_id: 0,
            confirm: None,
        }
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.status,
            CompareStatus::Running { .. } | CompareStatus::Applying
        )
    }

    /// Simpan hasil compare dan render skripnya.
    pub(crate) fn set_result(&mut self, models: Arc<(SchemaModel, SchemaModel)>) {
        self.models = Some(models);
        self.selected = None;
        self.recompute_scripts();
        self.status = CompareStatus::Done;
    }

    /// Susun ulang diff dan skrip dari model tersimpan (murni, tanpa I/O).
    pub(crate) fn recompute_scripts(&mut self) {
        let Some(models) = self.models.clone() else {
            return;
        };
        let (src, dst) = (&models.0, &models.1);
        let diff = crate::schema_compare::diff_schema(src, dst, &self.options);
        let pair = script_pair(src, dst, &self.options, &self.script_opts);
        self.rendered = Some((pair.up.render(&dst.db), pair.down.render(&dst.db)));
        if self.selected.is_some_and(|i| i >= diff.changes.len()) {
            self.selected = None;
        }
        self.result = Some((diff, pair));
    }
}

/// Label satu sisi: nama koneksi / database / schema. Tidak pernah memakai
/// host, user atau password.
pub(crate) fn side_label(connections: &[ConnectionConfig], side: &CompareSide) -> String {
    let Some(name) = side
        .connection_id
        .and_then(|id| connections.iter().find(|c| c.id == Some(id)))
        .map(|c| c.name.clone())
    else {
        return "No connection".to_string();
    };
    let mut parts = vec![name];
    for p in [&side.database, &side.schema].into_iter().flatten() {
        let p = p.trim();
        if !p.is_empty() {
            parts.push(p.to_string());
        }
    }
    parts.join(" / ")
}

/// Indeks perubahan yang cocok dengan `filter` (nama objek atau jenis objek,
/// tanpa membedakan huruf besar/kecil).
pub(crate) fn change_rows(diff: &SchemaDiff, filter: &str) -> Vec<usize> {
    let f = filter.trim().to_lowercase();
    diff.changes
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            f.is_empty()
                || c.key.display().to_lowercase().contains(&f)
                || c.key.kind.label().to_lowercase().contains(&f)
        })
        .map(|(i, _)| i)
        .collect()
}

fn change_tone(kind: ChangeKind) -> Tone {
    match kind {
        ChangeKind::Create => Tone::Success,
        ChangeKind::Drop => Tone::Danger,
        ChangeKind::Alter => Tone::Warning,
    }
}

/// Ringkasan satu snapshot objek sebagai teks (tanpa nilai data).
fn snapshot_text(snap: &ObjectSnapshot) -> String {
    match snap {
        ObjectSnapshot::Table(t) => {
            let mut out: Vec<String> = t
                .columns
                .iter()
                .map(|c| {
                    let mut line = format!("{} {}", c.name, c.data_type);
                    if !c.nullable {
                        line.push_str(" NOT NULL");
                    }
                    if let Some(d) = &c.default {
                        line.push_str(&format!(" DEFAULT {d}"));
                    }
                    line
                })
                .collect();
            if !t.primary_key.is_empty() {
                out.push(format!("PRIMARY KEY ({})", t.primary_key.join(", ")));
            }
            out.join("\n")
        }
        ObjectSnapshot::Column(c) => {
            let mut line = format!("{} {}", c.name, c.data_type);
            if !c.nullable {
                line.push_str(" NOT NULL");
            }
            if let Some(d) = &c.default {
                line.push_str(&format!(" DEFAULT {d}"));
            }
            line
        }
        ObjectSnapshot::Index(ix) => format!(
            "{}INDEX {} ({}){}",
            if ix.unique { "UNIQUE " } else { "" },
            ix.name,
            ix.columns.join(", "),
            ix.method
                .as_ref()
                .map(|m| format!(" USING {m}"))
                .unwrap_or_default()
        ),
        ObjectSnapshot::ForeignKey(fk) => {
            let mut s = format!(
                "{} ({}) REFERENCES {} ({})",
                fk.name,
                fk.columns.join(", "),
                fk.ref_table,
                fk.ref_columns.join(", ")
            );
            if let Some(a) = &fk.on_delete {
                s.push_str(&format!(" ON DELETE {a}"));
            }
            if let Some(a) = &fk.on_update {
                s.push_str(&format!(" ON UPDATE {a}"));
            }
            s
        }
        ObjectSnapshot::Check(c) => format!("{} CHECK ({})", c.name, c.expression),
        ObjectSnapshot::Definition(d) => d.definition.clone(),
        ObjectSnapshot::PrimaryKey(cols) => format!("PRIMARY KEY ({})", cols.join(", ")),
    }
}

/// Baris diff side-by-side dari dua teks (LCS per baris).
fn definition_rows(old: &str, new: &str) -> Vec<crate::git::diff::DiffRow> {
    use crate::ai_query_fix::DiffKind;
    use crate::git::diff::{DiffRow, RowKind};
    let (mut l, mut r) = (0u32, 0u32);
    crate::ai_query_fix::line_diff(old, new)
        .into_iter()
        .map(|line| match line.kind {
            DiffKind::Same => {
                l += 1;
                r += 1;
                DiffRow {
                    kind: RowKind::Context,
                    hunk_header: String::new(),
                    left_num: Some(l),
                    left: Some(line.text.clone()),
                    right_num: Some(r),
                    right: Some(line.text),
                }
            }
            DiffKind::Removed => {
                l += 1;
                DiffRow {
                    kind: RowKind::Change,
                    hunk_header: String::new(),
                    left_num: Some(l),
                    left: Some(line.text),
                    right_num: None,
                    right: None,
                }
            }
            DiffKind::Added => {
                r += 1;
                DiffRow {
                    kind: RowKind::Change,
                    hunk_header: String::new(),
                    left_num: None,
                    left: None,
                    right_num: Some(r),
                    right: Some(line.text),
                }
            }
        })
        .collect()
}

// ─── Membuka tab ────────────────────────────────────────────────────────────

const TAB_TITLE: &str = "Schema Compare";

/// Buka tab Schema Compare baru. `source` mengisi sisi sumber (koneksi dan
/// database dari sidebar atau menu).
pub(crate) fn open_schema_compare_tab(t: &mut Tabular, source: Option<(i64, Option<String>)>) {
    let side = source
        .map(|(id, database)| CompareSide {
            connection_id: Some(id),
            database,
            schema: None,
        })
        .unwrap_or_default();
    open_with_state(t, SchemaCompareTabState::new(side, CompareSide::default()));
}

/// Buka tab dengan state siap pakai (dipakai pemulihan sesi).
pub(crate) fn open_with_state(t: &mut Tabular, state: SchemaCompareTabState) {
    crate::editor::create_new_tab(t, TAB_TITLE.to_string(), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.schema_compare_state = Some(state);
    }
}

// ─── Render ─────────────────────────────────────────────────────────────────

/// Aksi dari render yang butuh `&mut Tabular`.
#[derive(Default)]
struct Actions {
    compare: bool,
    stop: bool,
    rescript: bool,
    copy: bool,
    open_editor: bool,
    save: bool,
    apply: bool,
    /// Jawaban dialog konfirmasi: `(jalankan, skrip Down)`.
    confirm_apply: Option<(bool, bool)>,
}

/// Gambar tab Schema Compare yang aktif.
pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    render_tab(t, ui, t.active_tab_index);
}

/// Render tab pada index `idx` (panel utama atau panel kanan split view).
pub fn render_tab(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let Some(tab) = t.query_tabs.get_mut(idx) else {
        return;
    };
    let tab_id = tab.id;
    let Some(mut st) = tab.schema_compare_state.take() else {
        return;
    };
    let ctx = ui.ctx().clone();
    let mut a = Actions::default();

    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(
            tokens::SPACE_XL as i8,
            tokens::SPACE_MD as i8,
        ))
        .show(ui, |ui| render_toolbar(t, ui, tab_id, &mut st, &mut a));
    ui.painter().hline(
        ui.max_rect().x_range(),
        ui.cursor().top(),
        egui::Stroke::new(1.0, style::nav_border(&ctx)),
    );
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(
            tokens::SPACE_XL as i8,
            tokens::SPACE_MD as i8,
        ))
        .show(ui, |ui| render_body(t, ui, tab_id, &mut st, &mut a));

    if let Some(confirm) = st.confirm.clone() {
        a.confirm_apply = render_confirm(&ctx, tab_id, &confirm).map(|ok| (ok, confirm.down));
    }
    if st.is_running() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    // Kembalikan state sebelum aksi yang mencari tab lewat id.
    if let Some(tab) = t.query_tabs.iter_mut().find(|q| q.id == tab_id) {
        if tab.schema_compare_state.is_none() {
            tab.schema_compare_state = Some(st);
        }
    } else {
        return;
    }
    apply_actions(t, &ctx, tab_id, a);
}

fn state_mut(t: &mut Tabular, tab_id: usize) -> Option<&mut SchemaCompareTabState> {
    t.query_tabs
        .iter_mut()
        .find(|q| q.id == tab_id)
        .and_then(|q| q.schema_compare_state.as_mut())
}

fn is_schema_engine(db: Option<DatabaseType>) -> bool {
    matches!(db, Some(DatabaseType::PostgreSQL | DatabaseType::MsSQL))
}

fn render_side(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    title: &str,
    salt: String,
    pick: &mut EndpointPick,
    side: &mut CompareSide,
) {
    ui.vertical(|ui| {
        ui.set_width(380.0);
        ui.label(egui::RichText::new(title).strong().size(tokens::TEXT_BODY));
        ui.add_space(tokens::SPACE_XS);
        pick.ui(ui, t, &salt);
        let db = pick.db_type(t);
        side.connection_id = pick.conn_id;
        side.database = Some(pick.database.trim().to_string()).filter(|d| !d.is_empty());
        if is_schema_engine(db) {
            let mut schema = side.schema.clone().unwrap_or_default();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Schema").weak().small());
                ui.add(
                    egui::TextEdit::singleline(&mut schema)
                        .hint_text("All schemas")
                        .desired_width(200.0),
                );
            });
            side.schema = Some(schema.trim().to_string()).filter(|s| !s.is_empty());
        } else {
            side.schema = None;
        }
    });
}

fn render_toolbar(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut SchemaCompareTabState,
    a: &mut Actions,
) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(i::ICON_DIFFERENCE.codepoint)
                .size(tokens::TEXT_HEADING + 4.0)
                .color(style::theme_accent(&ctx)),
        );
        ui.label(
            egui::RichText::new(TAB_TITLE)
                .strong()
                .size(tokens::TEXT_HEADING),
        );
    });
    ui.add_space(tokens::SPACE_SM);
    ui.horizontal_top(|ui| {
        let mut source_pick = std::mem::take(&mut st.source_pick);
        let mut target_pick = std::mem::take(&mut st.target_pick);
        render_side(
            t,
            ui,
            "Source (desired shape)",
            format!("schema_compare_src_{tab_id}"),
            &mut source_pick,
            &mut st.source,
        );
        ui.add_space(tokens::SPACE_XL);
        render_side(
            t,
            ui,
            "Target (database to change)",
            format!("schema_compare_dst_{tab_id}"),
            &mut target_pick,
            &mut st.target,
        );
        st.source_pick = source_pick;
        st.target_pick = target_pick;
    });
    ui.add_space(tokens::SPACE_SM);
    ui.horizontal_wrapped(|ui| {
        let running = matches!(st.status, CompareStatus::Running { .. });
        if running {
            if ui
                .add(style::btn_secondary(format!(
                    "{} Stop",
                    i::ICON_STOP.codepoint
                )))
                .clicked()
            {
                a.stop = true;
            }
        } else {
            let ready = st.source.connection_id.is_some()
                && st.target.connection_id.is_some()
                && !st.is_running();
            if ui
                .add_enabled(
                    ready,
                    style::btn_primary_ctx(
                        &ctx,
                        format!("{} Compare", i::ICON_PLAY_ARROW.codepoint),
                    ),
                )
                .clicked()
            {
                a.compare = true;
            }
        }
        ui.add_space(tokens::SPACE_MD);
        let mut changed = false;
        changed |= ui
            .checkbox(&mut st.script_opts.include_drops, "Include drops")
            .on_hover_text("Off: objects that exist only in the target are listed, not dropped")
            .changed();
        changed |= ui
            .checkbox(&mut st.options.ignore_whitespace, "Ignore whitespace")
            .changed();
        changed |= ui
            .checkbox(&mut st.options.ignore_index_names, "Ignore index names")
            .changed();
        changed |= ui
            .checkbox(
                &mut st.options.case_insensitive_names,
                "Case-insensitive names",
            )
            .changed();
        changed |= ui
            .checkbox(&mut st.options.compare_nullability, "Compare nullability")
            .changed();
        ui.menu_button(format!("{} Objects", i::ICON_TUNE.codepoint), |ui| {
            for kind in ObjectKind::ALL {
                let mut on = st.script_opts.kinds.contains(&kind);
                if ui.checkbox(&mut on, kind.label()).changed() {
                    changed = true;
                    if on {
                        st.script_opts.kinds.insert(kind);
                    } else {
                        st.script_opts.kinds.remove(&kind);
                    }
                }
            }
        });
        if changed {
            a.rescript = true;
        }
    });
    ui.add_space(tokens::SPACE_XS);
    match &st.status {
        CompareStatus::Idle => muted_label(ui, "Choose a source and a target, then Compare."),
        CompareStatus::Running { started } => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                muted_label(
                    ui,
                    format!(
                        "Reading both schemas... {}",
                        super::background_tasks::format_duration(started.elapsed())
                    ),
                );
            });
        }
        CompareStatus::Done => {
            let n = st
                .result
                .as_ref()
                .map(|(d, _)| d.changes.len())
                .unwrap_or(0);
            if n == 0 {
                ui.colored_label(style::tone_color(&ctx, Tone::Success), "No differences");
            } else {
                muted_label(ui, format!("{n} differences"));
            }
        }
        CompareStatus::Error(e) => error_label(ui, e),
        CompareStatus::Applying => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new());
                muted_label(ui, "Applying to target...");
            });
        }
        CompareStatus::Applied(report) => {
            let tone = if report.failed.is_some() {
                Tone::Danger
            } else {
                Tone::Success
            };
            ui.colored_label(
                style::tone_color(&ctx, tone),
                format!("{}. Compare again to check the result.", report.summary()),
            );
        }
    }
}

fn render_body(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut SchemaCompareTabState,
    a: &mut Actions,
) {
    let _ = t;
    let ctx = ui.ctx().clone();
    let Some(result) = st.result.take() else {
        ui.add_space(tokens::SPACE_2XL);
        style::empty_state(
            ui,
            i::ICON_DIFFERENCE.codepoint,
            "Compare two databases",
            "Tables, columns, keys, indexes, checks, views, routines and triggers",
        );
        return;
    };
    let (diff, pair) = (&result.0, &result.1);
    let avail = ui.available_height();
    let top_h = (avail * 0.45).max(160.0);
    let rows = change_rows(diff, &st.filter);
    let mut selected = st.selected;
    ui.columns(2, |cols| {
        let left = &mut cols[0];
        style::render_text_field(
            left,
            egui::TextEdit::singleline(&mut st.filter).hint_text("Filter objects"),
            f32::INFINITY,
            None,
        );
        left.add_space(tokens::SPACE_XS);
        egui::ScrollArea::vertical()
            .id_salt(("schema_compare_list", tab_id))
            .max_height(top_h)
            .auto_shrink([false, false])
            .show(left, |ui| {
                if diff.changes.is_empty() {
                    ui.colored_label(style::tone_color(&ctx, Tone::Success), "No differences");
                }
                for kind in ObjectKind::ALL {
                    let in_kind: Vec<usize> = rows
                        .iter()
                        .copied()
                        .filter(|&r| diff.changes[r].key.kind == kind)
                        .collect();
                    if in_kind.is_empty() {
                        continue;
                    }
                    ui.label(
                        egui::RichText::new(format!("{} ({})", kind.label(), in_kind.len()))
                            .strong()
                            .size(tokens::TEXT_SMALL),
                    );
                    for r in in_kind {
                        let c = &diff.changes[r];
                        ui.horizontal(|ui| {
                            style::pill(
                                ui,
                                None,
                                c.kind.label(),
                                style::tone_color(&ctx, change_tone(c.kind)),
                            );
                            if ui
                                .selectable_label(selected == Some(r), c.key.display())
                                .clicked()
                            {
                                selected = Some(r);
                            }
                        });
                    }
                    ui.add_space(tokens::SPACE_XS);
                }
            });

        let right = &mut cols[1];
        egui::ScrollArea::vertical()
            .id_salt(("schema_compare_detail", tab_id))
            .max_height(top_h + 30.0)
            .auto_shrink([false, false])
            .show(right, |ui| {
                match selected.and_then(|i| diff.changes.get(i)) {
                    None => muted_label(ui, "Select a change to see its details."),
                    Some(c) => {
                        ui.label(
                            egui::RichText::new(format!("{} {}", c.kind.label(), c.key.display()))
                                .strong(),
                        );
                        for d in &c.details {
                            muted_label(ui, d.clone());
                        }
                        ui.add_space(tokens::SPACE_SM);
                        match (&c.target, &c.source) {
                            (
                                Some(ObjectSnapshot::Definition(old)),
                                Some(ObjectSnapshot::Definition(new)),
                            ) => {
                                muted_label(ui, "Target (left) and source (right):");
                                let rows = definition_rows(&old.definition, &new.definition);
                                super::git_diff_view::render_diff(
                                    ui,
                                    ("schema_compare_def", tab_id),
                                    &rows,
                                    true,
                                    Some(400),
                                );
                            }
                            (target, source) => {
                                for (label, snap) in [("Target", target), ("Source", source)] {
                                    if let Some(snap) = snap {
                                        ui.label(egui::RichText::new(label).small().weak());
                                        ui.label(
                                            egui::RichText::new(snapshot_text(snap))
                                                .monospace()
                                                .size(tokens::TEXT_SMALL),
                                        );
                                        ui.add_space(tokens::SPACE_XS);
                                    }
                                }
                            }
                        }
                    }
                }
            });
    });
    st.selected = selected;

    ui.add_space(tokens::SPACE_MD);
    ui.separator();
    let script = if st.show_down { &pair.down } else { &pair.up };
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.show_down, false, "Up (forward)");
        ui.selectable_value(&mut st.show_down, true, "Down (rollback)");
        ui.add_space(tokens::SPACE_MD);
        muted_label(ui, format!("{} statements", script.statements.len()));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let has = !script.statements.is_empty() && !st.is_running();
            if ui
                .add_enabled(has, style::btn_danger_ctx(&ctx, "Apply to Target…"))
                .clicked()
            {
                a.apply = true;
            }
            #[cfg(not(target_os = "ios"))]
            if ui
                .add(style::btn_secondary(format!(
                    "{} Save Script…",
                    i::ICON_SAVE.codepoint
                )))
                .clicked()
            {
                a.save = true;
            }
            if ui
                .add(style::btn_secondary(format!(
                    "{} Open in Editor",
                    i::ICON_OPEN_IN_NEW.codepoint
                )))
                .clicked()
            {
                a.open_editor = true;
            }
            if ui
                .add(style::btn_secondary(format!(
                    "{} Copy",
                    i::ICON_CONTENT_COPY.codepoint
                )))
                .clicked()
            {
                a.copy = true;
            }
        });
    });
    for w in &script.warnings {
        ui.colored_label(
            style::tone_color(&ctx, Tone::Warning),
            format!("{} {w}", i::ICON_WARNING.codepoint),
        );
    }
    let text = st
        .rendered
        .as_ref()
        .map(|(up, down)| {
            if st.show_down {
                down.as_str()
            } else {
                up.as_str()
            }
        })
        .unwrap_or("");
    egui::ScrollArea::vertical()
        .id_salt(("schema_compare_script", tab_id, st.show_down))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut view = text;
            ui.add(
                egui::TextEdit::multiline(&mut view)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(f32::INFINITY)
                    .desired_rows(12),
            );
        });
    st.result = Some(result);
}

/// Dialog konfirmasi apply. `Some(true)` = jalankan, `Some(false)` = batal.
fn render_confirm(ctx: &egui::Context, tab_id: usize, c: &ApplyConfirm) -> Option<bool> {
    let salt = format!("schema_compare_apply_{tab_id}");
    let mut result = None;
    let mut close = false;
    style::render_modal_backdrop(ctx, &salt, true);
    let title = if c.down {
        "Run the rollback script?"
    } else {
        "Apply the script to the target?"
    };
    egui::Window::new(title)
        .id(egui::Id::new(("schema_compare_confirm", tab_id)))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(460.0)
        .show(ctx, |ui| {
            style::render_modal_header(ui, title, &mut close);
            let mut typed_ok = !c.preflight.has_drops;
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(format!(
                    "This runs {} statements on {}.",
                    c.preflight.statement_count, c.target_label
                ));
                for (t, reason) in &c.preflight.confirmations {
                    ui.add_space(tokens::SPACE_XS);
                    ui.label(egui::RichText::new(t).strong().size(tokens::TEXT_SMALL));
                    ui.label(egui::RichText::new(reason).size(tokens::TEXT_SMALL));
                }
                for w in &c.warnings {
                    ui.add_space(tokens::SPACE_XS);
                    ui.colored_label(
                        style::tone_color(ui.ctx(), Tone::Warning),
                        format!("{} {w}", i::ICON_WARNING.codepoint),
                    );
                }
                ui.add_space(tokens::SPACE_XS);
                ui.label(egui::RichText::new("This cannot be undone.").small().weak());
                if c.preflight.has_drops {
                    ui.add_space(tokens::SPACE_MD);
                    typed_ok = style::type_to_confirm(ui, &salt, &c.expected_name);
                }
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = format!("Run {} Statements", c.preflight.statement_count);
                if ui
                    .add_enabled(typed_ok, style::btn_danger_ctx(ui.ctx(), label))
                    .clicked()
                {
                    result = Some(true);
                }
                if ui.add(style::btn_secondary("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if result.is_none() && (close || ctx.input(|i| i.key_pressed(egui::Key::Escape))) {
        result = Some(false);
    }
    if result.is_some() {
        style::clear_type_to_confirm(ctx, &salt);
    }
    result
}

/// Nama database tujuan untuk type-to-confirm.
fn target_database_name(t: &Tabular, side: &CompareSide) -> String {
    if let Some(db) = side.database.as_deref().filter(|d| !d.trim().is_empty()) {
        return db.trim().to_string();
    }
    side.connection_id
        .and_then(|id| t.connections.iter().find(|c| c.id == Some(id)))
        .map(|c| {
            if c.database.trim().is_empty() {
                c.name.clone()
            } else {
                c.database.trim().to_string()
            }
        })
        .unwrap_or_default()
}

fn apply_actions(t: &mut Tabular, ctx: &egui::Context, tab_id: usize, a: Actions) {
    if a.stop
        && let Some(st) = state_mut(t, tab_id)
    {
        st.cancel.store(true, Ordering::Relaxed);
    }
    if a.compare {
        start_compare(t, tab_id);
    }
    if a.rescript
        && let Some(st) = state_mut(t, tab_id)
    {
        st.recompute_scripts();
    }
    match a.confirm_apply {
        Some((true, down)) => {
            if let Some(st) = state_mut(t, tab_id) {
                st.confirm = None;
            }
            // Arah skrip dari dialog, bukan pilihan Up/Down saat ini.
            start_apply(t, tab_id, down, true);
        }
        Some((false, _)) => {
            if let Some(st) = state_mut(t, tab_id) {
                st.confirm = None;
            }
        }
        None => {}
    }
    if !(a.copy || a.open_editor || a.save || a.apply) {
        return;
    }
    let script = state_mut(t, tab_id).and_then(|st| {
        let (_, pair) = st.result.as_ref()?;
        let s = if st.show_down { &pair.down } else { &pair.up };
        let text = st
            .rendered
            .as_ref()
            .map(|(u, d)| if st.show_down { d.clone() } else { u.clone() })
            .unwrap_or_default();
        Some((s.clone(), text, st.show_down, st.target.clone()))
    });
    let Some((script, text, down, target)) = script else {
        return;
    };
    if a.copy {
        ctx.copy_text(text.clone());
        t.toasts.info("Script copied to clipboard");
    }
    if a.open_editor {
        let title = if down {
            "Schema Rollback"
        } else {
            "Schema Migration"
        };
        crate::editor::create_new_tab_with_connection_and_database(
            t,
            title.to_string(),
            text.clone(),
            target.connection_id,
            target.database.clone(),
        );
        // Tab editor baru sudah aktif; jangan proses aksi lain untuk tab ini.
        return;
    }
    #[cfg(not(target_os = "ios"))]
    if a.save {
        save_script(t, text.clone(), down);
    }
    if a.apply {
        request_apply(t, tab_id, &script, down, &target);
    }
}

/// Langkah 1 apply: preflight dengan mode Safety koneksi tujuan.
fn request_apply(
    t: &mut Tabular,
    tab_id: usize,
    script: &crate::schema_compare::MigrationScript,
    down: bool,
    target: &CompareSide,
) {
    let Some(conn_id) = target.connection_id else {
        t.toasts.error("Choose a target connection first");
        return;
    };
    let Some(db) = t
        .connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .map(|c| c.connection_type.clone())
    else {
        t.toasts.error("The target connection no longer exists");
        return;
    };
    let mode = t.connection_safety_mode(conn_id);
    let pf = crate::schema_compare::apply::preflight(&db, &script.statements, mode);
    if let Some(reason) = pf.blocked {
        t.toasts.error(reason);
        return;
    }
    if pf.statement_count == 0 {
        t.toasts.info("Nothing to apply");
        return;
    }
    if !pf.needs_confirmation() {
        start_apply(t, tab_id, down, false);
        return;
    }
    let confirm = ApplyConfirm {
        down,
        target_label: side_label(&t.connections, target),
        expected_name: target_database_name(t, target),
        warnings: script.warnings.clone(),
        preflight: pf,
    };
    if let Some(st) = state_mut(t, tab_id) {
        st.confirm = Some(confirm);
    }
}

#[cfg(not(target_os = "ios"))]
fn save_script(t: &mut Tabular, text: String, down: bool) {
    let name = if down {
        "schema-rollback.sql"
    } else {
        "schema-migration.sql"
    };
    let Some(path) = crate::rfd::FileDialog::new()
        .set_title("Save script")
        .set_file_name(name)
        .add_filter("SQL", &["sql"])
        .save_file()
    else {
        return;
    };
    t.spawn_then(
        async move {
            tokio::fs::write(&path, text)
                .await
                .map(|_| path)
                .map_err(|e| e.to_string())
        },
        |t, result| match result {
            Ok(path) => t
                .toasts
                .success(format!("Saved script to {}", path.display())),
            Err(e) => t.toasts.error(format!("Could not save the script: {e}")),
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::enums::DatabaseType;
    use crate::models::structs::ConnectionConfig;
    use crate::schema_compare::ObjectKind;
    use crate::schema_compare::diff::{ChangeKind, ObjectKey, SchemaChange, SchemaDiff};

    fn ch(kind: ObjectKind, table: Option<&str>, name: &str) -> SchemaChange {
        SchemaChange {
            key: ObjectKey {
                kind,
                table: table.map(str::to_string),
                name: name.into(),
            },
            kind: ChangeKind::Create,
            details: Vec::new(),
            source: None,
            target: None,
        }
    }

    #[test]
    fn change_rows_filters_by_name_and_kind() {
        let diff = SchemaDiff {
            source_db: DatabaseType::PostgreSQL,
            target_db: DatabaseType::PostgreSQL,
            changes: vec![
                ch(ObjectKind::Column, Some("t"), "a"),
                ch(ObjectKind::Index, Some("t"), "idx_a"),
                ch(ObjectKind::Index, Some("t"), "other"),
                ch(ObjectKind::View, None, "v_orders"),
            ],
        };
        assert_eq!(change_rows(&diff, ""), vec![0, 1, 2, 3]);
        assert_eq!(change_rows(&diff, "idx"), vec![1]);
        assert_eq!(change_rows(&diff, "IDX"), vec![1]);
        assert_eq!(change_rows(&diff, "index"), vec![1, 2]);
        assert_eq!(change_rows(&diff, "orders"), vec![3]);
    }

    #[test]
    fn compare_side_label_hides_credentials() {
        let conn = ConnectionConfig {
            id: Some(4),
            name: "Shop prod".into(),
            host: "db.internal.example".into(),
            username: "admin".into(),
            password: "s3cret".into(),
            connection_type: DatabaseType::PostgreSQL,
            ..Default::default()
        };
        let side = CompareSide {
            connection_id: Some(4),
            database: Some("shop".into()),
            schema: Some("sales".into()),
        };
        let label = side_label(std::slice::from_ref(&conn), &side);
        assert_eq!(label, "Shop prod / shop / sales");
        for secret in ["db.internal", "admin", "s3cret"] {
            assert!(!label.contains(secret), "{label}");
        }
        assert_eq!(
            side_label(&[conn], &CompareSide::default()),
            "No connection"
        );
    }
}
