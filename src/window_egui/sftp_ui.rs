//! Jendela "Files" (Wave 7I): telusuri, unduh, unggah, ganti nama, hapus,
//! dan buka (File Viewer) file di host SSH sebuah koneksi, plus "Open SSH
//! Terminal" di terminal tersemat. Desktop saja.
//!
//! Semua operasi jaringan berjalan di job (`spawn_then_once` +
//! `spawn_blocking`) lewat `crate::sftp`; render hanya membaca state.
//! Penulisan (unggah, hapus, ganti nama) selalu lewat konfirmasi, dan koneksi
//! Production menampilkan banner `Tone::Danger`.
//!
//! "Save back": file yang dibuka disalin ke `<data dir>/sftp_cache/<id>/`.
//! Menyimpannya di File Viewer tidak langsung mengunggah; Tabular bertanya
//! dulu, lalu mengunggah hanya bila file di server belum berubah sejak dibuka.

use crate::window_egui::style::WindowFit as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::preferences::callout;
use super::style::{self, ConfirmChoice, ConfirmSpec, ConfirmTone, Tone, tokens};
use crate::models::structs::ConnectionConfig;
use crate::sftp::{self, RemoteEntry, SftpError, ops};

/// Tinggi satu baris daftar file (pixel).
const ROW_H: f32 = 22.0;

/// File remote yang sedang dibuka dari salinan lokal.
#[derive(Clone, Debug)]
pub struct OpenedRemote {
    /// Path lokal (sudah di-canonicalize, sama dengan path di File Viewer).
    pub local: PathBuf,
    pub conn_id: i64,
    pub remote: String,
    /// Metadata saat diunduh/diunggah terakhir; dasar cek konflik.
    pub seen: Option<RemoteEntry>,
}

/// Penulisan yang menunggu konfirmasi.
#[derive(Clone, Debug)]
enum PendingWrite {
    Upload {
        files: Vec<PathBuf>,
        dir: String,
        overwrites: Vec<String>,
    },
    Delete {
        path: String,
        name: String,
        is_dir: bool,
    },
}

/// Satu jendela Files untuk satu koneksi.
pub struct FilesWindow {
    pub id: u64,
    pub conn_id: i64,
    pub title: String,
    pub production: bool,
    pub open: bool,
    /// Folder yang sedang ditampilkan (`None` sebelum listing pertama).
    pub path: Option<String>,
    pub path_input: String,
    pub home: Option<String>,
    pub entries: Vec<RemoteEntry>,
    pub error: Option<String>,
    pub selected: Option<String>,
    busy: u32,
    cancel: Arc<AtomicBool>,
    confirm: Option<PendingWrite>,
    /// Dialog folder baru: nama yang diketik.
    new_folder: Option<String>,
    /// Dialog ganti nama: (nama lama, nama baru).
    rename: Option<(String, String)>,
    /// Kotak jendela frame lalu, untuk drag-and-drop.
    last_rect: Option<egui::Rect>,
}

#[derive(Default)]
pub struct SftpUi {
    pub windows: Vec<FilesWindow>,
    pub opened: Vec<OpenedRemote>,
    /// Salinan lokal yang baru disimpan dan menunggu "Upload changes?".
    pub save_back: Option<PathBuf>,
    next_id: u64,
}

fn win_mut(t: &mut Tabular, id: u64) -> Option<&mut FilesWindow> {
    t.sftp.windows.iter_mut().find(|w| w.id == id)
}

fn connection(t: &Tabular, conn_id: i64) -> Option<ConnectionConfig> {
    t.connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .cloned()
}

/// Buka jendela Files untuk koneksi `conn_id` (atau tampilkan yang sudah ada).
pub fn open(t: &mut Tabular, conn_id: i64) {
    let Some(conn) = connection(t, conn_id) else {
        t.toasts.error("The connection no longer exists");
        return;
    };
    if !sftp::args::has_ssh_settings(&conn) {
        t.toasts.error(format!(
            "{} has no SSH settings. Add an SSH host and user in Edit Connection.",
            conn.name
        ));
        return;
    }
    if let Some(id) = open_window(t, &conn) {
        load(t, id, None);
    }
}

/// Buat jendela untuk `conn`, atau tampilkan lagi yang sudah ada. `Some(id)`
/// hanya untuk jendela baru (yang masih perlu dimuat).
fn open_window(t: &mut Tabular, conn: &ConnectionConfig) -> Option<u64> {
    let conn_id = conn.id?;
    if let Some(w) = t.sftp.windows.iter_mut().find(|w| w.conn_id == conn_id) {
        w.open = true;
        return None;
    }
    let production = t.connection_environment_by_id(conn_id)
        == Some(crate::connection_env::Environment::Production);
    t.sftp.next_id += 1;
    let id = t.sftp.next_id;
    t.sftp.windows.push(FilesWindow {
        id,
        conn_id,
        title: format!("Files: {}", conn.name),
        production,
        open: true,
        path: None,
        path_input: String::new(),
        home: None,
        entries: Vec::new(),
        error: None,
        selected: None,
        busy: 0,
        cancel: Arc::new(AtomicBool::new(false)),
        confirm: None,
        new_folder: None,
        rename: None,
        last_rect: None,
    });
    Some(id)
}

/// Buka untuk koneksi aktif (menu Tools / palette).
pub fn open_for_active(t: &mut Tabular) {
    let active = t
        .current_connection_id
        .and_then(|id| connection(t, id))
        .filter(sftp::args::has_ssh_settings);
    let target = active.or_else(|| {
        let mut ssh = t
            .connections
            .iter()
            .filter(|c| sftp::args::has_ssh_settings(c));
        match (ssh.next(), ssh.next()) {
            (Some(only), None) => Some(only.clone()),
            _ => None,
        }
    });
    match target.and_then(|c| c.id) {
        Some(id) => open(t, id),
        None => t.toasts.info(
            "Select a connection with SSH settings first, or right-click it and choose Browse Files over SSH",
        ),
    }
}

/// Mulai job untuk jendela `win`. `work` berjalan di thread blocking dengan
/// salinan koneksi; `then` di thread UI. `false` bila job yang sama masih
/// berjalan.
fn start<T, W, C>(t: &mut Tabular, win: u64, op: &str, work: W, then: C) -> bool
where
    T: Send + 'static,
    W: FnOnce(&ConnectionConfig, &AtomicBool) -> Result<T, SftpError> + Send + 'static,
    C: FnOnce(&mut Tabular, u64, Result<T, SftpError>) + Send + 'static,
{
    let Some(w) = win_mut(t, win) else {
        return false;
    };
    let conn_id = w.conn_id;
    let cancel = Arc::clone(&w.cancel);
    let Some(conn) = connection(t, conn_id) else {
        t.toasts.error("The connection no longer exists");
        return false;
    };
    let started = t.spawn_then_once(
        format!("sftp:{win}:{op}"),
        async move {
            tokio::task::spawn_blocking(move || work(&conn, &cancel))
                .await
                .unwrap_or_else(|e| Err(SftpError::Io(e.to_string())))
        },
        move |t: &mut Tabular, res: Result<T, SftpError>| {
            if let Some(w) = win_mut(t, win) {
                w.busy = w.busy.saturating_sub(1);
                if w.busy == 0 {
                    w.cancel.store(false, Ordering::Release);
                }
            }
            then(t, win, res);
        },
    );
    if started {
        if let Some(w) = win_mut(t, win) {
            w.busy += 1;
        }
    } else {
        t.toasts.info("That operation is still running");
    }
    started
}

/// Tampilkan galat job kecuali pembatalan oleh user.
fn report(t: &mut Tabular, what: &str, e: &SftpError) {
    if !matches!(e, SftpError::Cancelled) {
        t.toasts.error(format!("{what}: {e}"));
    }
}

/// Muat folder `path`; `None` = folder home user SSH.
fn load(t: &mut Tabular, win: u64, path: Option<String>) {
    let is_home = path.is_none();
    start(
        t,
        win,
        "list",
        move |conn, cancel| {
            let dir = match path {
                Some(p) => p,
                None => ops::home(conn, cancel)?,
            };
            let entries = ops::list(conn, &dir, cancel)?;
            Ok((dir, entries))
        },
        move |t, win, res| {
            let Some(w) = win_mut(t, win) else {
                return;
            };
            match res {
                Ok((dir, entries)) => {
                    if is_home {
                        w.home = Some(dir.clone());
                    }
                    w.path_input = dir.clone();
                    w.path = Some(dir);
                    w.entries = entries;
                    w.error = None;
                    w.selected = None;
                }
                Err(SftpError::Cancelled) => {}
                Err(e) => w.error = Some(e.to_string()),
            }
        },
    );
}

fn reload(t: &mut Tabular, win: u64) {
    let path = win_mut(t, win).and_then(|w| w.path.clone());
    load(t, win, path);
}

/// Path lokal yang sudah dibuka di tab File Viewer (canonical).
fn viewer_has(t: &Tabular, local: &Path) -> bool {
    let canon = std::fs::canonicalize(local).unwrap_or_else(|_| local.to_path_buf());
    t.query_tabs.iter().any(|tab| {
        tab.file_viewer_state
            .as_ref()
            .is_some_and(|s| s.path == canon)
    })
}

/// "Open": unduh ke cache lalu buka di File Viewer.
fn open_remote(t: &mut Tabular, win: u64, remote: String) {
    let Some(conn_id) = win_mut(t, win).map(|w| w.conn_id) else {
        return;
    };
    let local = ops::cache_path(&crate::config::get_data_dir(), conn_id, &remote);
    // Salinan yang sudah terbuka tidak diunduh ulang: menimpanya bisa membuang
    // perubahan yang belum di-Save back. Tutup tab dulu untuk versi baru.
    if viewer_has(t, &local) {
        super::file_viewer_ui::open_path(t, &local);
        return;
    }
    let name = sftp::file_name_remote(&remote).to_string();
    start(
        t,
        win,
        "open",
        move |conn, cancel| {
            let seen = ops::download(conn, &remote, &local, cancel)?;
            Ok((remote, local, seen))
        },
        move |t, _win, res| match res {
            Ok((remote, local, seen)) => {
                let canon = std::fs::canonicalize(&local).unwrap_or_else(|_| local.clone());
                t.sftp.opened.retain(|o| o.local != canon);
                t.sftp.opened.push(OpenedRemote {
                    local: canon,
                    conn_id,
                    remote,
                    seen,
                });
                super::file_viewer_ui::open_path(t, &local);
            }
            Err(e) => report(t, &format!("Could not open {name}"), &e),
        },
    );
}

/// "Download…": unduh ke path pilihan user.
fn download_as(t: &mut Tabular, win: u64, remote: String) {
    let name = sftp::file_name_remote(&remote).to_string();
    let Some(dest) = crate::rfd::FileDialog::new()
        .set_title("Download file")
        .set_file_name(&name)
        .save_file()
    else {
        return;
    };
    start(
        t,
        win,
        "download",
        move |conn, cancel| ops::download(conn, &remote, &dest, cancel).map(|_| dest),
        move |t, _win, res| match res {
            Ok(dest) => t
                .toasts
                .success(format!("Downloaded {name} to {}", dest.display())),
            Err(e) => report(t, &format!("Could not download {name}"), &e),
        },
    );
}

/// Siapkan konfirmasi unggah `files` ke folder yang sedang dibuka.
fn ask_upload(t: &mut Tabular, win: u64, files: Vec<PathBuf>) {
    let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
    if files.is_empty() {
        t.toasts.info("Only files can be uploaded, not folders");
        return;
    }
    let Some(w) = win_mut(t, win) else {
        return;
    };
    let Some(dir) = w.path.clone() else {
        return;
    };
    let overwrites: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| w.entries.iter().any(|e| &e.name == n))
        .collect();
    w.confirm = Some(PendingWrite::Upload {
        files,
        dir,
        overwrites,
    });
}

fn upload_files(t: &mut Tabular, win: u64, files: Vec<PathBuf>, dir: String) {
    let n = files.len();
    start(
        t,
        win,
        "upload",
        move |conn, cancel| {
            for local in &files {
                let Some(name) = local.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                    continue;
                };
                let remote = sftp::join_remote(&dir, &name);
                ops::upload(conn, local, &remote, cancel)?;
            }
            Ok(())
        },
        move |t, win, res| {
            match res {
                Ok(()) => t.toasts.success(if n == 1 {
                    "Uploaded 1 file".to_string()
                } else {
                    format!("Uploaded {n} files")
                }),
                Err(e) => report(t, "Upload failed", &e),
            }
            // Daftar dimuat ulang juga setelah gagal: sebagian file mungkin
            // sudah terunggah.
            reload(t, win);
        },
    );
}

fn delete_entry(t: &mut Tabular, win: u64, path: String, name: String, is_dir: bool) {
    start(
        t,
        win,
        "write",
        move |conn, cancel| ops::remove(conn, &path, is_dir, cancel),
        move |t, win, res| {
            match res {
                Ok(()) => t.toasts.success(format!("Deleted {name}")),
                Err(e) => report(t, &format!("Could not delete {name}"), &e),
            }
            reload(t, win);
        },
    );
}

fn rename_entry(t: &mut Tabular, win: u64, from_name: String, to_name: String) {
    let Some((dir, exists)) = win_mut(t, win).and_then(|w| {
        let dir = w.path.clone()?;
        let names: Vec<String> = w.entries.iter().map(|e| e.name.clone()).collect();
        Some((dir, names))
    }) else {
        return;
    };
    let to_name = match ops::valid_new_name(&to_name) {
        Ok(n) => n.to_string(),
        Err(e) => {
            t.toasts.error(e.to_string());
            return;
        }
    };
    if to_name == from_name {
        return;
    }
    // `sftp rename` memakai posix-rename bila server mendukungnya, yang
    // menimpa tanpa bertanya; nama yang sudah ada ditolak di sini.
    if exists.contains(&to_name) {
        t.toasts
            .error(format!("{to_name} already exists in this folder"));
        return;
    }
    let from = sftp::join_remote(&dir, &from_name);
    let to = sftp::join_remote(&dir, &to_name);
    start(
        t,
        win,
        "write",
        move |conn, cancel| ops::rename(conn, &from, &to, cancel),
        move |t, win, res| {
            if let Err(e) = res {
                report(t, &format!("Could not rename {from_name}"), &e);
            }
            reload(t, win);
        },
    );
}

fn make_folder(t: &mut Tabular, win: u64, name: String) {
    let Some(dir) = win_mut(t, win).and_then(|w| w.path.clone()) else {
        return;
    };
    let name = match ops::valid_new_name(&name) {
        Ok(n) => n.to_string(),
        Err(e) => {
            t.toasts.error(e.to_string());
            return;
        }
    };
    let path = sftp::join_remote(&dir, &name);
    start(
        t,
        win,
        "write",
        move |conn, cancel| ops::mkdir(conn, &path, cancel),
        move |t, win, res| {
            if let Err(e) = res {
                report(t, &format!("Could not create {name}"), &e);
            }
            reload(t, win);
        },
    );
}

/// "Open SSH Terminal": sesi `ssh` di terminal tersemat dengan opsi koneksi.
fn open_terminal(t: &mut Tabular, win: u64) {
    let Some(conn) = win_mut(t, win)
        .map(|w| w.conn_id)
        .and_then(|id| connection(t, id))
    else {
        return;
    };
    let prog = match sftp::args::ssh_program(&conn) {
        Ok(p) => p,
        Err(e) => {
            t.toasts.error(e.to_string());
            return;
        }
    };
    let mut env = vec![
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "Tabular".to_string()),
    ];
    env.extend(prog.env);
    let cwd = dirs::home_dir()
        .filter(|h| h.is_dir())
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }));
    let spec = crate::terminal::LaunchSpec {
        program: prog.program,
        args: prog.args,
        cwd,
        env,
        title: format!("ssh {}", crate::ssh_tunnel::ssh_destination(&conn)),
    };
    // Kegagalan sudah ditampilkan `open_launch`.
    let _ = super::terminal_ui::open_launch(t, spec);
}

// ─── Save back ───────────────────────────────────────────────────────────────

/// Dipanggil File Viewer setelah file lokal berhasil disimpan. Bila file itu
/// salinan file remote, tanyakan apakah perubahan diunggah.
pub fn after_local_save(t: &mut Tabular, path: &Path) {
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if t.sftp.opened.iter().any(|o| o.local == canon) {
        t.sftp.save_back = Some(canon);
    }
}

fn save_back(t: &mut Tabular, local: PathBuf) {
    let Some(item) = t.sftp.opened.iter().find(|o| o.local == local).cloned() else {
        return;
    };
    let name = sftp::file_name_remote(&item.remote).to_string();
    let Some(seen) = item.seen.clone() else {
        t.toasts.error(format!(
            "Tabular could not read the details of {name} when it was opened, so it cannot check for changes on the server. Open it again from the Files window."
        ));
        return;
    };
    let Some(conn) = connection(t, item.conn_id) else {
        t.toasts.error("The connection no longer exists");
        return;
    };
    let remote = item.remote.clone();
    let started = t.spawn_then_once(
        format!("sftp:saveback:{}", local.display()),
        async move {
            let job = move || {
                let cancel = AtomicBool::new(false);
                ops::upload_checked(&conn, &local, &remote, &seen, &cancel).map(|now| (local, now))
            };
            tokio::task::spawn_blocking(job)
                .await
                .unwrap_or_else(|e| Err(SftpError::Io(e.to_string())))
        },
        move |t: &mut Tabular, res: Result<(PathBuf, Option<RemoteEntry>), SftpError>| match res {
            Ok((local, now)) => {
                if let Some(o) = t.sftp.opened.iter_mut().find(|o| o.local == local) {
                    o.seen = now;
                }
                t.toasts.success(format!("Uploaded {name}"));
                let parent = sftp::parent_remote(&item.remote);
                let wins: Vec<u64> = t
                    .sftp
                    .windows
                    .iter()
                    .filter(|w| w.conn_id == item.conn_id && w.path.as_deref() == Some(&parent))
                    .map(|w| w.id)
                    .collect();
                for w in wins {
                    reload(t, w);
                }
            }
            Err(e @ SftpError::Conflict(_)) => t.toasts.error(format!(
                "Not uploaded: {e}. Your copy is kept; open the file again from the Files window to see the server version."
            )),
            Err(e) => report(t, &format!("Could not upload {name}"), &e),
        },
    );
    if !started {
        t.toasts.info("The upload is still running");
    }
}

fn render_save_back(t: &mut Tabular, ctx: &egui::Context) {
    let Some(local) = t.sftp.save_back.clone() else {
        return;
    };
    let Some(item) = t.sftp.opened.iter().find(|o| o.local == local).cloned() else {
        t.sftp.save_back = None;
        return;
    };
    let conn = connection(t, item.conn_id);
    let host = conn
        .as_ref()
        .map(|c| c.ssh_host.trim().to_string())
        .unwrap_or_default();
    let production = t.connection_environment_by_id(item.conn_id)
        == Some(crate::connection_env::Environment::Production);
    let mut body = format!(
        "Upload your changes to {} on {host}? The upload stops if the file changed on the server since you opened it.",
        item.remote
    );
    if production {
        body.insert_str(0, "This is a Production connection. ");
    }
    let choice = style::confirm_dialog_with(
        ctx,
        "sftp_save_back",
        &ConfirmSpec {
            title: "Upload changes?",
            body: &body,
            action_label: "Upload",
            tone: if production {
                ConfirmTone::Destructive
            } else {
                ConfirmTone::Neutral
            },
            irreversible: false,
        },
    );
    match choice {
        ConfirmChoice::Pending => {}
        ConfirmChoice::Cancelled => t.sftp.save_back = None,
        ConfirmChoice::Confirmed => {
            t.sftp.save_back = None;
            save_back(t, local);
        }
    }
}

// ─── Drag and drop ───────────────────────────────────────────────────────────

/// Ambil file yang di-drop di atas jendela Files sebelum handler global
/// (File Viewer / Data Files) memprosesnya. Dipanggil sebelum
/// `handle_dropped_sql_files`.
pub fn take_drops(t: &mut Tabular, ctx: &egui::Context) {
    if ctx.input(|i| i.raw.dropped_files.is_empty()) {
        return;
    }
    let Some(pos) = ctx.input(|i| i.pointer.latest_pos()) else {
        return;
    };
    let Some(win) = t
        .sftp
        .windows
        .iter()
        .find(|w| w.open && w.path.is_some() && w.last_rect.is_some_and(|r| r.contains(pos)))
        .map(|w| w.id)
    else {
        return;
    };
    let files: Vec<PathBuf> = ctx.input_mut(|i| {
        std::mem::take(&mut i.raw.dropped_files)
            .iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    });
    ask_upload(t, win, files);
}

// ─── Render ──────────────────────────────────────────────────────────────────

/// Aksi dari satu jendela, dijalankan setelah UI selesai dipinjam.
enum Act {
    Navigate(String),
    Home,
    Refresh,
    Open(String),
    Download(String),
    PickUpload,
    Upload(Vec<PathBuf>, String),
    Delete(String, String, bool),
    Rename(String, String),
    Mkdir(String),
    Terminal,
    Cancel,
}

fn human_size(e: &RemoteEntry) -> String {
    if e.is_dir() {
        String::new()
    } else {
        crate::file_viewer::human_size(e.size)
    }
}

fn entry_icon(e: &RemoteEntry) -> &'static str {
    match e.kind {
        sftp::EntryKind::Dir => icons::ICON_FOLDER.codepoint,
        sftp::EntryKind::Link => icons::ICON_LINK.codepoint,
        _ => icons::ICON_INSERT_DRIVE_FILE.codepoint,
    }
}

/// Isi satu jendela. Mengembalikan aksi yang diminta.
fn render_window_body(ui: &mut egui::Ui, w: &mut FilesWindow, acts: &mut Vec<Act>) {
    let busy = w.busy > 0;
    if w.production {
        callout(ui, Tone::Danger, |ui| {
            ui.label(
                "Production connection: uploads, renames and deletes change files on a production server.",
            );
        });
        ui.add_space(tokens::SPACE_SM);
    }

    // Toolbar + path bar.
    ui.horizontal(|ui| {
        let can_up = w.path.as_deref().is_some_and(|p| p != "/");
        if ui
            .add_enabled(
                can_up,
                egui::Button::new(icons::ICON_ARROW_UPWARD.codepoint).frame_when_inactive(false),
            )
            .on_hover_text("Parent folder")
            .clicked()
            && let Some(p) = &w.path
        {
            acts.push(Act::Navigate(sftp::parent_remote(p)));
        }
        if style::ai_icon_button(ui, icons::ICON_HOME.codepoint, "Home folder").clicked() {
            acts.push(Act::Home);
        }
        if style::ai_icon_button(ui, icons::ICON_REFRESH.codepoint, "Refresh").clicked() {
            acts.push(Act::Refresh);
        }
        let edit = ui.add(
            egui::TextEdit::singleline(&mut w.path_input)
                .hint_text("/absolute/path")
                .desired_width(ui.available_width() - 120.0),
        );
        if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let typed = w.path_input.trim();
            let typed = match (typed.strip_prefix('~'), &w.home) {
                (Some(rest), Some(home)) => format!("{home}{rest}"),
                _ => typed.to_string(),
            };
            match sftp::normalize_remote(&typed) {
                Some(p) => acts.push(Act::Navigate(p)),
                None => w.error = Some("Enter an absolute path that starts with /".to_string()),
            }
        }
        if style::ai_icon_button(ui, icons::ICON_CREATE_NEW_FOLDER.codepoint, "New folder")
            .clicked()
            && w.path.is_some()
        {
            w.new_folder = Some(String::new());
        }
        if style::ai_icon_button(ui, icons::ICON_UPLOAD.codepoint, "Upload files").clicked()
            && w.path.is_some()
        {
            acts.push(Act::PickUpload);
        }
        if style::ai_icon_button(ui, icons::ICON_TERMINAL.codepoint, "Open SSH Terminal").clicked()
        {
            acts.push(Act::Terminal);
        }
    });

    // Remah roti.
    if let Some(path) = w.path.clone() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = tokens::SPACE_2XS;
            let crumbs = sftp::breadcrumbs(&path);
            let last = crumbs.len().saturating_sub(1);
            for (i, (label, target)) in crumbs.into_iter().enumerate() {
                if i > 0 {
                    ui.label(
                        egui::RichText::new(icons::ICON_CHEVRON_RIGHT.codepoint)
                            .size(tokens::TEXT_SMALL)
                            .weak(),
                    );
                }
                let text = egui::RichText::new(label).size(tokens::TEXT_SMALL);
                if i == last {
                    ui.label(text.strong());
                } else if ui.link(text).clicked() {
                    acts.push(Act::Navigate(target));
                }
            }
        });
    }

    ui.horizontal(|ui| {
        if busy {
            ui.spinner();
            ui.label(
                egui::RichText::new("Working…")
                    .size(tokens::TEXT_SMALL)
                    .weak(),
            );
            if ui.small_button("Cancel").clicked() {
                acts.push(Act::Cancel);
            }
        } else if w.path.is_some() {
            ui.label(
                egui::RichText::new(format!("{} items", w.entries.len()))
                    .size(tokens::TEXT_SMALL)
                    .weak(),
            );
        }
    });
    if let Some(err) = &w.error {
        ui.colored_label(style::tone_color(ui.ctx(), Tone::Danger), err);
    }
    ui.separator();

    if w.path.is_none() {
        if !busy && w.error.is_none() {
            style::empty_state(ui, icons::ICON_DNS.codepoint, "Not connected", "");
        }
        return;
    }
    if w.entries.is_empty() {
        style::empty_state(
            ui,
            icons::ICON_FOLDER_OPEN.codepoint,
            "This folder is empty",
            "Drop files here to upload them",
        );
        return;
    }

    let dir = w.path.clone().unwrap_or_default();
    let n = w.entries.len();
    // Daftar tervirtualisasi: hanya baris yang terlihat yang dilukis.
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show_rows(ui, ROW_H, n, |ui, range| {
            for i in range {
                let Some(e) = w.entries.get(i) else {
                    continue;
                };
                let full = sftp::join_remote(&dir, &e.name);
                let selected = w.selected.as_deref() == Some(e.name.as_str());
                let row = ui
                    .horizontal(|ui| {
                        ui.set_height(ROW_H);
                        ui.label(
                            egui::RichText::new(entry_icon(e))
                                .size(tokens::ICON_INLINE)
                                .weak(),
                        );
                        let resp = ui.selectable_label(selected, e.name.as_str());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(&e.modified)
                                    .size(tokens::TEXT_SMALL)
                                    .weak(),
                            );
                            ui.label(
                                egui::RichText::new(human_size(e))
                                    .size(tokens::TEXT_SMALL)
                                    .weak(),
                            );
                        });
                        resp
                    })
                    .inner;
                if row.clicked() {
                    w.selected = Some(e.name.clone());
                }
                if row.double_clicked() {
                    if e.is_dir() {
                        acts.push(Act::Navigate(full.clone()));
                    } else {
                        acts.push(Act::Open(full.clone()));
                    }
                }
                let entry = e.clone();
                row.context_menu(|ui| {
                    if entry.is_dir() {
                        if ui
                            .button(format!("{} Open Folder", icons::ICON_FOLDER_OPEN.codepoint))
                            .clicked()
                        {
                            acts.push(Act::Navigate(full.clone()));
                            ui.close();
                        }
                    } else {
                        if ui
                            .button(format!("{} Open", icons::ICON_OPEN_IN_NEW.codepoint))
                            .clicked()
                        {
                            acts.push(Act::Open(full.clone()));
                            ui.close();
                        }
                        if ui
                            .button(format!("{} Download…", icons::ICON_DOWNLOAD.codepoint))
                            .clicked()
                        {
                            acts.push(Act::Download(full.clone()));
                            ui.close();
                        }
                    }
                    if ui
                        .button(format!(
                            "{} Rename…",
                            icons::ICON_DRIVE_FILE_RENAME_OUTLINE.codepoint
                        ))
                        .clicked()
                    {
                        w.rename = Some((entry.name.clone(), entry.name.clone()));
                        ui.close();
                    }
                    if ui
                        .button(format!("{} Delete…", icons::ICON_DELETE.codepoint))
                        .clicked()
                    {
                        w.confirm = Some(PendingWrite::Delete {
                            path: full.clone(),
                            name: entry.name.clone(),
                            is_dir: entry.is_dir(),
                        });
                        ui.close();
                    }
                });
            }
        });
}

/// Dialog kecil satu isian (folder baru, ganti nama). `Some(true)` = OK,
/// `Some(false)` = batal.
fn name_dialog(
    ctx: &egui::Context,
    id: (u64, &str),
    title: &str,
    action: &str,
    value: &mut String,
) -> Option<bool> {
    let mut result = None;
    egui::Window::new(title)
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new(("sftp_name_dialog", id.0, id.1)))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show_fit(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(ui, title, &mut header_close);
            if header_close {
                result = Some(false);
            }

            let edit = ui.add(egui::TextEdit::singleline(value).desired_width(280.0));
            edit.request_focus();
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(tokens::SPACE_MD);
            ui.horizontal(|ui| {
                if ui.button(action).clicked() || enter {
                    result = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    result = Some(false);
                }
            });
        });
    if result.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        result = Some(false);
    }
    result
}

/// Dialog konfirmasi penulisan yang menunggu; `Some` = aksi yang disetujui.
fn render_confirm(ctx: &egui::Context, w: &mut FilesWindow) -> Option<Act> {
    let pending = w.confirm.clone()?;
    let host = w.title.trim_start_matches("Files: ").to_string();
    let prod = if w.production {
        "This is a Production connection. "
    } else {
        ""
    };
    let (title, body, action, tone, irreversible) = match &pending {
        PendingWrite::Upload {
            files,
            dir,
            overwrites,
        } => {
            let what = if files.len() == 1 {
                files[0]
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                format!("{} files", files.len())
            };
            let mut body = format!("{prod}Upload {what} to {dir} on {host}?");
            if !overwrites.is_empty() {
                body.push_str(&format!(" This replaces: {}.", overwrites.join(", ")));
            }
            let tone = if overwrites.is_empty() && !w.production {
                ConfirmTone::Neutral
            } else {
                ConfirmTone::Destructive
            };
            (
                "Upload files?",
                body,
                "Upload",
                tone,
                !overwrites.is_empty(),
            )
        }
        PendingWrite::Delete { name, is_dir, .. } => {
            let what = if *is_dir {
                "the empty folder"
            } else {
                "the file"
            };
            (
                "Delete from the server?",
                format!("{prod}Delete {what} {name} on {host}?"),
                "Delete",
                ConfirmTone::Destructive,
                true,
            )
        }
    };
    let choice = style::confirm_dialog_with(
        ctx,
        &format!("sftp_confirm_{}", w.id),
        &ConfirmSpec {
            title,
            body: &body,
            action_label: action,
            tone,
            irreversible,
        },
    );
    match choice {
        ConfirmChoice::Pending => None,
        ConfirmChoice::Cancelled => {
            w.confirm = None;
            None
        }
        ConfirmChoice::Confirmed => {
            w.confirm = None;
            Some(match pending {
                PendingWrite::Upload { files, dir, .. } => Act::Upload(files, dir),
                PendingWrite::Delete { path, name, is_dir } => Act::Delete(path, name, is_dir),
            })
        }
    }
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    render_save_back(t, ctx);
    if t.sftp.windows.is_empty() {
        return;
    }
    let mut all: Vec<(u64, Act)> = Vec::new();
    for w in t.sftp.windows.iter_mut() {
        if !w.open {
            continue;
        }
        let mut acts = Vec::new();
        let mut open = true;
        let win_title = w.title.clone();
        let shown = egui::Window::new(win_title.as_str())
            .title_bar(false)
            .frame(crate::window_egui::style::modal_window_frame(ctx))
            .id(egui::Id::new(("sftp_files_window", w.id)))
            .default_size([620.0, 460.0])
            .min_width(crate::window_egui::style::fit_width(ctx, 420.0))
            .show_fit(ctx, |ui| {
                let mut header_close = false;
                crate::window_egui::style::render_modal_header(
                    ui,
                    win_title.as_str(),
                    &mut header_close,
                );
                if header_close {
                    open = false;
                }
                render_window_body(ui, w, &mut acts)
            });
        w.last_rect = shown.map(|r| r.response.rect);
        if !open {
            w.open = false;
        }
        if let Some(act) = render_confirm(ctx, w) {
            acts.push(act);
        }
        if let Some(name) = w.new_folder.as_mut() {
            match name_dialog(ctx, (w.id, "mkdir"), "New Folder", "Create", name) {
                Some(true) => {
                    let n = std::mem::take(name);
                    w.new_folder = None;
                    acts.push(Act::Mkdir(n));
                }
                Some(false) => w.new_folder = None,
                None => {}
            }
        }
        // Dialog ganti nama sekaligus konfirmasinya (tombol Rename eksplisit).
        if let Some((from, to)) = w.rename.as_mut() {
            match name_dialog(ctx, (w.id, "rename"), "Rename", "Rename", to) {
                Some(true) => {
                    let pair = (from.clone(), to.clone());
                    w.rename = None;
                    acts.push(Act::Rename(pair.0, pair.1));
                }
                Some(false) => w.rename = None,
                None => {}
            }
        }
        all.extend(acts.into_iter().map(|a| (w.id, a)));
    }
    // Jendela yang ditutup: hentikan job-nya dan buang.
    for w in t.sftp.windows.iter().filter(|w| !w.open) {
        w.cancel.store(true, Ordering::Release);
    }
    t.sftp.windows.retain(|w| w.open);

    for (win, act) in all {
        match act {
            Act::Navigate(p) => load(t, win, Some(p)),
            Act::Home => load(t, win, None),
            Act::Refresh => reload(t, win),
            Act::Open(p) => open_remote(t, win, p),
            Act::Download(p) => download_as(t, win, p),
            Act::PickUpload => {
                if let Some(files) = crate::rfd::FileDialog::new()
                    .set_title("Upload files")
                    .pick_files()
                {
                    ask_upload(t, win, files);
                }
            }
            Act::Upload(files, dir) => upload_files(t, win, files, dir),
            Act::Delete(path, name, is_dir) => delete_entry(t, win, path, name, is_dir),
            Act::Rename(from, to) => rename_entry(t, win, from, to),
            Act::Mkdir(name) => make_folder(t, win, name),
            Act::Terminal => open_terminal(t, win),
            Act::Cancel => {
                if let Some(w) = win_mut(t, win) {
                    w.cancel.store(true, Ordering::Release);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_conn(id: i64, name: &str) -> ConnectionConfig {
        ConnectionConfig {
            id: Some(id),
            name: name.into(),
            ssh_enabled: true,
            ssh_host: "app.example.com".into(),
            ssh_username: "deploy".into(),
            ..Default::default()
        }
    }

    #[test]
    fn open_refuses_connections_without_ssh() {
        let mut t = Tabular::new();
        t.connections = vec![ConnectionConfig {
            id: Some(1),
            name: "local".into(),
            ..Default::default()
        }];
        open(&mut t, 1);
        assert!(t.sftp.windows.is_empty());
        open(&mut t, 99);
        assert!(t.sftp.windows.is_empty());
    }

    #[test]
    fn open_reuses_the_window_of_a_connection() {
        let mut t = Tabular::new();
        let conn = ssh_conn(5, "app");
        t.connections = vec![conn.clone()];
        // `open_window` saja: tanpa job, jadi tes tidak menyentuh jaringan.
        assert!(open_window(&mut t, &conn).is_some());
        assert_eq!(t.sftp.windows.len(), 1);
        assert_eq!(t.sftp.windows[0].title, "Files: app");
        t.sftp.windows[0].open = false;
        assert!(open_window(&mut t, &conn).is_none());
        assert_eq!(t.sftp.windows.len(), 1);
        assert!(t.sftp.windows[0].open);
    }

    #[test]
    fn save_back_is_only_offered_for_remote_copies() {
        let mut t = Tabular::new();
        let dir = std::env::temp_dir().join(format!("tabular-sftp-ui-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let local = dir.join("a.txt");
        let _ = std::fs::write(&local, "x");
        let canon = std::fs::canonicalize(&local).unwrap_or(local.clone());
        after_local_save(&mut t, &local);
        assert!(t.sftp.save_back.is_none());
        t.sftp.opened.push(OpenedRemote {
            local: canon.clone(),
            conn_id: 1,
            remote: "/srv/a.txt".into(),
            seen: None,
        });
        after_local_save(&mut t, &local);
        assert_eq!(t.sftp.save_back.as_deref(), Some(canon.as_path()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
