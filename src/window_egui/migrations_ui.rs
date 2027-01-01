//! Tab Migrations: status migrasi project per koneksi, terapkan migrasi
//! tertunda, rollback, terima checksum baru, dan tandai migrasi gagal selesai.
//! Semua akses database dan file lewat `spawn_then`; hasil diterapkan ke tab
//! lewat id tab. Logika ada di `crate::migrations` (headless).

use crate::window_egui::style::WindowFit as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use egui_icons::icons as i;

use super::Tabular;
use super::style::{self, ConfirmChoice, Tone, tokens};
use crate::connection_env::Environment;
use crate::migrations::run::{self, Direction, RunPlan, RunReport};
use crate::migrations::{self, MigrationState, StatusReport};

/// State tab Migrations (disimpan di `QueryTab::migrations_state`).
#[derive(Clone, Debug)]
pub struct MigrationsTabState {
    pub project_id: String,
    pub connection_id: Option<i64>,
    pub database: Option<String>,
    /// Isi kolom Database yang sedang diketik; disimpan ke `database` saat
    /// kolom kehilangan fokus atau Enter.
    pub database_edit: String,
    pub report: Option<StatusReport>,
    pub loading: bool,
    pub running: bool,
    pub last_run: Option<RunReport>,
    pub error: Option<String>,
    /// File migrasi dari muat ulang terakhir (untuk tombol Open up/down).
    pub files: Vec<migrations::MigrationFile>,
    /// Folder migrasi project (dihitung saat tab dibuka, tanpa I/O).
    pub dir: PathBuf,
    /// Dialog yang sedang terbuka.
    dialog: Option<Dialog>,
    /// Nomor muat ulang; hasil yang lebih lama diabaikan.
    load_id: u64,
    cancel: Arc<AtomicBool>,
}

/// Dialog konfirmasi tab.
#[derive(Clone, Debug)]
enum Dialog {
    Run(Box<RunConfirm>),
    AcceptChecksum { version: u64 },
    Resolve { version: u64, applied: bool },
    NewMigration { name: String },
}

/// Snapshot rencana untuk dialog konfirmasi: koneksi dan rencana saat
/// dialog dibuka, bukan state tab sekarang.
#[derive(Clone, Debug)]
struct RunConfirm {
    plan: RunPlan,
    connection_id: i64,
    database: Option<String>,
    target_label: String,
    /// Production: pengguna harus mengetik nama ini.
    expected_name: Option<String>,
}

impl MigrationsTabState {
    pub fn new(
        project_id: String,
        dir: PathBuf,
        connection_id: Option<i64>,
        database: Option<String>,
    ) -> Self {
        let database = database.filter(|d| !d.trim().is_empty());
        Self {
            project_id,
            connection_id,
            database_edit: database.clone().unwrap_or_default(),
            database,
            report: None,
            loading: false,
            running: false,
            last_run: None,
            error: None,
            files: Vec::new(),
            dir,
            dialog: None,
            load_id: 0,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }

    fn busy(&self) -> bool {
        self.loading || self.running
    }

    /// Simpan isi kolom Database ke `database`; `true` bila berubah.
    pub(crate) fn commit_database_edit(&mut self) -> bool {
        let new = Some(self.database_edit.trim().to_string()).filter(|d| !d.is_empty());
        if new == self.database {
            return false;
        }
        self.database = new;
        true
    }
}

/// Label dan nada badge status satu migrasi.
fn state_badge(state: &MigrationState) -> (&'static str, Tone) {
    match state {
        MigrationState::Pending => ("Pending", Tone::Info),
        MigrationState::Applied { .. } => ("Applied", Tone::Success),
        MigrationState::Dirty => ("Failed (partially applied)", Tone::Danger),
        MigrationState::ChecksumMismatch { .. } => ("Changed after apply", Tone::Danger),
        MigrationState::MissingFile { .. } => ("Missing file", Tone::Warning),
    }
}

fn applied_at(state: &MigrationState) -> &str {
    match state {
        MigrationState::Applied { at }
        | MigrationState::ChecksumMismatch { at }
        | MigrationState::MissingFile { at } => at,
        _ => "",
    }
}

// ─── Membuka tab ────────────────────────────────────────────────────────────

fn state_mut(t: &mut Tabular, tab_id: usize) -> Option<&mut MigrationsTabState> {
    t.query_tabs
        .iter_mut()
        .find(|q| q.id == tab_id)
        .and_then(|q| q.migrations_state.as_mut())
}

/// Koneksi SQL milik project, urut nama: `(id, nama)`.
fn project_connections(t: &Tabular, project_id: &str) -> Vec<(i64, String)> {
    let Some(p) = t.projects.list.iter().find(|p| p.id == project_id) else {
        return Vec::new();
    };
    p.member_connections(&t.connections)
        .into_iter()
        .filter(|c| crate::data_transfer::catalog::supports_sql(&c.connection_type))
        .filter_map(|c| c.id.map(|id| (id, c.name.clone())))
        .collect()
}

/// Buka tab Migrations untuk project aktif.
pub(crate) fn open_migrations_tab(t: &mut Tabular) {
    super::project_ui::ensure_loaded(t);
    let Some(p) = super::project_ui::current_project(t).cloned() else {
        t.toasts
            .error("Choose a project first: migrations belong to a project.".to_string());
        return;
    };
    // Koneksi tab aktif bila milik project, selain itu koneksi pertama project.
    let conns = project_connections(t, &p.id);
    let active = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.connection_id.map(|id| (id, tab.database_name.clone())))
        .filter(|(id, _)| conns.iter().any(|(c, _)| c == id));
    let (conn, database) = match active {
        Some((id, db)) => (Some(id), db),
        None => (conns.first().map(|(id, _)| *id), None),
    };
    open_for(t, &p.id, conn, database, true);
}

/// Buka (atau aktifkan) tab Migrations project `project_id`. `false` bila
/// project tidak ada. `autoload = false` (pemulihan sesi): status hanya
/// dimuat bila koneksinya sudah terbuka, agar startup tidak menyambung ke
/// database; selain itu pengguna menekan Refresh.
pub(crate) fn open_for(
    t: &mut Tabular,
    project_id: &str,
    connection_id: Option<i64>,
    database: Option<String>,
    autoload: bool,
) -> bool {
    super::project_ui::ensure_loaded(t);
    let Some(p) = t.projects.list.iter().find(|p| p.id == project_id).cloned() else {
        return false;
    };
    if let Some(idx) = t.query_tabs.iter().position(|tab| {
        tab.migrations_state
            .as_ref()
            .is_some_and(|s| s.project_id == project_id)
    }) {
        crate::editor::switch_to_tab(t, idx);
        return true;
    }
    // Koneksi yang sudah dihapus atau bukan milik project dikosongkan.
    let connection_id =
        connection_id.filter(|id| project_connections(t, &p.id).iter().any(|(c, _)| c == id));
    let dir =
        migrations::migrations_root(&crate::directory::get_query_dir(), Some(&p.query_folder));
    crate::editor::create_new_tab(t, format!("Migrations: {}", p.name), String::new());
    let tab_id = t.query_tabs.get(t.active_tab_index).map(|tab| tab.id);
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.migrations_state = Some(MigrationsTabState::new(
            p.id.clone(),
            dir,
            connection_id,
            database,
        ));
    }
    let has_pool = connection_id.is_some_and(|id| t.connection_pools.contains_key(&id));
    if let Some(tab_id) = tab_id
        && (autoload || has_pool)
    {
        refresh(t, tab_id);
    }
    true
}

/// Database yang dikirim ke endpoint: pilihan tab, atau database bawaan
/// koneksi (lihat [`run::effective_database`]).
fn endpoint_database(t: &Tabular, conn_id: i64, chosen: Option<&str>) -> String {
    let default = t
        .connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .map(|c| c.database.clone())
        .unwrap_or_default();
    run::effective_database(chosen, &default).unwrap_or_default()
}

// ─── Job latar ──────────────────────────────────────────────────────────────

fn endpoint_for(
    t: &Tabular,
    st: &MigrationsTabState,
) -> Option<(i64, crate::data_transfer::catalog::Endpoint)> {
    let id = st.connection_id?;
    let database = endpoint_database(t, id, st.database.as_deref());
    let ep = t.transfer_endpoint(id, &database)?;
    Some((id, ep))
}

/// Muat ulang status tab `tab_id` dari folder dan database.
pub(crate) fn refresh(t: &mut Tabular, tab_id: usize) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let dir = st.dir.clone();
    let snapshot = st.clone();
    let Some((_, ep)) = endpoint_for(t, &snapshot) else {
        if let Some(st) = state_mut(t, tab_id) {
            st.report = None;
            st.error = Some("Choose a connection of this project".into());
        }
        return;
    };
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    st.load_id += 1;
    let load_id = st.load_id;
    st.loading = true;
    st.error = None;
    t.spawn_then(
        async move {
            let list_dir = dir.clone();
            let files = tokio::task::spawn_blocking(move || {
                migrations::files::list(&list_dir).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            let ep = ep.connect().await?;
            Ok((run::load_status(&ep, &dir).await?, files))
        },
        move |t, result: Result<(StatusReport, Vec<migrations::MigrationFile>), String>| {
            let Some(st) = state_mut(t, tab_id) else {
                return;
            };
            if st.load_id != load_id {
                return;
            }
            st.loading = false;
            match result {
                Ok((report, files)) => {
                    st.report = Some(report);
                    st.files = files;
                    st.error = None;
                }
                Err(e) => {
                    log::warn!("[MIGRATIONS] status failed: {e}");
                    st.report = None;
                    st.error = Some(e);
                }
            }
        },
    );
}

/// Siapkan rencana lalu buka dialog konfirmasi.
fn start_plan(t: &mut Tabular, tab_id: usize, direction: Direction, target: Option<u64>) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let snapshot = st.clone();
    let Some((conn_id, ep)) = endpoint_for(t, &snapshot) else {
        t.toasts.error("Choose a connection of this project");
        return;
    };
    let mode = t.connection_safety_mode(conn_id);
    let production = t.connection_environment_by_id(conn_id) == Some(Environment::Production);
    let target_label = ep.label();
    let expected_name = production.then(|| {
        snapshot
            .database
            .clone()
            .filter(|d| !d.trim().is_empty())
            .or_else(|| Some(ep.conn.database.clone()).filter(|d| !d.trim().is_empty()))
            .unwrap_or_else(|| ep.conn.name.clone())
    });
    let dir = snapshot.dir.clone();
    let database = snapshot.database.clone();
    if let Some(st) = state_mut(t, tab_id) {
        st.loading = true;
    }
    t.spawn_then(
        async move {
            let ep = ep.connect().await?;
            match direction {
                Direction::Up => run::plan_up(&ep, &dir, target, mode).await,
                Direction::Down => run::plan_down(&ep, &dir, 1, mode).await,
            }
        },
        move |t, result: Result<RunPlan, String>| {
            if let Some(st) = state_mut(t, tab_id) {
                st.loading = false;
            }
            match result {
                Ok(plan) if plan.versions.is_empty() => {
                    t.toasts.info("Nothing to do: no migration matches");
                }
                Ok(plan) => {
                    if let Some(reason) = &plan.preflight.blocked {
                        t.toasts.error(format!("Migrations: {reason}"));
                        return;
                    }
                    if let Some(st) = state_mut(t, tab_id) {
                        st.dialog = Some(Dialog::Run(Box::new(RunConfirm {
                            plan,
                            connection_id: conn_id,
                            database,
                            target_label,
                            expected_name,
                        })));
                    }
                }
                Err(e) => t.toasts.error(format!("Migrations: {e}")),
            }
        },
    );
}

/// Jalankan rencana dari dialog konfirmasi. `execute` menilai ulang status
/// dan mode Safety, jadi Read-only tetap ditolak.
fn start_run(t: &mut Tabular, tab_id: usize, c: RunConfirm) {
    let database = endpoint_database(t, c.connection_id, c.database.as_deref());
    let Some(ep) = t.transfer_endpoint(c.connection_id, &database) else {
        t.toasts.error("The connection no longer exists");
        return;
    };
    let mode = t.connection_safety_mode(c.connection_id);
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let dir = st.dir.clone();
    st.cancel = Arc::new(AtomicBool::new(false));
    let cancel = st.cancel.clone();
    st.running = true;
    let plan = c.plan;
    let direction = plan.direction;
    t.spawn_then(
        async move {
            let ep = ep.connect().await?;
            run::execute(&ep, &dir, &plan, mode, true, &cancel).await
        },
        move |t, result: Result<RunReport, String>| {
            match &result {
                Ok(r) if r.failed.is_none() => t.toasts.success(r.summary(direction)),
                Ok(r) => {
                    log::warn!("[MIGRATIONS] run failed: {}", r.summary(direction));
                    t.toasts.error(r.summary(direction));
                }
                Err(e) => {
                    log::warn!("[MIGRATIONS] run refused: {e}");
                    t.toasts.error(format!("Migrations: {e}"));
                }
            }
            if let Some(st) = state_mut(t, tab_id) {
                st.running = false;
                st.last_run = result.ok();
            }
            refresh(t, tab_id);
        },
    );
}

/// Terima checksum baru atau tandai migrasi gagal selesai.
fn start_fix(t: &mut Tabular, tab_id: usize, dialog: Dialog) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let snapshot = st.clone();
    let Some((conn_id, ep)) = endpoint_for(t, &snapshot) else {
        t.toasts.error("Choose a connection of this project");
        return;
    };
    let mode = t.connection_safety_mode(conn_id);
    let dir = snapshot.dir.clone();
    if let Some(st) = state_mut(t, tab_id) {
        st.running = true;
    }
    t.spawn_then(
        async move {
            let ep = ep.connect().await?;
            match dialog {
                Dialog::AcceptChecksum { version } => {
                    run::accept_checksum(&ep, &dir, version, mode).await
                }
                Dialog::Resolve { version, applied } => {
                    run::mark_resolved(&ep, version, applied, mode).await
                }
                _ => Ok(()),
            }
        },
        move |t, result: Result<(), String>| {
            match result {
                Ok(()) => t.toasts.success("Migration history updated"),
                Err(e) => t.toasts.error(format!("Migrations: {e}")),
            }
            if let Some(st) = state_mut(t, tab_id) {
                st.running = false;
            }
            refresh(t, tab_id);
        },
    );
}

/// Tulis pasangan file kosong lalu buka file up di File Viewer.
fn start_new_migration(t: &mut Tabular, tab_id: usize, name: String) {
    let Some(st) = state_mut(t, tab_id) else {
        return;
    };
    let dir = st.dir.clone();
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                migrations::files::write_new(
                    &dir,
                    &name,
                    "-- Write the forward migration here.\n",
                    "-- Write the rollback for the up file here.\n",
                )
                .map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())?
        },
        move |t, result: Result<migrations::MigrationFile, String>| match result {
            Ok(f) => {
                t.toasts
                    .success(format!("Created migration {:06} {}", f.version, f.name));
                super::file_viewer_ui::open_path(t, &f.up);
                refresh(t, tab_id);
            }
            Err(e) => t
                .toasts
                .error(format!("Could not create the migration: {e}")),
        },
    );
}

fn open_folder(t: &mut Tabular, dir: &Path) {
    let result = std::fs::create_dir_all(dir)
        .map_err(|e| e.to_string())
        .and_then(|_| crate::url_opener::open_folder(dir));
    if let Err(e) = result {
        t.toasts
            .error(format!("Could not open {}: {e}", dir.display()));
    }
}

// ─── Render ─────────────────────────────────────────────────────────────────

/// Aksi dari render yang butuh `&mut Tabular`.
#[derive(Default)]
struct Actions {
    refresh: bool,
    new_migration: bool,
    open_folder: bool,
    apply: Option<Option<u64>>,
    rollback: bool,
    stop: bool,
    open_file: Option<PathBuf>,
    accept: Option<u64>,
    resolve: Option<(u64, bool)>,
    /// Jawaban dialog: `Some(true)` = jalankan.
    dialog_answer: Option<bool>,
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    render_tab(t, ui, t.active_tab_index);
}

/// Render tab pada index `idx` (panel utama atau panel kanan split view).
pub fn render_tab(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let Some(tab) = t.query_tabs.get_mut(idx) else {
        return;
    };
    let tab_id = tab.id;
    let Some(mut st) = tab.migrations_state.take() else {
        return;
    };
    let ctx = ui.ctx().clone();
    let mut a = Actions::default();
    let conns = project_connections(t, &st.project_id);
    let prev_conn = st.connection_id;
    let prev_db = st.database.clone();

    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(
            tokens::SPACE_XL as i8,
            tokens::SPACE_MD as i8,
        ))
        .show(ui, |ui| render_header(ui, &mut st, &conns, &mut a));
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
        .show(ui, |ui| render_body(ui, tab_id, &st, &mut a));

    if let Some(dialog) = st.dialog.clone() {
        let (answer, updated) = render_dialog(&ctx, tab_id, dialog);
        st.dialog = updated;
        a.dialog_answer = answer;
    }
    if st.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let changed = st.connection_id != prev_conn || st.database != prev_db;

    if let Some(tab) = t.query_tabs.iter_mut().find(|q| q.id == tab_id) {
        if tab.migrations_state.is_none() {
            tab.migrations_state = Some(st);
        }
    } else {
        return;
    }
    if changed {
        a.refresh = true;
    }
    apply_actions(t, tab_id, a);
}

fn render_header(
    ui: &mut egui::Ui,
    st: &mut MigrationsTabState,
    conns: &[(i64, String)],
    a: &mut Actions,
) {
    ui.horizontal(|ui| {
        ui.label("Connection");
        let selected = st
            .connection_id
            .and_then(|id| conns.iter().find(|(c, _)| *c == id))
            .map(|(_, n)| n.clone())
            .unwrap_or_else(|| "Choose…".to_string());
        egui::ComboBox::from_id_salt(("migrations_conn", st.project_id.as_str()))
            .selected_text(selected)
            .show_ui(ui, |ui| {
                for (id, name) in conns {
                    ui.selectable_value(&mut st.connection_id, Some(*id), name);
                }
            });
        ui.add_space(tokens::SPACE_MD);
        ui.label("Database");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut st.database_edit)
                .hint_text("default")
                .desired_width(140.0),
        );
        // Enter juga melepas fokus kolom satu baris.
        if resp.lost_focus() {
            st.commit_database_edit();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let busy = st.busy();
            let has_pending = st.report.as_ref().is_some_and(|r| r.pending_count() > 0);
            let blocked = st.report.as_ref().is_some_and(|r| r.blocking.is_some());
            let has_applied = st.report.as_ref().is_some_and(|r| {
                r.rows
                    .iter()
                    .any(|row| !matches!(row.state, MigrationState::Pending))
            });
            if ui
                .add_enabled(
                    !busy && !blocked && has_applied,
                    style::btn_secondary(format!("{} Roll Back Last", i::ICON_UNDO.codepoint)),
                )
                .clicked()
            {
                a.rollback = true;
            }
            if ui
                .add_enabled(
                    !busy && !blocked && has_pending,
                    style::btn_primary_ctx(
                        ui.ctx(),
                        format!("{} Apply Pending", i::ICON_PLAY_ARROW.codepoint),
                    ),
                )
                .clicked()
            {
                a.apply = Some(None);
            }
            if st.running
                && ui
                    .add(style::btn_secondary(format!(
                        "{} Stop",
                        i::ICON_STOP.codepoint
                    )))
                    .on_hover_text("Stop after the migration that is running now")
                    .clicked()
            {
                a.stop = true;
            }
            if ui
                .add(style::btn_secondary(format!(
                    "{} Open Folder",
                    i::ICON_FOLDER_OPEN.codepoint
                )))
                .clicked()
            {
                a.open_folder = true;
            }
            if ui
                .add(style::btn_secondary(format!(
                    "{} New Migration…",
                    i::ICON_ADD.codepoint
                )))
                .clicked()
            {
                a.new_migration = true;
            }
            if ui
                .add_enabled(
                    !busy,
                    style::btn_secondary(format!("{} Refresh", i::ICON_REFRESH.codepoint)),
                )
                .clicked()
            {
                a.refresh = true;
            }
        });
    });
}

fn render_body(ui: &mut egui::Ui, tab_id: usize, st: &MigrationsTabState, a: &mut Actions) {
    let ctx = ui.ctx().clone();
    ui.label(
        egui::RichText::new(st.dir.display().to_string())
            .size(tokens::TEXT_SMALL)
            .weak(),
    );
    ui.add_space(tokens::SPACE_SM);
    if st.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Reading migration status…");
        });
    }
    if st.running {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Running migrations…");
        });
    }
    if let Some(e) = &st.error {
        ui.colored_label(
            style::tone_color(&ctx, Tone::Danger),
            format!("{} {e}", i::ICON_ERROR.codepoint),
        );
    }
    let Some(report) = &st.report else {
        // Tab hasil pemulihan sesi belum membaca status (tidak menyambung saat start).
        if !st.busy() && st.error.is_none() {
            ui.add_space(tokens::SPACE_MD);
            ui.label("Press Refresh to read the migration status.");
        }
        return;
    };
    if let Some(blocking) = &report.blocking {
        render_blocking(ui, report, blocking, st.busy(), a);
    }
    if !report.history_table {
        ui.label(
            egui::RichText::new(format!(
                "{} No migration history table yet: it is created by the first Apply Pending.",
                i::ICON_INFO.codepoint
            ))
            .size(tokens::TEXT_SMALL)
            .weak(),
        );
    }
    if report.rows.is_empty() {
        ui.add_space(tokens::SPACE_MD);
        ui.label("No migrations yet. Use New Migration… or Save as Migration… in Schema Compare.");
        return;
    }
    ui.add_space(tokens::SPACE_SM);
    let busy = st.busy() || report.blocking.is_some();
    egui::ScrollArea::vertical()
        .id_salt(("migrations_rows", tab_id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(("migrations_grid", tab_id))
                .striped(true)
                .num_columns(5)
                .spacing([tokens::SPACE_LG, tokens::SPACE_SM])
                .show(ui, |ui| {
                    for h in ["Version", "Name", "State", "Applied at", ""] {
                        ui.label(egui::RichText::new(h).strong().size(tokens::TEXT_SMALL));
                    }
                    ui.end_row();
                    for row in &report.rows {
                        ui.monospace(format!("{:06}", row.version));
                        ui.label(&row.name);
                        let (label, tone) = state_badge(&row.state);
                        ui.vertical(|ui| {
                            ui.colored_label(style::tone_color(&ctx, tone), label);
                            if let Some(note) = &row.note {
                                ui.label(egui::RichText::new(note).size(tokens::TEXT_SMALL).weak());
                            }
                        });
                        ui.label(applied_at(&row.state));
                        ui.horizontal(|ui| {
                            let file = |down: bool| {
                                st.files
                                    .iter()
                                    .find(|f| f.version == row.version)
                                    .and_then(|f| {
                                        if down {
                                            f.down.clone()
                                        } else {
                                            Some(f.up.clone())
                                        }
                                    })
                            };
                            let has_file = !matches!(row.state, MigrationState::MissingFile { .. });
                            if ui
                                .add_enabled(has_file, egui::Button::new("Open up"))
                                .clicked()
                            {
                                a.open_file = file(false);
                            }
                            if ui
                                .add_enabled(
                                    has_file && row.has_down,
                                    egui::Button::new("Open down"),
                                )
                                .clicked()
                            {
                                a.open_file = file(true);
                            }
                            if matches!(row.state, MigrationState::Pending)
                                && ui
                                    .add_enabled(!busy, egui::Button::new("Apply up to here"))
                                    .clicked()
                            {
                                a.apply = Some(Some(row.version));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
}

fn render_blocking(
    ui: &mut egui::Ui,
    report: &StatusReport,
    blocking: &str,
    busy: bool,
    a: &mut Actions,
) {
    let ctx = ui.ctx().clone();
    egui::Frame::new()
        .fill(style::tone_color(&ctx, Tone::Danger).gamma_multiply(0.12))
        .corner_radius(egui::CornerRadius::same(tokens::RADIUS_MD))
        .inner_margin(egui::Margin::same(tokens::SPACE_MD as i8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.colored_label(
                style::tone_color(&ctx, Tone::Danger),
                format!("{} {blocking}", i::ICON_WARNING.codepoint),
            );
            ui.horizontal(|ui| {
                for row in &report.rows {
                    match row.state {
                        MigrationState::ChecksumMismatch { .. } => {
                            if ui
                                .add_enabled(
                                    !busy,
                                    style::btn_secondary(format!(
                                        "Accept new checksum ({:06})",
                                        row.version
                                    )),
                                )
                                .clicked()
                            {
                                a.accept = Some(row.version);
                            }
                        }
                        MigrationState::Dirty => {
                            if ui
                                .add_enabled(
                                    !busy,
                                    style::btn_secondary(format!(
                                        "Mark resolved as applied ({:06})",
                                        row.version
                                    )),
                                )
                                .clicked()
                            {
                                a.resolve = Some((row.version, true));
                            }
                            if ui
                                .add_enabled(
                                    !busy,
                                    style::btn_secondary(format!(
                                        "Mark resolved as not applied ({:06})",
                                        row.version
                                    )),
                                )
                                .clicked()
                            {
                                a.resolve = Some((row.version, false));
                            }
                        }
                        _ => {}
                    }
                }
            });
        });
    ui.add_space(tokens::SPACE_SM);
}

/// Gambar dialog; mengembalikan jawaban dan dialog yang tetap terbuka.
fn render_dialog(
    ctx: &egui::Context,
    tab_id: usize,
    dialog: Dialog,
) -> (Option<bool>, Option<Dialog>) {
    let salt = format!("migrations_{tab_id}");
    match dialog {
        Dialog::Run(c) => {
            let answer = render_run_confirm(ctx, &salt, &c);
            (answer, Some(Dialog::Run(c)))
        }
        Dialog::AcceptChecksum { version } => {
            let body = format!(
                "Migration {version:06} was edited after it was applied. Accepting stores the new checksum; \
                 the edit is not run on the database."
            );
            let answer = choice(style::confirm_dialog_with(
                ctx,
                &salt,
                &style::ConfirmSpec {
                    title: "Accept the edited migration?",
                    body: &body,
                    action_label: "Accept New Checksum",
                    tone: style::ConfirmTone::Neutral,
                    irreversible: false,
                },
            ));
            (answer, Some(Dialog::AcceptChecksum { version }))
        }
        Dialog::Resolve { version, applied } => {
            let body = if applied {
                format!(
                    "Migration {version:06} failed halfway. Mark it as applied only after you finished its \
                     remaining statements by hand."
                )
            } else {
                format!(
                    "Migration {version:06} failed halfway. Mark it as not applied only after you undid its \
                     partial changes by hand; it becomes pending again."
                )
            };
            let answer = choice(style::confirm_dialog_with(
                ctx,
                &salt,
                &style::ConfirmSpec {
                    title: "Mark the failed migration as resolved?",
                    body: &body,
                    action_label: "Mark Resolved",
                    tone: style::ConfirmTone::Neutral,
                    irreversible: false,
                },
            ));
            (answer, Some(Dialog::Resolve { version, applied }))
        }
        Dialog::NewMigration { mut name } => {
            let answer = render_new_migration(ctx, &salt, &mut name);
            (answer, Some(Dialog::NewMigration { name }))
        }
    }
}

fn choice(c: ConfirmChoice) -> Option<bool> {
    match c {
        ConfirmChoice::Pending => None,
        ConfirmChoice::Confirmed => Some(true),
        ConfirmChoice::Cancelled => Some(false),
    }
}

/// Dialog konfirmasi run: versi, jumlah statement, alasan mode Safety, dan
/// type-to-confirm untuk Production.
fn render_run_confirm(ctx: &egui::Context, salt: &str, c: &RunConfirm) -> Option<bool> {
    let mut result = None;
    let mut close = false;
    style::render_modal_backdrop(ctx, salt, true);
    let title = match c.plan.direction {
        Direction::Up => "Apply pending migrations?",
        Direction::Down => "Roll back the last migration?",
    };
    egui::Window::new(title)
        .id(egui::Id::new(("migrations_confirm", salt)))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(460.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, title, &mut close);
            let mut typed_ok = c.expected_name.is_none();
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let versions: Vec<String> =
                    c.plan.versions.iter().map(|v| format!("{v:06}")).collect();
                ui.label(format!(
                    "This runs {} migration statements on {}: {}.",
                    c.plan.statements,
                    c.target_label,
                    versions.join(", ")
                ));
                for (t, reason) in &c.plan.preflight.confirmations {
                    ui.add_space(tokens::SPACE_XS);
                    ui.label(egui::RichText::new(t).strong().size(tokens::TEXT_SMALL));
                    ui.label(egui::RichText::new(reason).size(tokens::TEXT_SMALL));
                }
                ui.add_space(tokens::SPACE_XS);
                ui.label(egui::RichText::new("This cannot be undone.").small().weak());
                if let Some(name) = &c.expected_name {
                    ui.add_space(tokens::SPACE_MD);
                    typed_ok = style::type_to_confirm(ui, salt, name);
                }
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = match c.plan.direction {
                    Direction::Up => format!("Apply {} Migrations", c.plan.versions.len()),
                    Direction::Down => "Roll Back".to_string(),
                };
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
        style::clear_type_to_confirm(ctx, salt);
    }
    result
}

/// Dialog nama migrasi baru.
fn render_new_migration(ctx: &egui::Context, salt: &str, name: &mut String) -> Option<bool> {
    let mut result = None;
    let mut close = false;
    let title = "New migration";
    style::render_modal_backdrop(ctx, salt, true);
    egui::Window::new(title)
        .id(egui::Id::new(("migrations_new", salt)))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, title, &mut close);
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label("Name");
                let resp = ui.add(
                    egui::TextEdit::singleline(name)
                        .hint_text("add_orders_table")
                        .desired_width(f32::INFINITY),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    result = Some(true);
                }
                ui.label(
                    egui::RichText::new(format!(
                        "Files: <next version>_{}.up.sql and .down.sql",
                        migrations::files::slugify(name)
                    ))
                    .size(tokens::TEXT_SMALL)
                    .weak(),
                );
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(style::btn_primary_ctx(ui.ctx(), "Create")).clicked() {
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
    result
}

fn apply_actions(t: &mut Tabular, tab_id: usize, a: Actions) {
    if let Some(answer) = a.dialog_answer {
        let dialog = state_mut(t, tab_id).and_then(|st| st.dialog.take());
        if answer {
            match dialog {
                Some(Dialog::Run(c)) => start_run(t, tab_id, *c),
                Some(Dialog::NewMigration { name }) => start_new_migration(t, tab_id, name),
                Some(d @ (Dialog::AcceptChecksum { .. } | Dialog::Resolve { .. })) => {
                    start_fix(t, tab_id, d)
                }
                None => {}
            }
        }
    }
    if a.refresh {
        refresh(t, tab_id);
    }
    if a.stop
        && let Some(st) = state_mut(t, tab_id)
    {
        st.cancel.store(true, Ordering::Relaxed);
    }
    if a.open_folder
        && let Some(dir) = state_mut(t, tab_id).map(|st| st.dir.clone())
    {
        open_folder(t, &dir);
    }
    if let Some(path) = a.open_file {
        super::file_viewer_ui::open_path(t, &path);
    }
    let set_dialog = |t: &mut Tabular, d: Dialog| {
        if let Some(st) = state_mut(t, tab_id) {
            st.dialog = Some(d);
        }
    };
    if a.new_migration {
        set_dialog(
            t,
            Dialog::NewMigration {
                name: String::new(),
            },
        );
    }
    if let Some(version) = a.accept {
        set_dialog(t, Dialog::AcceptChecksum { version });
    }
    if let Some((version, applied)) = a.resolve {
        set_dialog(t, Dialog::Resolve { version, applied });
    }
    if let Some(target) = a.apply {
        start_plan(t, tab_id, Direction::Up, target);
    }
    if a.rollback {
        start_plan(t, tab_id, Direction::Down, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_field_keeps_typing_and_commits_on_blur() {
        let mut st = MigrationsTabState::new("p".into(), PathBuf::from("/m"), Some(1), None);
        assert_eq!(st.database_edit, "");
        // Ketikan bertahan di buffer antar frame; `database` baru berubah saat commit.
        st.database_edit.push_str("sho");
        st.database_edit.push('p');
        assert_eq!(st.database, None);
        assert!(st.commit_database_edit());
        assert_eq!(st.database.as_deref(), Some("shop"));
        assert!(!st.commit_database_edit(), "unchanged");
        st.database_edit = "  ".into();
        assert!(st.commit_database_edit());
        assert_eq!(st.database, None);
        let st = MigrationsTabState::new("p".into(), PathBuf::from("/m"), None, Some("x".into()));
        assert_eq!(st.database_edit, "x");
    }

    #[test]
    fn restored_tab_does_not_connect_without_an_open_pool() {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        t.projects.list.clear();
        let mut p = crate::project::Project::new("Shop");
        p.id = "p-mig".into();
        p.linked_connections = vec!["shop-db".into()];
        t.projects.list.push(p);
        t.connections
            .push(crate::models::structs::ConnectionConfig {
                id: Some(4242),
                name: "shop-db".into(),
                connection_type: crate::models::enums::DatabaseType::SQLite,
                ..Default::default()
            });
        assert!(open_for(&mut t, "p-mig", Some(4242), None, false));
        let st = t.query_tabs[t.active_tab_index]
            .migrations_state
            .as_ref()
            .expect("tab");
        assert_eq!(st.connection_id, Some(4242));
        assert!(!st.loading, "no connection is opened on restore");
        assert_eq!(st.load_id, 0);
    }

    #[test]
    fn state_badge_tones() {
        assert_eq!(state_badge(&MigrationState::Pending).1, Tone::Info);
        assert_eq!(
            state_badge(&MigrationState::Applied { at: "x".into() }).1,
            Tone::Success
        );
        assert_eq!(state_badge(&MigrationState::Dirty).1, Tone::Danger);
        assert_eq!(
            state_badge(&MigrationState::ChecksumMismatch { at: "x".into() }),
            ("Changed after apply", Tone::Danger)
        );
        assert_eq!(
            state_badge(&MigrationState::MissingFile { at: "x".into() }).1,
            Tone::Warning
        );
        assert_eq!(
            state_badge(&MigrationState::Dirty).0,
            "Failed (partially applied)"
        );
    }
}
