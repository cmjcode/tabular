//! Perintah `sftp -b -`: quoting argumen, parser keluaran `ls -l`/`pwd`, dan
//! runner dengan batas waktu dan pembatalan.
//!
//! Aturan quoting `sftp` (fungsi `makeargv` OpenSSH): argumen dalam tanda
//! kutip ganda boleh berisi spasi, `'` dan `#`; `\` dan `"` di-escape dengan
//! backslash; karakter glob (`*?[`) di dalam kutip dianggap literal. Satu baris
//! batch = satu perintah, jadi nama berisi baris baru tidak bisa dikirim dan
//! ditolak. Nama yang diawali `-` diberi awalan `./` supaya tidak dibaca
//! sebagai flag.

use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::{EntryKind, RemoteEntry, SftpError, args};
use crate::models::structs::ConnectionConfig;

/// Selang pemeriksaan status proses dan bendera batal.
const POLL: Duration = Duration::from_millis(50);
/// Waktu tunggu pembaca stdout/stderr setelah proses keluar.
const READER_GRACE: Duration = Duration::from_secs(5);
/// Batas keluaran yang dibaca per stream (listing 10 000 entri ~ 1 MB).
const MAX_OUTPUT: usize = 32 * 1024 * 1024;

/// Satu perintah batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SftpCmd {
    Pwd,
    /// `ls -lna <dir>`: isi folder.
    List(String),
    /// `ls -lna <file>`: satu entri (untuk cek konflik).
    Stat(String),
    Get {
        remote: String,
        local: String,
    },
    Put {
        local: String,
        remote: String,
    },
    Remove(String),
    RemoveDir(String),
    Mkdir(String),
    Rename {
        from: String,
        to: String,
    },
}

/// Kutip satu argumen path untuk baris batch `sftp`.
pub fn quote_arg(path: &str) -> Result<String, SftpError> {
    if path.is_empty() {
        return Err(SftpError::InvalidName("empty path".to_string()));
    }
    if path.contains(['\n', '\r', '\0']) {
        return Err(SftpError::InvalidName(
            "names with line breaks cannot be used over SFTP".to_string(),
        ));
    }
    let path = if path.starts_with('-') {
        format!("./{path}")
    } else {
        path.to_string()
    };
    let mut out = String::with_capacity(path.len() + 2);
    out.push('"');
    for c in path.chars() {
        if c == '\\' || c == '"' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    Ok(out)
}

/// Satu baris batch untuk `cmd`.
pub fn render_one(cmd: &SftpCmd) -> Result<String, SftpError> {
    Ok(match cmd {
        SftpCmd::Pwd => "pwd".to_string(),
        SftpCmd::List(p) | SftpCmd::Stat(p) => format!("ls -lna {}", quote_arg(p)?),
        SftpCmd::Get { remote, local } => {
            format!("get {} {}", quote_arg(remote)?, quote_arg(local)?)
        }
        SftpCmd::Put { local, remote } => {
            format!("put {} {}", quote_arg(local)?, quote_arg(remote)?)
        }
        SftpCmd::Remove(p) => format!("rm {}", quote_arg(p)?),
        SftpCmd::RemoveDir(p) => format!("rmdir {}", quote_arg(p)?),
        SftpCmd::Mkdir(p) => format!("mkdir {}", quote_arg(p)?),
        SftpCmd::Rename { from, to } => {
            format!("rename {} {}", quote_arg(from)?, quote_arg(to)?)
        }
    })
}

/// Skrip batch lengkap (satu perintah per baris, diakhiri `bye`).
pub fn render(cmds: &[SftpCmd]) -> Result<String, SftpError> {
    let mut out = String::new();
    for cmd in cmds {
        out.push_str(&render_one(cmd)?);
        out.push('\n');
    }
    out.push_str("bye\n");
    Ok(out)
}

/// Token dengan posisi byte akhirnya di baris.
fn tokens(line: &str) -> Vec<(&str, usize)> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push((&line[s..i], i));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push((&line[s..], line.len()));
    }
    out
}

fn is_mode(tok: &str) -> bool {
    let mut chars = tok.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !"-dlcbps".contains(first) {
        return false;
    }
    let perms: Vec<char> = chars.take(9).collect();
    perms.len() == 9 && perms.iter().all(|c| "rwxsStTl-".contains(*c))
}

fn is_month(tok: &str) -> bool {
    tok.len() == 3 && tok.chars().all(|c| c.is_ascii_alphabetic())
}

fn is_iso_date(tok: &str) -> bool {
    let b = tok.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

/// Parse satu baris `ls -l`. Format klien `sftp` (`ls -n`), GNU coreutils,
/// BusyBox, dan macOS (`@`/`+` setelah mode) diterima; juga tanggal ISO
/// (`--time-style=long-iso`). `None` untuk baris yang bukan entri.
pub fn parse_ls_line(line: &str) -> Option<RemoteEntry> {
    let toks = tokens(line);
    if toks.len() < 7 || !is_mode(toks[0].0) {
        return None;
    }
    // mode, link, user, group, size, lalu tanggal.
    toks[1].0.parse::<u64>().ok()?;
    let size = toks[4].0.parse::<u64>().ok()?;
    let (modified, name_from) = if is_iso_date(toks[5].0) {
        let time = toks[6].0;
        if !time.contains(':') {
            return None;
        }
        (format!("{} {}", toks[5].0, time), toks[6].1)
    } else {
        if toks.len() < 9 || !is_month(toks[5].0) {
            return None;
        }
        toks[6].0.parse::<u8>().ok()?;
        let t = toks[7].0;
        let ok = t.contains(':') || (t.len() == 4 && t.chars().all(|c| c.is_ascii_digit()));
        if !ok {
            return None;
        }
        (format!("{} {} {}", toks[5].0, toks[6].0, t), toks[7].1)
    };
    // Tepat satu spasi memisahkan waktu dan nama; spasi lain milik nama.
    let rest = line.get(name_from + 1..)?;
    if rest.is_empty() {
        return None;
    }
    let mode = toks[0].0.to_string();
    let kind = match mode.chars().next() {
        Some('d') => EntryKind::Dir,
        Some('l') => EntryKind::Link,
        Some('-') => EntryKind::File,
        _ => EntryKind::Other,
    };
    let (name, link_target) = match (kind, rest.split_once(" -> ")) {
        (EntryKind::Link, Some((n, target))) => (n.to_string(), Some(target.to_string())),
        _ => (rest.to_string(), None),
    };
    // `ls` pada path file absolut mencetak path lengkap; yang dipakai namanya.
    let name = if name.contains('/') && name.len() > 1 {
        super::file_name_remote(&name).to_string()
    } else {
        name
    };
    Some(RemoteEntry {
        name,
        kind,
        size,
        modified,
        mode,
        link_target,
    })
}

/// Semua entri di keluaran `ls -l`, tanpa `.`/`..`, baris gema `sftp>`, dan
/// baris lain yang bukan entri.
pub fn parse_ls(out: &str) -> Vec<RemoteEntry> {
    out.lines()
        .filter(|l| !l.starts_with("sftp>"))
        .filter_map(parse_ls_line)
        .filter(|e| e.name != "." && e.name != "..")
        .collect()
}

/// Folder dari keluaran `pwd` (`Remote working directory: /home/u`).
pub fn parse_pwd(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        l.trim()
            .strip_prefix("Remote working directory:")
            .map(|p| p.trim().to_string())
            .filter(|p| p.starts_with('/'))
    })
}

/// Ringkas stderr `sftp`/`ssh` menjadi pesan untuk user: baris peringatan
/// host key dibuang, paling banyak tiga baris terakhir.
pub fn error_message(stderr: &str, program: &str, code: Option<i32>) -> String {
    if program == "sshpass" {
        // Kode keluar `sshpass`: 5 = password salah, 6 = host key belum dikenal.
        match code {
            Some(5) => return "The SSH server rejected the password".to_string(),
            Some(6) => {
                return "The SSH host key is not known yet. Connect once with ssh in a terminal, or allow unknown host keys in Edit Connection".to_string();
            }
            _ => {}
        }
    }
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .filter(|l| !l.starts_with("Warning: Permanently added"))
        .collect();
    if lines.is_empty() {
        return match code {
            Some(c) => format!("sftp exited with status {c}"),
            None => "sftp was stopped".to_string(),
        };
    }
    let from = lines.len().saturating_sub(3);
    lines[from..].join("\n")
}

/// Matikan proses dan anak-anaknya: SIGTERM ke grup (`sshpass` meneruskannya
/// ke `sftp`, `sftp` mematikan `ssh`), lalu SIGKILL bila belum keluar. Selalu
/// di-reap.
fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        let pid = child.id() as libc::pid_t;
        // SAFETY: kill(2) dengan pid negatif mengirim sinyal ke grup proses
        // milik anak ini (dibuat dengan `process_group(0)`); tidak ada memori
        // yang disentuh.
        unsafe {
            libc::kill(-pid, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(POLL);
        }
        // SAFETY: sama seperti di atas.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Baca stream sampai EOF di thread sendiri (hasil lewat channel).
fn reader<R: Read + Send + 'static>(stream: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stream {
            let _ = s.take(MAX_OUTPUT as u64).read_to_end(&mut buf);
        }
        let _ = tx.send(buf);
    });
    rx
}

/// Jalankan `cmds` dalam satu sesi `sftp -b -`. Mengembalikan stdout bila
/// semua perintah berhasil (mode batch berhenti di perintah pertama yang
/// gagal). Proses dimatikan saat `timeout` lewat atau `cancel` diset.
pub fn run_batch(
    conn: &ConnectionConfig,
    cmds: &[SftpCmd],
    timeout: Duration,
    cancel: &AtomicBool,
) -> Result<String, SftpError> {
    let script = render(cmds)?;
    let prog = args::sftp_program(conn)?;
    let mut command = Command::new(&prog.program);
    command
        .args(&prog.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in &prog.env {
        command.env(k, v);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut child = command.spawn().map_err(|e| SftpError::Spawn {
        program: prog.program.clone(),
        reason: if e.kind() == std::io::ErrorKind::NotFound {
            if prog.program == "sshpass" {
                "sshpass is not installed (needed for SSH password authentication)".to_string()
            } else {
                format!("{} is not installed or not on PATH", prog.program)
            }
        } else {
            e.to_string()
        },
    })?;
    log::debug!(
        "[SFTP] batch of {} command(s) via {}",
        cmds.len(),
        prog.program
    );
    let out_rx = reader(child.stdout.take());
    let err_rx = reader(child.stderr.take());
    if let Some(mut stdin) = child.stdin.take() {
        // Skrip kecil (beberapa baris); pipa yang ditutup lebih awal berarti
        // sftp sudah keluar, dan galatnya ada di stderr.
        let _ = stdin.write_all(script.as_bytes());
    }

    let started = Instant::now();
    let status = loop {
        if cancel.load(Ordering::Acquire) {
            kill_tree(&mut child);
            return Err(SftpError::Cancelled);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => {
                kill_tree(&mut child);
                return Err(SftpError::Io(e.to_string()));
            }
        }
        if started.elapsed() >= timeout {
            kill_tree(&mut child);
            return Err(SftpError::Timeout(timeout.as_secs()));
        }
        std::thread::sleep(POLL);
    };
    let stdout = out_rx.recv_timeout(READER_GRACE).unwrap_or_default();
    let stderr = err_rx.recv_timeout(READER_GRACE).unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout).into_owned();
    if status.success() {
        Ok(stdout)
    } else {
        let stderr = String::from_utf8_lossy(&stderr);
        Err(SftpError::Failed(error_message(
            &stderr,
            &prog.program,
            status.code(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_spaces_quotes_and_leading_dash() {
        assert_eq!(quote_arg("/a b/c.txt").unwrap(), "\"/a b/c.txt\"");
        assert_eq!(
            quote_arg("/x/say \"hi\".txt").unwrap(),
            "\"/x/say \\\"hi\\\".txt\""
        );
        assert_eq!(quote_arg("/x/it's #1").unwrap(), "\"/x/it's #1\"");
        assert_eq!(quote_arg("a\\b").unwrap(), "\"a\\\\b\"");
        assert_eq!(quote_arg("-rf").unwrap(), "\"./-rf\"");
        assert_eq!(quote_arg("/tmp/*.log").unwrap(), "\"/tmp/*.log\"");
        assert_eq!(
            render(&[SftpCmd::Rename {
                from: "/a b".into(),
                to: "/c\"d".into()
            }])
            .unwrap(),
            "rename \"/a b\" \"/c\\\"d\"\nbye\n"
        );
    }

    #[test]
    fn refuses_newlines_in_names() {
        assert!(matches!(
            quote_arg("/x/two\nlines"),
            Err(SftpError::InvalidName(_))
        ));
        assert!(matches!(quote_arg(""), Err(SftpError::InvalidName(_))));
        assert!(render(&[SftpCmd::Remove("/a\rb".into())]).is_err());
    }

    #[test]
    fn parses_client_ls_format() {
        // Format `ls_file` milik klien sftp (`ls -n`).
        let out = "sftp> ls -lna \"/home/u\"\n\
drwxr-xr-x    5 1000     1000         4096 Dec 18 10:00 .\n\
drwxr-xr-x    3 0        0            4096 Jan  3  2024 ..\n\
-rw-r--r--    1 1000     1000          123 Dec 18 10:00 notes.txt\n\
-rw-r--r--    1 1000     1000            0 Jan  3  2024  leading space.txt\n\
drwxr-xr-x    2 1000     1000         4096 Nov  1 09:15 my dir\n\
lrwxrwxrwx    1 1000     1000           11 Nov  1 09:15 current\n";
        let e = parse_ls(out);
        assert_eq!(e.len(), 4, "{e:?}");
        assert_eq!(e[0].name, "notes.txt");
        assert_eq!(e[0].size, 123);
        assert_eq!(e[0].modified, "Dec 18 10:00");
        assert_eq!(e[0].kind, EntryKind::File);
        assert_eq!(e[1].name, " leading space.txt");
        assert_eq!(e[1].modified, "Jan 3 2024");
        assert_eq!(e[2].name, "my dir");
        assert!(e[2].is_dir());
        assert_eq!(e[3].kind, EntryKind::Link);
    }

    #[test]
    fn parses_gnu_busybox_and_macos_longnames() {
        let gnu = "-rw-r--r-- 1 deploy deploy 2048 Dec 18 10:00 app.log";
        let busybox = "-rw-r--r--    1 root     root          2048 Dec 18 10:00 app.log";
        let mac = "-rw-r--r--@ 1 user  staff  2048 Dec 18 10:00 app.log";
        let acl = "drwxr-xr-x+ 3 user  staff  96 Dec 18 10:00 shared";
        let iso = "-rw-r--r-- 1 deploy deploy 2048 2026-12-18 10:00 app.log";
        let link = "lrwxrwxrwx 1 root root 7 Dec 18 10:00 bin -> usr/bin";
        for line in [gnu, busybox, mac] {
            let e = parse_ls_line(line).unwrap_or_else(|| panic!("{line}"));
            assert_eq!(e.name, "app.log");
            assert_eq!(e.size, 2048);
        }
        assert!(parse_ls_line(acl).is_some_and(|e| e.is_dir() && e.name == "shared"));
        let e = parse_ls_line(iso).unwrap();
        assert_eq!(e.modified, "2026-12-18 10:00");
        assert_eq!(e.name, "app.log");
        let l = parse_ls_line(link).unwrap();
        assert_eq!(l.name, "bin");
        assert_eq!(l.link_target.as_deref(), Some("usr/bin"));
        // Path lengkap (ls pada satu file) menjadi nama saja.
        let full = "-rw-r--r--    1 1000 1000 5 Dec 18 10:00 /home/u/a b.txt";
        assert_eq!(parse_ls_line(full).unwrap().name, "a b.txt");
    }

    #[test]
    fn skips_dot_entries_and_echo_lines() {
        let out = "sftp> ls -lna \"/\"\nCan't ls: \"/x\" not found\ntotal 8\n";
        assert!(parse_ls(out).is_empty());
        assert!(parse_ls_line("-rw-r--r-- 1 a b notanumber Dec 18 10:00 x").is_none());
    }

    #[test]
    fn parses_pwd_output() {
        let out = "sftp> pwd\nRemote working directory: /home/deploy\n";
        assert_eq!(parse_pwd(out).as_deref(), Some("/home/deploy"));
        assert_eq!(parse_pwd("sftp> pwd\n"), None);
    }

    #[test]
    fn error_messages_drop_host_key_warnings() {
        let err = "Warning: Permanently added 'x' (ED25519) to the list of known hosts.\n\
remote open(\"/x\"): No such file or directory\n";
        assert_eq!(
            error_message(err, "sftp", Some(1)),
            "remote open(\"/x\"): No such file or directory"
        );
        assert_eq!(
            error_message("", "sshpass", Some(5)),
            "The SSH server rejected the password"
        );
        assert_eq!(
            error_message("", "sftp", Some(255)),
            "sftp exited with status 255"
        );
    }
}
