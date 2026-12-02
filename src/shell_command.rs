//! Pasang/lepas perintah `tabular` di PATH (seperti "Shell Command: Install
//! 'code' command in PATH" di VS Code).
//!
//! Di macOS binary CLI berada di dalam bundle (`Tabular.app/Contents/MacOS/tabular`),
//! sehingga tidak bisa dipanggil dari terminal tanpa symlink. Modul ini membuat
//! symlink ke binary yang sedang berjalan:
//! - macOS: `/opt/homebrew/bin` bila ada dan bisa ditulis (tanpa minta admin),
//!   selain itu `/usr/local/bin` (minta hak admin lewat `osascript` bila perlu).
//! - Linux: `~/.local/bin` (AppImage memakai path dari `$APPIMAGE`).
//!
//! Hanya symlink yang dikenali sebagai milik Tabular yang diganti atau dihapus;
//! file lain bernama `tabular` (mis. formula Homebrew) tidak pernah disentuh.
//! Modul ini headless: tidak bergantung pada `window_egui`, dan semua operasi
//! yang bisa memblokir (dialog admin) dijalankan pemanggil di thread latar.

use std::io;
use std::path::{Path, PathBuf};

/// Platform yang didukung fitur ini.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", target_os = "linux"));

/// Nama perintah di PATH.
pub const LINK_NAME: &str = "tabular";

/// Jenis entri `tabular` yang ditemukan di salah satu direktori kandidat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    /// Symlink milik Tabular yang menunjuk ke binary yang sedang berjalan.
    Current,
    /// Symlink milik Tabular yang menunjuk ke lokasi lain (aplikasi dipindah,
    /// salinan lain, atau target sudah tidak ada).
    Stale {
        target: PathBuf,
        target_exists: bool,
    },
    /// File atau symlink lain yang bukan milik Tabular; tidak disentuh.
    Foreign,
}

/// Satu entri `tabular` di direktori kandidat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkEntry {
    pub path: PathBuf,
    pub kind: LinkKind,
}

/// Status instalasi perintah `tabular`.
#[derive(Debug, Clone)]
pub struct Status {
    /// Binary yang akan dituju symlink, atau alasan tidak bisa dipasang.
    pub binary: Result<PathBuf, String>,
    /// Entri yang ditemukan, urut sesuai prioritas direktori.
    pub entries: Vec<LinkEntry>,
    /// Lokasi symlink baru bila dipasang sekarang.
    pub install_path: Option<PathBuf>,
    /// Direktori `install_path` tidak ada di `$PATH` proses ini (hanya
    /// dilaporkan di Linux; PATH aplikasi GUI macOS tidak mewakili shell).
    pub install_dir_not_on_path: bool,
}

impl Status {
    /// Symlink yang menunjuk ke binary ini.
    pub fn current(&self) -> Option<&LinkEntry> {
        self.entries.iter().find(|e| e.kind == LinkKind::Current)
    }

    /// Symlink milik Tabular yang perlu diarahkan ulang.
    pub fn stale(&self) -> impl Iterator<Item = &LinkEntry> {
        self.entries
            .iter()
            .filter(|e| matches!(e.kind, LinkKind::Stale { .. }))
    }

    pub fn has_stale(&self) -> bool {
        self.stale().next().is_some()
    }

    /// Ada symlink milik Tabular (baru atau basi) yang bisa dilepas.
    pub fn has_owned(&self) -> bool {
        self.entries.iter().any(|e| e.kind != LinkKind::Foreign)
    }
}

/// Hasil operasi pasang/lepas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Berhasil; pesan untuk user.
    Done(String),
    /// User membatalkan dialog hak admin.
    Cancelled,
}

/// Lokasi yang dipakai untuk pemeriksaan dan operasi (bisa diganti di test).
#[derive(Debug, Clone)]
pub struct Layout {
    /// Direktori kandidat, urut prioritas.
    pub dirs: Vec<PathBuf>,
    /// Boleh minta hak admin bila direktori tidak bisa ditulis.
    pub allow_elevation: bool,
}

impl Layout {
    /// Layout untuk platform ini.
    pub fn system() -> Self {
        #[cfg(target_os = "macos")]
        {
            Layout {
                dirs: vec![
                    PathBuf::from("/opt/homebrew/bin"),
                    PathBuf::from("/usr/local/bin"),
                ],
                allow_elevation: true,
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let mut dirs = Vec::new();
            if let Some(home) = dirs::home_dir() {
                dirs.push(home.join(".local").join("bin"));
            }
            dirs.push(PathBuf::from("/usr/local/bin"));
            Layout {
                dirs,
                allow_elevation: false,
            }
        }
    }

    /// Direktori tempat symlink baru dibuat: kandidat pertama yang ada dan
    /// bisa ditulis; bila tidak ada, kandidat yang boleh dibuat/di-elevasi.
    fn install_dir(&self) -> Option<PathBuf> {
        if let Some(d) = self.dirs.iter().find(|d| d.is_dir() && dir_writable(d)) {
            return Some(d.clone());
        }
        if self.allow_elevation {
            // macOS: /usr/local/bin (kandidat terakhir) dibuat dengan hak admin.
            return self.dirs.last().cloned();
        }
        // Linux: ~/.local/bin bisa dibuat tanpa hak admin.
        self.dirs.first().cloned()
    }
}

/// Binary yang sedang berjalan, dalam bentuk yang layak dituju symlink.
pub fn current_binary() -> Result<PathBuf, String> {
    // AppImage: current_exe() berada di mount sementara; path aslinya di $APPIMAGE.
    #[cfg(target_os = "linux")]
    if let Some(p) = std::env::var_os("APPIMAGE").map(PathBuf::from)
        && p.is_file()
    {
        return Ok(p);
    }
    let exe = crate::auto_updater::install_exe_path()
        .ok_or_else(|| "Cannot find the Tabular executable.".to_string())?;
    validate_binary(&exe)?;
    Ok(exe)
}

/// Tolak lokasi yang tidak permanen (App Translocation, DMG yang di-mount).
fn validate_binary(exe: &Path) -> Result<(), String> {
    let s = exe.to_string_lossy();
    if s.contains("/AppTranslocation/") || s.starts_with("/Volumes/") {
        return Err(
            "Tabular is running from a temporary location. Move Tabular.app to the Applications folder, open it from there, and try again."
                .to_string(),
        );
    }
    Ok(())
}

/// Status untuk binary yang sedang berjalan dan layout sistem.
pub fn status() -> Status {
    status_with(current_binary(), &Layout::system())
}

/// Status untuk binary dan layout tertentu.
pub fn status_with(binary: Result<PathBuf, String>, layout: &Layout) -> Status {
    let entries = layout
        .dirs
        .iter()
        .filter_map(|d| inspect(&d.join(LINK_NAME), binary.as_ref().ok()))
        .collect();
    let install_path = layout.install_dir().map(|d| d.join(LINK_NAME));
    let install_dir_not_on_path = cfg!(target_os = "linux")
        && install_path
            .as_ref()
            .and_then(|p| p.parent())
            .is_some_and(|d| !dir_on_path(d));
    Status {
        binary,
        entries,
        install_path,
        install_dir_not_on_path,
    }
}

/// Periksa satu path `.../tabular`. `None` bila tidak ada.
fn inspect(path: &Path, binary: Option<&PathBuf>) -> Option<LinkEntry> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_symlink() {
        return Some(LinkEntry {
            path: path.to_path_buf(),
            kind: LinkKind::Foreign,
        });
    }
    let raw = std::fs::read_link(path).ok()?;
    // Target relatif diartikan terhadap direktori symlink.
    let target = match path.parent() {
        Some(dir) if raw.is_relative() => dir.join(&raw),
        _ => raw,
    };
    let points_to_binary = binary.is_some_and(|b| same_file(&target, b));
    let kind = if points_to_binary {
        LinkKind::Current
    } else if is_tabular_target(&target) {
        LinkKind::Stale {
            target_exists: target.exists(),
            target,
        }
    } else {
        LinkKind::Foreign
    };
    Some(LinkEntry {
        path: path.to_path_buf(),
        kind,
    })
}

/// Target symlink yang dibuat Tabular: nama file mengandung "tabular" dan
/// bukan hasil package manager (Homebrew Cellar, Nix store).
fn is_tabular_target(target: &Path) -> bool {
    let s = target.to_string_lossy();
    if s.contains("/Cellar/") || s.contains("/nix/store/") {
        return false;
    }
    target
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().contains("tabular"))
        .unwrap_or(false)
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn dir_on_path(dir: &Path) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| same_file(&d, dir)))
        .unwrap_or(false)
}

/// Uji tulis dengan membuat file sementara (tanpa bergantung pada libc).
fn dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".tabular-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Satu langkah perubahan sistem berkas.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    /// Buat atau ganti symlink `link` → `target` (membuat direktori induk).
    Link { link: PathBuf, target: PathBuf },
    /// Hapus symlink `link`.
    Remove { link: PathBuf },
}

/// Pasang perintah `tabular`, atau arahkan ulang symlink yang basi.
pub fn install() -> Result<Outcome, String> {
    install_with(&status(), &Layout::system())
}

pub fn install_with(status: &Status, layout: &Layout) -> Result<Outcome, String> {
    let binary = status.binary.clone()?;
    let mut ops: Vec<Op> = status
        .stale()
        .map(|e| Op::Link {
            link: e.path.clone(),
            target: binary.clone(),
        })
        .collect();
    let link_path = if let Some(cur) = status.current() {
        cur.path.clone()
    } else if let Some(first) = status.stale().next() {
        first.path.clone()
    } else {
        let path = status
            .install_path
            .clone()
            .ok_or_else(|| "No folder is available for the command.".to_string())?;
        if status
            .entries
            .iter()
            .any(|e| e.path == path && e.kind == LinkKind::Foreign)
        {
            return Err(format!(
                "{} already exists and was not created by Tabular. Remove it first, then try again.",
                path.display()
            ));
        }
        ops.push(Op::Link {
            link: path.clone(),
            target: binary.clone(),
        });
        path
    };
    if ops.is_empty() {
        return Ok(Outcome::Done(format!(
            "The 'tabular' command is already installed at {}.",
            link_path.display()
        )));
    }
    if run_ops(&ops, layout)? == Outcome::Cancelled {
        return Ok(Outcome::Cancelled);
    }
    Ok(Outcome::Done(format!(
        "Installed the 'tabular' command at {}. Open a new terminal window to use it.",
        link_path.display()
    )))
}

/// Lepas semua symlink milik Tabular.
pub fn uninstall() -> Result<Outcome, String> {
    uninstall_with(&status(), &Layout::system())
}

pub fn uninstall_with(status: &Status, layout: &Layout) -> Result<Outcome, String> {
    let ops: Vec<Op> = status
        .entries
        .iter()
        .filter(|e| e.kind != LinkKind::Foreign)
        .map(|e| Op::Remove {
            link: e.path.clone(),
        })
        .collect();
    if ops.is_empty() {
        return Ok(Outcome::Done(
            "The 'tabular' command is not installed.".to_string(),
        ));
    }
    if run_ops(&ops, layout)? == Outcome::Cancelled {
        return Ok(Outcome::Cancelled);
    }
    Ok(Outcome::Done(
        "Removed the 'tabular' command from PATH.".to_string(),
    ))
}

/// Perbaikan diam-diam saat startup: arahkan ulang symlink milik Tabular yang
/// targetnya sudah tidak ada (aplikasi dipindah), hanya bila tidak perlu hak
/// admin dan binary ini berada di dalam bundle `.app` (bukan build dev).
/// Mengembalikan symlink yang diperbaiki.
pub fn repair_dangling_links() -> Vec<PathBuf> {
    let Ok(binary) = current_binary() else {
        return Vec::new();
    };
    if cfg!(target_os = "macos") && !binary.to_string_lossy().contains(".app/Contents/MacOS/") {
        return Vec::new();
    }
    let layout = Layout {
        allow_elevation: false,
        ..Layout::system()
    };
    repair_dangling_with(&status_with(Ok(binary), &layout))
}

fn repair_dangling_with(status: &Status) -> Vec<PathBuf> {
    let Ok(binary) = &status.binary else {
        return Vec::new();
    };
    let mut fixed = Vec::new();
    for e in status.stale() {
        if let LinkKind::Stale {
            target_exists: false,
            ..
        } = e.kind
        {
            let op = Op::Link {
                link: e.path.clone(),
                target: binary.clone(),
            };
            match apply_direct(&op) {
                Ok(()) => fixed.push(e.path.clone()),
                Err(err) => log::debug!("[SHELL_CMD] cannot repair {}: {err}", e.path.display()),
            }
        }
    }
    fixed
}

/// Jalankan langkah-langkah; langkah yang ditolak karena izin dikumpulkan
/// dan dijalankan sekaligus dengan hak admin (macOS).
fn run_ops(ops: &[Op], layout: &Layout) -> Result<Outcome, String> {
    let mut denied = Vec::new();
    for op in ops {
        match apply_direct(op) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => denied.push(op.clone()),
            Err(e) => return Err(format!("{}: {e}", op_path(op).display())),
        }
    }
    if denied.is_empty() {
        return Ok(Outcome::Done(String::new()));
    }
    if !layout.allow_elevation {
        return Err(format!(
            "Permission denied for {}.",
            op_path(&denied[0]).display()
        ));
    }
    run_elevated(&denied)
}

fn op_path(op: &Op) -> &Path {
    match op {
        Op::Link { link, .. } | Op::Remove { link } => link,
    }
}

/// Jalankan satu langkah tanpa hak tambahan.
fn apply_direct(op: &Op) -> io::Result<()> {
    match op {
        Op::Link { link, target } => {
            let dir = link
                .parent()
                .ok_or_else(|| io::Error::other("invalid link path"))?;
            std::fs::create_dir_all(dir)?;
            make_symlink(link, target)
        }
        Op::Remove { link } => match std::fs::remove_file(link) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        },
    }
}

/// Buat symlink secara atomik: tulis ke nama sementara lalu rename menimpa.
#[cfg(unix)]
fn make_symlink(link: &Path, target: &Path) -> io::Result<()> {
    let tmp = link.with_file_name(format!(".{LINK_NAME}.tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)?;
    if let Err(e) = std::fs::rename(&tmp, link) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(not(unix))]
fn make_symlink(_link: &Path, _target: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "symlinks are not supported on this platform",
    ))
}

/// Kutip untuk `/bin/sh` dengan tanda kutip tunggal.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Skrip shell untuk langkah yang perlu hak admin.
fn elevated_script(ops: &[Op]) -> String {
    ops.iter()
        .map(|op| match op {
            Op::Link { link, target } => {
                let dir = link.parent().unwrap_or(Path::new("/"));
                format!(
                    "mkdir -p {} && ln -sfn {} {}",
                    sh_quote(&dir.to_string_lossy()),
                    sh_quote(&target.to_string_lossy()),
                    sh_quote(&link.to_string_lossy())
                )
            }
            Op::Remove { link } => format!("rm -f {}", sh_quote(&link.to_string_lossy())),
        })
        .collect::<Vec<_>>()
        .join(" && ")
}

/// Kutip untuk string AppleScript.
fn applescript_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Jalankan skrip dengan hak admin lewat dialog sistem macOS (memblokir
/// sampai user menjawab; panggil dari thread latar).
#[cfg(target_os = "macos")]
fn run_elevated(ops: &[Op]) -> Result<Outcome, String> {
    let script = format!(
        "do shell script {} with prompt {} with administrator privileges",
        applescript_quote(&elevated_script(ops)),
        applescript_quote("Tabular wants to install or remove the 'tabular' command line tool.")
    );
    let out = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map_err(|e| format!("Cannot ask for administrator rights: {e}"))?;
    if out.status.success() {
        return Ok(Outcome::Done(String::new()));
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    // -128 = "User canceled."
    if stderr.contains("-128") {
        return Ok(Outcome::Cancelled);
    }
    Err(format!("Administrator command failed: {}", stderr.trim()))
}

#[cfg(not(target_os = "macos"))]
fn run_elevated(ops: &[Op]) -> Result<Outcome, String> {
    let _ = (elevated_script(ops), applescript_quote(""));
    Err("Administrator rights are required; run the command manually with sudo.".to_string())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Direktori sementara unik yang dihapus saat drop.
    struct Scratch(PathBuf);
    impl Scratch {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!(
                "tabular-shellcmd-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&p).expect("scratch dir");
            Scratch(p)
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn fake_binary(root: &Path, app: &str) -> PathBuf {
        let dir = root.join(format!("{app}.app/Contents/MacOS"));
        std::fs::create_dir_all(&dir).expect("bundle dir");
        let bin = dir.join("tabular");
        std::fs::write(&bin, b"#!/bin/sh\n").expect("binary");
        bin
    }

    fn layout(root: &Path) -> Layout {
        Layout {
            dirs: vec![root.join("brew/bin"), root.join("local/bin")],
            allow_elevation: false,
        }
    }

    #[test]
    fn install_creates_link_in_first_writable_dir_and_uninstall_removes_it() {
        let s = Scratch::new("install");
        let bin = fake_binary(&s.0, "Tabular");
        std::fs::create_dir_all(s.0.join("brew/bin")).unwrap();
        let lay = layout(&s.0);

        let st = status_with(Ok(bin.clone()), &lay);
        assert!(st.current().is_none());
        assert_eq!(st.install_path, Some(s.0.join("brew/bin/tabular")));

        let out = install_with(&st, &lay).expect("install");
        assert!(matches!(out, Outcome::Done(_)));
        let st = status_with(Ok(bin.clone()), &lay);
        assert_eq!(
            st.current().map(|e| e.path.clone()),
            Some(s.0.join("brew/bin/tabular"))
        );

        uninstall_with(&st, &lay).expect("uninstall");
        let st = status_with(Ok(bin), &lay);
        assert!(st.entries.is_empty());
    }

    #[test]
    fn install_falls_back_to_first_dir_when_none_exists() {
        let s = Scratch::new("fallback");
        let bin = fake_binary(&s.0, "Tabular");
        let lay = layout(&s.0);
        let st = status_with(Ok(bin), &lay);
        assert_eq!(st.install_path, Some(s.0.join("brew/bin/tabular")));
        install_with(&st, &lay).expect("install creates the folder");
        assert!(s.0.join("brew/bin/tabular").exists());
    }

    #[test]
    fn moved_app_leaves_a_stale_link_that_install_and_repair_repoint() {
        let s = Scratch::new("stale");
        let old = fake_binary(&s.0, "Old/Tabular");
        let new = fake_binary(&s.0, "New/Tabular");
        let lay = layout(&s.0);
        std::fs::create_dir_all(s.0.join("local/bin")).unwrap();
        std::os::unix::fs::symlink(&old, s.0.join("local/bin/tabular")).unwrap();

        // Target lama masih ada: basi tapi bukan dangling, repair tidak menyentuh.
        let st = status_with(Ok(new.clone()), &lay);
        assert!(st.has_stale());
        assert!(repair_dangling_with(&st).is_empty());

        // Aplikasi lama dihapus: repair mengarahkan ulang.
        std::fs::remove_dir_all(s.0.join("Old")).unwrap();
        let st = status_with(Ok(new.clone()), &lay);
        assert!(matches!(
            st.stale().next().map(|e| &e.kind),
            Some(LinkKind::Stale {
                target_exists: false,
                ..
            })
        ));
        assert_eq!(
            repair_dangling_with(&st),
            vec![s.0.join("local/bin/tabular")]
        );
        let st = status_with(Ok(new), &lay);
        assert!(st.current().is_some());
        assert!(!st.has_stale());
    }

    #[test]
    fn foreign_files_are_never_replaced_or_removed() {
        let s = Scratch::new("foreign");
        let bin = fake_binary(&s.0, "Tabular");
        let lay = layout(&s.0);
        std::fs::create_dir_all(s.0.join("brew/bin")).unwrap();
        let foreign = s.0.join("brew/bin/tabular");
        std::fs::write(&foreign, b"other tool").unwrap();

        let st = status_with(Ok(bin), &lay);
        assert_eq!(st.entries[0].kind, LinkKind::Foreign);
        assert!(!st.has_owned());
        let err = install_with(&st, &lay).expect_err("must refuse");
        assert!(err.contains("not created by Tabular"));
        uninstall_with(&st, &lay).expect("nothing to remove");
        assert_eq!(std::fs::read(&foreign).unwrap(), b"other tool");
    }

    #[test]
    fn homebrew_cellar_links_are_foreign() {
        assert!(!is_tabular_target(Path::new(
            "/opt/homebrew/Cellar/tabular/1.0/bin/tabular"
        )));
        assert!(is_tabular_target(Path::new(
            "/Applications/Tabular.app/Contents/MacOS/tabular"
        )));
        assert!(!is_tabular_target(Path::new("/usr/bin/python3")));
    }

    #[test]
    fn temporary_locations_are_rejected() {
        assert!(
            validate_binary(Path::new(
                "/private/var/folders/x/AppTranslocation/ABC/d/Tabular.app/Contents/MacOS/tabular"
            ))
            .is_err()
        );
        assert!(
            validate_binary(Path::new(
                "/Volumes/Tabular/Tabular.app/Contents/MacOS/tabular"
            ))
            .is_err()
        );
        assert!(
            validate_binary(Path::new(
                "/Applications/Tabular.app/Contents/MacOS/tabular"
            ))
            .is_ok()
        );
    }

    #[test]
    fn elevated_script_quotes_paths() {
        let ops = vec![
            Op::Link {
                link: PathBuf::from("/usr/local/bin/tabular"),
                target: PathBuf::from("/Users/a b/It's/Tabular.app/Contents/MacOS/tabular"),
            },
            Op::Remove {
                link: PathBuf::from("/opt/homebrew/bin/tabular"),
            },
        ];
        assert_eq!(
            elevated_script(&ops),
            "mkdir -p '/usr/local/bin' && ln -sfn '/Users/a b/It'\\''s/Tabular.app/Contents/MacOS/tabular' '/usr/local/bin/tabular' && rm -f '/opt/homebrew/bin/tabular'"
        );
        assert_eq!(applescript_quote(r#"a"b\c"#), r#""a\"b\\c""#);
    }
}
