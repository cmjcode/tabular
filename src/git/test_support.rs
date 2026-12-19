//! Fixture repository sementara untuk tes modul git. Semua perintah berjalan
//! di folder temp milik tes sendiri; konfigurasi global/sistem pengguna tidak
//! dibaca oleh [`git`], dan konfigurasi lokal repo menimpa setelan global yang
//! bisa mengubah hasil (autocrlf, hooks, tanda tangan) untuk kode produksi
//! yang dipanggil tes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::cli;
use crate::agent::harness;

/// Folder repository sementara; dihapus saat di-drop.
pub(crate) struct TempRepo(pub PathBuf);

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        let _ = std::fs::remove_dir_all(home_of(&self.0));
    }
}

static SEQ: AtomicU64 = AtomicU64::new(0);

/// Folder HOME palsu untuk repo `r` (di luar working tree).
fn home_of(r: &Path) -> PathBuf {
    let mut name = r.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push("-home");
    r.with_file_name(name)
}

/// Buat repository kosong di folder temp. `None` bila git tidak terpasang.
pub(crate) fn temp_repo(tag: &str) -> Option<TempRepo> {
    harness::resolve_binary("git")?;
    let dir = std::env::temp_dir().join(format!(
        "tabular-git-test-{tag}-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::SeqCst),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("mkdir repo");
    let repo = TempRepo(dir);
    std::fs::create_dir_all(home_of(&repo.0)).expect("mkdir home");
    git(&repo.0, &["init", "-q"]);
    let hooks = home_of(&repo.0).join("hooks");
    std::fs::create_dir_all(&hooks).expect("mkdir hooks");
    let hooks = hooks.to_string_lossy().into_owned();
    for (k, v) in [
        ("user.email", "t@example.com"),
        ("user.name", "Tester"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("core.autocrlf", "false"),
        ("core.safecrlf", "false"),
        ("core.hooksPath", hooks.as_str()),
    ] {
        git(&repo.0, &["config", k, v]);
    }
    Some(repo)
}

/// Jalankan git di `r` dengan lingkungan terisolasi; panic bila gagal.
pub(crate) fn git(r: &Path, args: &[&str]) -> String {
    let home = home_of(r);
    let home = home.to_string_lossy().into_owned();
    let global = format!("{home}/gitconfig");
    let env = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", global.as_str()),
        ("HOME", home.as_str()),
        ("XDG_CONFIG_HOME", home.as_str()),
    ];
    let mut opts = cli::RunOpts {
        env: &env,
        ..Default::default()
    };
    let (out, _) = cli::run_opts(Some(r), args, &cli::NEVER, cli::DEFAULT_TIMEOUT, &mut opts)
        .unwrap_or_else(|e| panic!("git {args:?} gagal: {e}"));
    String::from_utf8_lossy(&out).into_owned()
}

/// Seperti [`git`], tetapi exit code bukan nol tidak panic (mis. `merge`
/// yang berhenti karena konflik). Mengembalikan stdout dan exit code.
pub(crate) fn git_code(r: &Path, args: &[&str]) -> (String, i32) {
    let home = home_of(r);
    let home = home.to_string_lossy().into_owned();
    let global = format!("{home}/gitconfig");
    let env = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", global.as_str()),
        ("HOME", home.as_str()),
        ("XDG_CONFIG_HOME", home.as_str()),
    ];
    let codes: Vec<i32> = (0..=255).collect();
    let mut opts = cli::RunOpts {
        env: &env,
        ok_codes: &codes,
        ..Default::default()
    };
    let (out, code) = cli::run_opts(Some(r), args, &cli::NEVER, cli::DEFAULT_TIMEOUT, &mut opts)
        .unwrap_or_else(|e| panic!("git {args:?} gagal dijalankan: {e}"));
    (String::from_utf8_lossy(&out).into_owned(), code)
}

/// Tulis `name`, stage semua, commit; kembalikan hash HEAD.
pub(crate) fn commit_file(r: &Path, name: &str, body: &str, msg: &str) -> String {
    std::fs::write(r.join(name), body).expect("write");
    git(r, &["add", "-A"]);
    git(r, &["commit", "-q", "-m", msg]);
    git(r, &["rev-parse", "HEAD"]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_commits_in_isolation() {
        let Some(repo) = temp_repo("fixture") else {
            return;
        };
        let head = commit_file(&repo.0, "a.txt", "a\n", "first");
        assert_eq!(head.len(), 40);
        assert_eq!(git(&repo.0, &["config", "core.autocrlf"]).trim(), "false");
        let path = repo.0.clone();
        drop(repo);
        assert!(!path.exists());
    }
}
