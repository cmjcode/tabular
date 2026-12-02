//! UI perintah `tabular` di PATH: halaman Settings > Command Line, perintah
//! palette/menu Install/Uninstall, dan perbaikan symlink basi saat startup.
//!
//! Operasi sistem berkas (dan dialog hak admin macOS yang memblokir) berjalan
//! di thread latar; hasilnya diambil [`tick`] setiap frame.

use std::sync::mpsc;
use std::time::Duration;

use eframe::egui;

use super::preferences::{Tone, callout, divider, hint, page_header, row, section, status};
use super::{Tabular, style};
use crate::shell_command::{self as sc, LinkKind, Outcome};

/// Hasil pekerjaan latar.
enum JobResult {
    Install(Result<Outcome, String>),
    Uninstall(Result<Outcome, String>),
    Repaired(Vec<std::path::PathBuf>),
}

/// State UI; disimpan di `Tabular::shell_command_ui`.
#[derive(Default)]
pub(crate) struct ShellCommandUi {
    /// Status terakhir; `None` berarti perlu dibaca ulang.
    status: Option<sc::Status>,
    job: Option<mpsc::Receiver<JobResult>>,
    startup_done: bool,
}

impl ShellCommandUi {
    fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn spawn(&mut self, f: impl FnOnce() -> JobResult + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("shell-command".into())
            .spawn(move || {
                let _ = tx.send(f());
            });
        match spawned {
            Ok(_) => self.job = Some(rx),
            Err(e) => log::error!("[SHELL_CMD] cannot start worker thread: {e}"),
        }
    }
}

/// Dipanggil setiap frame: perbaikan startup sekali, lalu ambil hasil job.
pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context) {
    let ui = &mut t.shell_command_ui;
    if !ui.startup_done {
        ui.startup_done = true;
        if sc::SUPPORTED && !ui.busy() {
            ui.spawn(|| JobResult::Repaired(sc::repair_dangling_links()));
        }
    }
    let Some(rx) = &ui.job else {
        return;
    };
    let result = match rx.try_recv() {
        Ok(r) => r,
        Err(mpsc::TryRecvError::Empty) => {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        }
        Err(mpsc::TryRecvError::Disconnected) => {
            ui.job = None;
            t.toasts
                .error("The 'tabular' command task stopped unexpectedly.");
            return;
        }
    };
    ui.job = None;
    ui.status = None;
    match result {
        JobResult::Install(Ok(Outcome::Done(msg)))
        | JobResult::Uninstall(Ok(Outcome::Done(msg))) => t.toasts.success(msg),
        JobResult::Install(Ok(Outcome::Cancelled))
        | JobResult::Uninstall(Ok(Outcome::Cancelled)) => {
            t.toasts.info("Cancelled; nothing was changed.");
        }
        JobResult::Install(Err(e)) => t
            .toasts
            .error(format!("Could not install the 'tabular' command: {e}")),
        JobResult::Uninstall(Err(e)) => t
            .toasts
            .error(format!("Could not remove the 'tabular' command: {e}")),
        JobResult::Repaired(fixed) => {
            for path in fixed {
                log::info!(
                    "[SHELL_CMD] repointed {} to the current Tabular",
                    path.display()
                );
            }
        }
    }
}

fn unsupported_hint(t: &mut Tabular) -> bool {
    if sc::SUPPORTED {
        return false;
    }
    t.toasts.info(
        "Installing the 'tabular' command is available on macOS and Linux. On Windows, add Tabular's install folder to PATH.",
    );
    true
}

/// Perintah "Shell Command: Install 'tabular' Command in PATH".
pub(crate) fn start_install(t: &mut Tabular) {
    if unsupported_hint(t) {
        return;
    }
    if t.shell_command_ui.busy() {
        t.toasts
            .info("The 'tabular' command is already being updated.");
        return;
    }
    t.shell_command_ui
        .spawn(|| JobResult::Install(sc::install()));
}

/// Perintah "Shell Command: Uninstall 'tabular' Command from PATH".
pub(crate) fn start_uninstall(t: &mut Tabular) {
    if unsupported_hint(t) {
        return;
    }
    if t.shell_command_ui.busy() {
        t.toasts
            .info("The 'tabular' command is already being updated.");
        return;
    }
    t.shell_command_ui
        .spawn(|| JobResult::Uninstall(sc::uninstall()));
}

fn mono(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text.into())
        .family(egui::FontFamily::Monospace)
        .size(12.0)
}

/// Halaman Settings > Command Line.
pub(crate) fn render(t: &mut Tabular, ui: &mut egui::Ui) {
    page_header(
        ui,
        "Command Line",
        "Run Tabular from a terminal with the 'tabular' command.",
    );
    if !sc::SUPPORTED {
        callout(ui, Tone::Info, |ui| {
            ui.label("Installing the 'tabular' command is available on macOS and Linux.");
        });
        return;
    }
    // Hanya beberapa lstat pada path lokal; dibaca ulang setelah setiap operasi.
    if t.shell_command_ui.status.is_none() {
        t.shell_command_ui.status = Some(sc::status());
    }
    let Some(st) = t.shell_command_ui.status.clone() else {
        return;
    };
    let busy = t.shell_command_ui.busy();
    let mut install = false;
    let mut uninstall = false;
    let mut refresh = false;

    section(ui, "Shell Command", |ui| {
        row(ui, "Status", None, |ui| {
            if let Some(cur) = st.current() {
                status(ui, Tone::Success, "Installed");
                ui.label(mono(cur.path.display().to_string()));
            } else if st.has_stale() {
                status(ui, Tone::Warning, "Needs update");
            } else {
                status(ui, Tone::Muted, "Not installed");
            }
        });
        divider(ui);
        row(
            ui,
            "Links to",
            Some("The Tabular executable the command runs."),
            |ui| match &st.binary {
                Ok(bin) => {
                    ui.label(mono(bin.display().to_string()));
                }
                Err(e) => status(ui, Tone::Danger, e.clone()),
            },
        );
        if st.current().is_none()
            && !st.has_stale()
            && let Some(path) = &st.install_path
        {
            divider(ui);
            row(ui, "Install location", None, |ui| {
                ui.label(mono(path.display().to_string()));
            });
        }
        for e in &st.entries {
            match &e.kind {
                LinkKind::Stale {
                    target,
                    target_exists,
                } => {
                    let why = if *target_exists {
                        "another copy of Tabular"
                    } else {
                        "a location that no longer exists"
                    };
                    status(
                        ui,
                        Tone::Warning,
                        format!(
                            "{} points to {} ({}). Update the link to use this copy.",
                            e.path.display(),
                            target.display(),
                            why
                        ),
                    );
                }
                LinkKind::Foreign => hint(
                    ui,
                    format!(
                        "{} exists but was not created by Tabular; it is left untouched.",
                        e.path.display()
                    ),
                ),
                LinkKind::Current => {}
            }
        }
        if st.install_dir_not_on_path
            && let Some(dir) = st.install_path.as_ref().and_then(|p| p.parent())
        {
            status(
                ui,
                Tone::Warning,
                format!(
                    "{} is not on your PATH. Add it in your shell profile to run 'tabular'.",
                    dir.display()
                ),
            );
        }
        divider(ui);
        ui.horizontal(|ui| {
            let can_install = st.binary.is_ok() && !busy;
            if st.current().is_none() || st.has_stale() {
                let label = if st.has_stale() {
                    "Update Link"
                } else {
                    "Install 'tabular' Command"
                };
                if ui
                    .add_enabled(can_install, style::btn_primary_ctx(ui.ctx(), label))
                    .clicked()
                {
                    install = true;
                }
            }
            if st.has_owned()
                && ui
                    .add_enabled(!busy, style::btn_secondary("Uninstall"))
                    .clicked()
            {
                uninstall = true;
            }
            if ui
                .add_enabled(!busy, style::btn_secondary("Refresh"))
                .clicked()
            {
                refresh = true;
            }
            if busy {
                ui.spinner();
                hint(ui, "Working…");
            }
        });
        if cfg!(target_os = "macos") {
            hint(
                ui,
                "Uses /opt/homebrew/bin when it exists; otherwise /usr/local/bin, which asks for an administrator password.",
            );
        }
    });

    section(ui, "Usage", |ui| {
        for (cmd, what) in [
            ("tabular", "Open Tabular"),
            ("tabular open <url>", "Open a connection URL in Tabular"),
            ("tabular connections", "List saved connections"),
            (
                "tabular query --conn <name> \"SELECT ...\"",
                "Run SQL on a saved connection",
            ),
            (
                "tabular schema --conn <name>",
                "List tables, or describe one with --table",
            ),
            (
                "tabular export --conn <name> --sql ... --out f.csv",
                "Export a query or table to a file",
            ),
            ("tabular mcp", "Run the MCP server for AI agents"),
            ("tabular test", "Run integration test suites"),
            ("tabular check", "Run data checks"),
            ("tabular --help", "Show all commands"),
        ] {
            row(ui, cmd, None, |ui| hint(ui, what));
        }
    });

    if install {
        start_install(t);
    }
    if uninstall {
        start_uninstall(t);
    }
    if refresh {
        t.shell_command_ui.status = None;
    }
}
