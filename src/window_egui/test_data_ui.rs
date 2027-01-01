//! Jendela "Generate Test Data": pilih tabel dan jumlah baris, ganti
//! generator per kolom, pratinjau SQL, lalu jalankan dalam satu transaksi.
//! Semua akses database lewat job latar (`spawn_then_once`); render hanya
//! membaca state. Production dan Read-only ditolak (D2); tidak tersedia
//! untuk agent MCP.

use crate::window_egui::style::WindowFit as _;
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use eframe::egui;

use super::preferences::{Tone, callout};
use crate::connection_safety::SafetyMode;
use crate::models::enums::DatabaseType;
use crate::test_data::run::{self, GenOptions, RunControl, RunError};
use crate::test_data::values::Gen;
use crate::test_data::{MAX_ROWS, TableSchema, meta, plan, sample, table_key};
use crate::window_egui::{Tabular, style};

const PREVIEW_STATEMENTS: usize = 20;
const PREVIEW_CHARS: usize = 2_000;
const JOB_TABLES: &str = "test_data:tables";
const JOB_PREPARE: &str = "test_data:prepare";
const JOB_RUN: &str = "test_data:run";

#[derive(Clone, Debug)]
struct TableChoice {
    name: String,
    include: bool,
    rows: usize,
}

/// Hasil pratinjau yang siap dijalankan.
struct Prepared {
    statements: Arc<Vec<String>>,
    preview: String,
    total_rows: usize,
    tables: usize,
    notes: Vec<String>,
    confirms: Vec<(String, String)>,
}

/// State jendela, disimpan di `Tabular::test_data`. Tidak masuk session.
#[derive(Default)]
pub struct TestDataUi {
    pub open: bool,
    conn_id: Option<i64>,
    database: String,
    label: String,
    db_type: Option<DatabaseType>,
    refused: Option<String>,
    tables: Vec<TableChoice>,
    filter: String,
    seed_text: String,
    schemas: Vec<TableSchema>,
    overrides: HashMap<(String, String), Gen>,
    prepared: Option<Prepared>,
    status: Option<(Tone, String)>,
    control: Option<Arc<RunControl>>,
    confirming: bool,
    /// Naik setiap kali input berubah; hasil job lama diabaikan.
    revision: u64,
}

impl TestDataUi {
    fn invalidate(&mut self) {
        self.prepared = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn seed(&self) -> Option<u64> {
        self.seed_text.trim().parse().ok()
    }

    fn targets(&self) -> Vec<(String, usize)> {
        self.tables
            .iter()
            .filter(|t| t.include && t.rows > 0)
            .map(|t| (t.name.clone(), t.rows))
            .collect()
    }
}

fn new_seed() -> String {
    (rand::random::<u32>() as u64).to_string()
}

/// Buka untuk koneksi + database, opsional dengan satu tabel terpilih.
pub fn open(t: &mut Tabular, conn_id: i64, database: Option<String>, table: Option<String>) {
    let Some(conn) = t.connections.iter().find(|c| c.id == Some(conn_id)) else {
        t.toasts.error("That connection no longer exists");
        return;
    };
    let db_type = conn.connection_type.clone();
    let database = database
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| conn.database.clone());
    let label = if database.is_empty() || matches!(db_type, DatabaseType::SQLite) {
        conn.name.clone()
    } else {
        format!("{} / {database}", conn.name)
    };
    let supported = matches!(
        db_type,
        DatabaseType::MySQL | DatabaseType::PostgreSQL | DatabaseType::MsSQL | DatabaseType::SQLite
    );
    // Environment dihitung dari koneksi itu sendiri, bukan dari tab yang
    // sedang aktif (Review Focus 4).
    let env = t.connection_environment_by_id(conn_id);
    let mode = t.connection_safety_mode(conn_id);
    let refused = if supported {
        run::refusal(env, mode)
    } else {
        Some(
            "Test data can be generated for MySQL, PostgreSQL, SQL Server and SQLite tables".into(),
        )
    };
    let tables = table
        .map(|name| {
            vec![TableChoice {
                name,
                include: true,
                rows: 100,
            }]
        })
        .unwrap_or_default();
    let revision = t.test_data.revision.wrapping_add(1);
    t.test_data = TestDataUi {
        open: true,
        conn_id: Some(conn_id),
        database,
        label,
        db_type: Some(db_type),
        refused,
        tables,
        seed_text: new_seed(),
        revision,
        ..Default::default()
    };
    if t.test_data.refused.is_none() {
        load_tables(t);
    }
}

fn load_tables(t: &mut Tabular) {
    let (Some(conn_id), database) = (t.test_data.conn_id, t.test_data.database.clone()) else {
        return;
    };
    let Some(ep) = t.transfer_endpoint(conn_id, &database) else {
        t.test_data.status = Some((Tone::Danger, "That connection no longer exists".into()));
        return;
    };
    let started = t.spawn_then_once(
        JOB_TABLES.into(),
        async move {
            let ep = ep.connect().await?;
            crate::data_transfer::catalog::list_tables(&ep).await
        },
        move |t, result: Result<Vec<String>, String>| {
            if t.test_data.conn_id != Some(conn_id) {
                return;
            }
            match result {
                Ok(names) => {
                    let st = &mut t.test_data;
                    for name in names {
                        if !st
                            .tables
                            .iter()
                            .any(|c| crate::test_data::same_table(&c.name, &name))
                        {
                            st.tables.push(TableChoice {
                                name,
                                include: false,
                                rows: 100,
                            });
                        }
                    }
                }
                Err(e) => {
                    t.test_data.status =
                        Some((Tone::Danger, format!("Could not list the tables: {e}")));
                }
            }
        },
    );
    if !started {
        log::debug!("[TEST DATA] table list already loading");
    }
}

struct PrepareOutput {
    schemas: Vec<TableSchema>,
    statements: Vec<String>,
    total_rows: usize,
    tables: usize,
    notes: Vec<String>,
    confirms: Vec<(String, String)>,
}

fn start_prepare(t: &mut Tabular) {
    let st = &t.test_data;
    let (Some(conn_id), Some(db)) = (st.conn_id, st.db_type.clone()) else {
        return;
    };
    let Some(seed) = st.seed() else {
        t.test_data.status = Some((Tone::Warning, "The seed must be a whole number".into()));
        return;
    };
    let targets = st.targets();
    if targets.is_empty() {
        t.test_data.status = Some((
            Tone::Warning,
            "Tick at least one table and give it a row count".into(),
        ));
        return;
    }
    let opts = GenOptions {
        seed,
        overrides: st.overrides.clone(),
    };
    let revision = st.revision;
    let database = st.database.clone();
    let mode = t.connection_safety_mode(conn_id);
    let Some(ep) = t.transfer_endpoint(conn_id, &database) else {
        return;
    };
    t.test_data.status = Some((Tone::Info, "Reading the table structure…".into()));
    let started = t.spawn_then_once(
        JOB_PREPARE.into(),
        async move {
            let ep = ep.connect().await?;
            let names: Vec<String> = targets.iter().map(|(n, _)| n.clone()).collect();
            let schemas = meta::fetch_schemas(&ep, &names).await?;
            let plan = plan::build_plan(&schemas, &targets).map_err(|e| e.to_string())?;
            let needs = run::needs(&db, &plan, &schemas, &opts);
            let samples = sample::sample(&ep, &needs.seq_columns, &needs.parents).await?;
            // Generate bisa ratusan ribu baris: di thread blocking, bukan worker async.
            let work_db = db.clone();
            let work_schemas = schemas.clone();
            let (generated, statements) = tokio::task::spawn_blocking(move || {
                let generated = run::generate(&work_db, &plan, &work_schemas, &samples, &opts)?;
                let statements = run::statements(&generated);
                Ok::<_, String>((generated, statements))
            })
            .await
            .map_err(|e| format!("Generating rows stopped: {e}"))??;
            let confirms = run::preflight(&db, &statements, mode)?;
            Ok(PrepareOutput {
                schemas,
                total_rows: generated.total_rows(),
                tables: generated.tables.len(),
                notes: generated.notes,
                statements,
                confirms,
            })
        },
        move |t, result: Result<PrepareOutput, String>| {
            let st = &mut t.test_data;
            if st.revision != revision || st.conn_id != Some(conn_id) {
                return;
            }
            match result {
                Ok(out) => {
                    let mut preview = String::new();
                    for s in out.statements.iter().take(PREVIEW_STATEMENTS) {
                        if s.chars().count() > PREVIEW_CHARS {
                            preview.extend(s.chars().take(PREVIEW_CHARS));
                            preview.push_str(" …");
                        } else {
                            preview.push_str(s);
                        }
                        preview.push_str(";\n\n");
                    }
                    if out.statements.len() > PREVIEW_STATEMENTS {
                        preview.push_str(&format!(
                            "-- {} more statements\n",
                            out.statements.len() - PREVIEW_STATEMENTS
                        ));
                    }
                    st.schemas = out.schemas;
                    st.status = Some((
                        Tone::Info,
                        format!(
                            "Ready: {} rows in {} tables, {} statements in one transaction",
                            out.total_rows,
                            out.tables,
                            out.statements.len()
                        ),
                    ));
                    st.prepared = Some(Prepared {
                        statements: Arc::new(out.statements),
                        preview,
                        total_rows: out.total_rows,
                        tables: out.tables,
                        notes: out.notes,
                        confirms: out.confirms,
                    });
                }
                Err(e) => st.status = Some((Tone::Danger, e)),
            }
        },
    );
    if !started {
        t.toasts.info("The preview is still being prepared");
    }
}

fn start_run(t: &mut Tabular, confirmed: bool) {
    let st = &t.test_data;
    let (Some(conn_id), Some(prepared)) = (st.conn_id, st.prepared.as_ref()) else {
        return;
    };
    let statements = prepared.statements.as_ref().clone();
    let (rows, tables) = (prepared.total_rows, prepared.tables);
    let database = st.database.clone();
    // Diperiksa ulang dengan nilai terbaru: user bisa mengubah environment
    // atau Safety mode setelah pratinjau.
    let env = t.connection_environment_by_id(conn_id);
    let mode: SafetyMode = t.connection_safety_mode(conn_id);
    if let Some(reason) = run::refusal(env, mode) {
        t.test_data.refused = Some(reason);
        return;
    }
    let Some(ep) = t.transfer_endpoint(conn_id, &database) else {
        return;
    };
    let control = Arc::new(RunControl::default());
    t.test_data.control = Some(control.clone());
    t.test_data.status = Some((Tone::Info, "Writing rows…".into()));
    let started = t.spawn_then_once(
        JOB_RUN.into(),
        async move {
            let ep = ep.connect().await.map_err(RunError::Failed)?;
            run::execute(&ep, statements, env, mode, confirmed, control).await
        },
        move |t, result: Result<usize, RunError>| {
            let st = &mut t.test_data;
            st.control = None;
            match result {
                Ok(_) => {
                    let msg = format!("Inserted {rows} rows into {tables} tables");
                    t.toasts.success(msg.clone());
                    let st = &mut t.test_data;
                    st.status = Some((Tone::Success, msg));
                    // Seed baru agar run berikutnya tidak bertabrakan dengan nilai unik ini.
                    st.seed_text = new_seed();
                    st.invalidate();
                }
                Err(RunError::NeedsConfirmation(confirms)) => {
                    if let Some(p) = st.prepared.as_mut() {
                        p.confirms = confirms;
                    }
                    st.confirming = true;
                }
                Err(e @ RunError::Cancelled) => st.status = Some((Tone::Info, e.to_string())),
                Err(e) => {
                    let mut msg = e.to_string();
                    if msg.to_lowercase().contains("unique")
                        || msg.to_lowercase().contains("duplicate")
                    {
                        msg.push_str(". Try another seed");
                    }
                    t.toasts.error(msg.clone());
                    t.test_data.status = Some((Tone::Danger, msg));
                }
            }
        },
    );
    if !started {
        t.toasts.info("Test data is already being written");
    }
}

enum Act {
    Preview,
    Run,
    Cancel,
    Reload,
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    if !t.test_data.open {
        return;
    }
    let preparing = t.ui_task_running(JOB_PREPARE);
    let running = t.ui_task_running(JOB_RUN);
    let loading = t.ui_task_running(JOB_TABLES);
    if running || preparing {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let mut open = true;
    let mut act: Option<Act> = None;
    let st = &mut t.test_data;
    let db = st.db_type.clone().unwrap_or(DatabaseType::SQLite);
    egui::Window::new("Generate Test Data")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("test_data_window"))
        .collapsible(false)
        .resizable(true)
        .default_width(640.0)
        .default_height(560.0)
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "Generate Test Data",
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            ui.label(egui::RichText::new(&st.label).strong());
            ui.add_space(style::tokens::SPACE_SM);
            if let Some(reason) = &st.refused {
                callout(ui, Tone::Danger, |ui| {
                    ui.label(reason);
                });
                return;
            }
            let busy = preparing || running;

            // Tabel dan jumlah baris.
            ui.horizontal(|ui| {
                ui.label("Tables");
                ui.add(
                    egui::TextEdit::singleline(&mut st.filter)
                        .hint_text("Filter")
                        .desired_width(180.0),
                );
                if loading {
                    ui.spinner();
                } else if ui
                    .button(format!(
                        "{} Reload",
                        egui_icons::icons::ICON_REFRESH.codepoint
                    ))
                    .clicked()
                {
                    act = Some(Act::Reload);
                }
            });
            let filter = st.filter.to_lowercase();
            let mut changed = false;
            egui::ScrollArea::vertical()
                .id_salt("test_data_tables")
                .max_height(170.0)
                .show(ui, |ui| {
                    egui::Grid::new("test_data_tables_grid")
                        .num_columns(2)
                        .spacing([style::tokens::SPACE_MD, style::tokens::SPACE_XS])
                        .show(ui, |ui| {
                            for c in st.tables.iter_mut().filter(|c| {
                                filter.is_empty() || c.name.to_lowercase().contains(&filter)
                            }) {
                                changed |= ui
                                    .add_enabled(
                                        !busy,
                                        egui::Checkbox::new(&mut c.include, c.name.as_str()),
                                    )
                                    .changed();
                                changed |= ui
                                    .add_enabled(
                                        !busy && c.include,
                                        egui::DragValue::new(&mut c.rows)
                                            .range(0..=MAX_ROWS)
                                            .suffix(" rows"),
                                    )
                                    .changed();
                                ui.end_row();
                            }
                        });
                });
            ui.horizontal(|ui| {
                ui.label("Seed");
                changed |= ui
                    .add_enabled(
                        !busy,
                        egui::TextEdit::singleline(&mut st.seed_text).desired_width(120.0),
                    )
                    .on_hover_text("The same seed and the same data give the same rows")
                    .changed();
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(format!(
                            "{} New Seed",
                            egui_icons::icons::ICON_SHUFFLE.codepoint
                        )),
                    )
                    .clicked()
                {
                    st.seed_text = new_seed();
                    changed = true;
                }
            });

            // Override generator per kolom (setelah struktur terbaca).
            let included: Vec<String> = st
                .tables
                .iter()
                .filter(|c| c.include && c.rows > 0)
                .map(|c| c.name.clone())
                .collect();
            let shown: Vec<&TableSchema> = st
                .schemas
                .iter()
                .filter(|s| {
                    included
                        .iter()
                        .any(|n| crate::test_data::same_table(n, &s.name))
                })
                .collect();
            if !shown.is_empty() {
                ui.add_space(style::tokens::SPACE_SM);
                egui::CollapsingHeader::new("Column generators")
                    .id_salt("test_data_columns")
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("test_data_columns_scroll")
                            .max_height(180.0)
                            .show(ui, |ui| {
                                for schema in shown {
                                    ui.label(egui::RichText::new(&schema.name).strong());
                                    let fk_cols: Vec<String> = schema
                                        .fks
                                        .iter()
                                        .flat_map(|f| f.columns.iter().map(|c| c.to_lowercase()))
                                        .collect();
                                    egui::Grid::new(("test_data_cols", schema.name.as_str()))
                                        .num_columns(2)
                                        .spacing([style::tokens::SPACE_MD, style::tokens::SPACE_XS])
                                        .show(ui, |ui| {
                                            for col in
                                                schema.columns.iter().filter(|c| !c.generated)
                                            {
                                                ui.label(format!(
                                                    "{}  {}",
                                                    col.name, col.data_type
                                                ));
                                                if fk_cols.contains(&col.name.to_lowercase()) {
                                                    ui.weak("From the referenced table");
                                                    ui.end_row();
                                                    continue;
                                                }
                                                let key = (
                                                    table_key(&schema.name),
                                                    col.name.to_lowercase(),
                                                );
                                                let current =
                                                    st.overrides.get(&key).cloned().unwrap_or_else(
                                                        || {
                                                            crate::test_data::values::generator_for(
                                                                col, &db,
                                                            )
                                                        },
                                                    );
                                                let mut picked = current.clone();
                                                egui::ComboBox::from_id_salt((
                                                    "test_data_gen",
                                                    key.0.as_str(),
                                                    key.1.as_str(),
                                                ))
                                                .selected_text(current.label())
                                                .width(220.0)
                                                .show_ui(ui, |ui| {
                                                    for g in Gen::choices_for(col, &db) {
                                                        let label = g.label();
                                                        ui.selectable_value(&mut picked, g, label);
                                                    }
                                                });
                                                if picked != current {
                                                    st.overrides.insert(key, picked);
                                                    changed = true;
                                                }
                                                ui.end_row();
                                            }
                                        });
                                    ui.add_space(style::tokens::SPACE_XS);
                                }
                            });
                    });
            }
            if changed {
                st.invalidate();
            }

            ui.add_space(style::tokens::SPACE_SM);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(format!(
                            "{} Preview SQL",
                            egui_icons::icons::ICON_VISIBILITY.codepoint
                        )),
                    )
                    .clicked()
                {
                    act = Some(Act::Preview);
                }
                let can_run = !busy && st.prepared.is_some();
                if ui
                    .add_enabled(
                        can_run,
                        egui::Button::new(format!(
                            "{} Insert Rows",
                            egui_icons::icons::ICON_PLAY_ARROW.codepoint
                        )),
                    )
                    .on_disabled_hover_text("Preview the SQL first")
                    .clicked()
                {
                    act = Some(Act::Run);
                }
                if preparing {
                    ui.spinner();
                }
                if running {
                    if let Some(c) = &st.control {
                        let done = c.done.load(Ordering::Relaxed);
                        let total = c.total.load(Ordering::Relaxed).max(1);
                        ui.add(
                            egui::ProgressBar::new(done as f32 / total as f32)
                                .desired_width(160.0)
                                .text(format!("{done} / {total}")),
                        );
                    }
                    if ui
                        .button(format!("{} Cancel", egui_icons::icons::ICON_STOP.codepoint))
                        .on_hover_text("Roll back: nothing is written")
                        .clicked()
                    {
                        act = Some(Act::Cancel);
                    }
                }
            });

            if let Some((tone, msg)) = &st.status {
                ui.add_space(style::tokens::SPACE_XS);
                callout(ui, *tone, |ui| {
                    ui.label(msg);
                });
            }
            if let Some(p) = &st.prepared {
                for note in &p.notes {
                    callout(ui, Tone::Warning, |ui| {
                        ui.label(note);
                    });
                }
                ui.add_space(style::tokens::SPACE_XS);
                ui.label(egui::RichText::new("SQL preview").small().weak());
                egui::ScrollArea::vertical()
                    .id_salt("test_data_preview")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let mut text = p.preview.as_str();
                        ui.add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .desired_width(f32::INFINITY),
                        );
                    });
            }
        });
    if !open {
        if let Some(c) = &t.test_data.control {
            // Menutup jendela tidak membatalkan run; status tetap terlihat saat dibuka lagi.
            log::info!(
                "[TEST DATA] window closed while writing ({} statements handed over)",
                c.done.load(Ordering::Relaxed)
            );
        }
        t.test_data.open = false;
    }

    if t.test_data.confirming {
        let reasons = t
            .test_data
            .prepared
            .as_ref()
            .map(|p| {
                p.confirms
                    .iter()
                    .map(|(title, reason)| format!("{title}: {reason}"))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        let body = format!(
            "{}\n\nAll rows are written in one transaction; if any statement fails nothing is kept.",
            reasons
        );
        match style::confirm_dialog(
            ctx,
            "test_data_confirm",
            "Insert test data?",
            &body,
            "Insert Rows",
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Confirmed => {
                t.test_data.confirming = false;
                start_run(t, true);
            }
            style::ConfirmChoice::Cancelled => t.test_data.confirming = false,
        }
    }

    match act {
        Some(Act::Preview) => start_prepare(t),
        Some(Act::Run) => {
            let needs_confirm = t
                .test_data
                .prepared
                .as_ref()
                .is_some_and(|p| !p.confirms.is_empty());
            if needs_confirm {
                t.test_data.confirming = true;
            } else {
                start_run(t, false);
            }
        }
        Some(Act::Cancel) => {
            if let Some(c) = &t.test_data.control {
                c.cancel.store(true, Ordering::Relaxed);
            }
        }
        Some(Act::Reload) => load_tables(t),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_skip_unticked_and_zero_rows() {
        let st = TestDataUi {
            tables: vec![
                TableChoice {
                    name: "a".into(),
                    include: true,
                    rows: 5,
                },
                TableChoice {
                    name: "b".into(),
                    include: false,
                    rows: 5,
                },
                TableChoice {
                    name: "c".into(),
                    include: true,
                    rows: 0,
                },
            ],
            seed_text: " 42 ".into(),
            ..Default::default()
        };
        assert_eq!(st.targets(), vec![("a".to_string(), 5)]);
        assert_eq!(st.seed(), Some(42));
    }

    #[test]
    fn changing_inputs_drops_the_prepared_script() {
        let mut st = TestDataUi {
            prepared: Some(Prepared {
                statements: Arc::new(vec!["INSERT".into()]),
                preview: String::new(),
                total_rows: 1,
                tables: 1,
                notes: vec![],
                confirms: vec![],
            }),
            ..Default::default()
        };
        let before = st.revision;
        st.invalidate();
        assert!(st.prepared.is_none());
        assert_ne!(st.revision, before);
    }
}
