//! Password database dari perintah eksternal: 1Password (`op read …`),
//! HashiCorp Vault (`vault kv get -field=password …`), token IAM AWS RDS
//! (`aws rds generate-db-auth-token …`), atau skrip apa pun yang mencetak
//! password ke stdout.
//!
//! Perintah disimpan di profil kredensial (`CredentialProfile::password_command`)
//! dan disalin ke `ConnectionConfig::password_command` oleh
//! `connection_profiles::apply_profiles`. Perintah dijalankan saat pool dibuat
//! (`connection::pool::create_connection_pool_for_config`), bukan saat koneksi
//! dimuat, supaya `op` tidak meminta sidik jari setiap daftar koneksi dimuat.
//!
//! Hasilnya hanya ada di memori: di-cache per perintah selama [`CACHE_TTL`]
//! (token IAM berlaku 15 menit), tidak pernah ditulis ke disk, log, atau
//! pesan error. Pesan error memuat stderr perintah yang dipotong, karena
//! perintah seperti `op` menulis alasan gagalnya di sana.

use crate::models::structs::ConnectionConfig;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Lama hasil perintah dipakai ulang. Lebih pendek dari umur token IAM RDS.
pub const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
/// Batas waktu satu perintah; `op` bisa menunggu konfirmasi biometrik.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Stdout lebih besar dari ini bukan password.
const MAX_OUTPUT: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CredentialCommandError {
    #[error("The password command could not start: {0}")]
    Spawn(String),
    #[error("The password command did not finish within {0} seconds")]
    Timeout(u64),
    #[error("The password command failed ({status}): {stderr}")]
    Failed { status: String, stderr: String },
    #[error("The password command printed nothing")]
    Empty,
    #[error("The password command printed more than 64 KB; expected a single password")]
    TooLong,
    #[error("Password commands are not available on this platform")]
    Unsupported,
}

static CACHE: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);

fn cached(command: &str) -> Option<String> {
    let guard = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (value, at) = guard.as_ref()?.get(command)?;
    (at.elapsed() < CACHE_TTL).then(|| value.clone())
}

fn remember(command: &str, value: &str) {
    let mut guard = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .get_or_insert_with(HashMap::new)
        .insert(command.to_string(), (value.to_string(), Instant::now()));
}

/// Lupakan hasil cache, mis. setelah login gagal (password sudah diputar) atau
/// profil diubah. `None` mengosongkan semuanya.
pub fn forget(command: Option<&str>) {
    let mut guard = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match (guard.as_mut(), command) {
        (Some(map), Some(cmd)) => {
            map.remove(cmd);
        }
        (Some(map), None) => map.clear(),
        (None, _) => {}
    }
}

/// Ambil password dari stdout: satu baris akhir (`\n` / `\r\n`) dibuang, spasi
/// lain dipertahankan karena bisa bagian dari password.
pub fn password_from_stdout(stdout: &[u8]) -> Result<String, CredentialCommandError> {
    if stdout.len() > MAX_OUTPUT {
        return Err(CredentialCommandError::TooLong);
    }
    let text = String::from_utf8_lossy(stdout);
    let trimmed = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    if trimmed.trim().is_empty() {
        return Err(CredentialCommandError::Empty);
    }
    Ok(trimmed.to_string())
}

/// Stderr untuk pesan error: dipotong dan satu baris.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn stderr_summary(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(300).collect();
    if short.is_empty() {
        "no error output".to_string()
    } else {
        short
    }
}

/// Jalankan `command` lewat shell sistem dan kembalikan password-nya.
/// Memblokir thread: panggil dari `spawn_blocking`.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub fn run_blocking(command: &str, timeout: Duration) -> Result<String, CredentialCommandError> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(command);
        c
    } else {
        let mut c = Command::new("sh");
        c.arg("-c").arg(command);
        c
    };
    // Aplikasi GUI macOS tidak mewarisi PATH shell: `op`, `aws`, `vault` dari
    // Homebrew baru ketemu dengan PATH yang ditambah.
    cmd.env("PATH", crate::agent::harness::augmented_path());
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| CredentialCommandError::Spawn(e.to_string()))?;

    // Pipe dibaca di thread sendiri agar output besar tidak mengunci child.
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stdout.as_mut() {
            let _ = s.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut buf);
        }
        buf
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(s) = stderr.as_mut() {
            let _ = s.take(16 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CredentialCommandError::Timeout(timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(e) => return Err(CredentialCommandError::Spawn(e.to_string())),
        }
    };
    let out = out_reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if !status.success() {
        return Err(CredentialCommandError::Failed {
            status: status.to_string(),
            stderr: stderr_summary(&err),
        });
    }
    password_from_stdout(&out)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub fn run_blocking(_command: &str, _timeout: Duration) -> Result<String, CredentialCommandError> {
    Err(CredentialCommandError::Unsupported)
}

/// Password untuk perintah ini: dari cache bila masih segar, selain itu
/// jalankan perintahnya di thread blocking.
pub async fn password_for(command: &str) -> Result<String, CredentialCommandError> {
    let command = command.trim();
    if let Some(value) = cached(command) {
        return Ok(value);
    }
    let owned = command.to_string();
    let value = tokio::task::spawn_blocking(move || run_blocking(&owned, COMMAND_TIMEOUT))
        .await
        .map_err(|e| CredentialCommandError::Spawn(e.to_string()))??;
    remember(command, &value);
    Ok(value)
}

/// Salinan config dengan password dari perintah, atau `None` bila koneksi
/// tidak memakai perintah password.
pub async fn resolve(cfg: &ConnectionConfig) -> Result<Option<ConnectionConfig>, String> {
    let command = cfg.password_command.trim();
    if command.is_empty() {
        return Ok(None);
    }
    let password = password_for(command).await.map_err(|e| {
        log::warn!(
            "[CREDENTIALS] password command for '{}' failed: {e}",
            cfg.name
        );
        e.to_string()
    })?;
    let mut out = cfg.clone();
    out.password = password;
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdout_strips_only_the_final_newline() {
        assert_eq!(password_from_stdout(b"s3cret\n").unwrap(), "s3cret");
        assert_eq!(password_from_stdout(b"s3cret\r\n").unwrap(), "s3cret");
        assert_eq!(password_from_stdout(b" pad ").unwrap(), " pad ");
        assert_eq!(
            password_from_stdout(b"\n\n"),
            Err(CredentialCommandError::Empty)
        );
        assert_eq!(
            password_from_stdout(&vec![b'a'; MAX_OUTPUT + 1]),
            Err(CredentialCommandError::TooLong)
        );
    }

    #[test]
    fn stderr_summary_is_single_line_and_bounded() {
        let long = "x ".repeat(400);
        let s = stderr_summary(format!("line one\nline two\n{long}").as_bytes());
        assert!(!s.contains('\n'));
        assert!(s.chars().count() <= 300);
        assert_eq!(stderr_summary(b""), "no error output");
    }

    #[cfg(unix)]
    #[test]
    fn runs_shell_command_and_reports_failures() {
        assert_eq!(
            run_blocking("printf 'abc\\n'", Duration::from_secs(10)).unwrap(),
            "abc"
        );
        let err = run_blocking("echo nope >&2; exit 3", Duration::from_secs(10)).unwrap_err();
        match err {
            CredentialCommandError::Failed { stderr, .. } => assert_eq!(stderr, "nope"),
            other => panic!("unexpected {other:?}"),
        }
        assert_eq!(
            run_blocking("sleep 5", Duration::from_millis(200)),
            Err(CredentialCommandError::Timeout(0))
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn resolve_fills_password_and_caches_it() {
        let marker = std::env::temp_dir().join(format!(
            "tabular-credcmd-{}-{}",
            std::process::id(),
            line!()
        ));
        let _ = std::fs::remove_file(&marker);
        // Perintah menulis penanda tiap kali dijalankan: panggilan kedua harus dari cache.
        let command = format!("echo run >> '{}'; echo hunter2", marker.display());
        let cfg = ConnectionConfig {
            password: "stale".to_string(),
            password_command: command.clone(),
            ..Default::default()
        };
        let first = resolve(&cfg).await.unwrap().unwrap();
        assert_eq!(first.password, "hunter2");
        let second = resolve(&cfg).await.unwrap().unwrap();
        assert_eq!(second.password, "hunter2");
        let runs = std::fs::read_to_string(&marker).unwrap_or_default();
        assert_eq!(runs.lines().count(), 1);
        forget(Some(command.trim()));
        let _ = std::fs::remove_file(&marker);

        let plain = ConnectionConfig::default();
        assert!(resolve(&plain).await.unwrap().is_none());
    }
}
