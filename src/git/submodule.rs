//! Submodule: status, update (operasi jaringan), sync dan deinit.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::{GitError, cli};

/// Keadaan satu submodule menurut `git submodule status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubState {
    /// Prefix spasi: checkout sama dengan commit yang dicatat superproject.
    UpToDate,
    /// Prefix `-`: belum di-init / folder kosong.
    NotInitialized,
    /// Prefix `+`: checkout berbeda dengan commit yang dicatat.
    Modified,
    /// Prefix `U`: konflik merge.
    Conflict,
}

impl SubState {
    pub fn label(self) -> &'static str {
        match self {
            Self::UpToDate => "up to date",
            Self::NotInitialized => "not initialized",
            Self::Modified => "different commit",
            Self::Conflict => "conflict",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmoduleInfo {
    pub path: String,
    pub hash: String,
    pub state: SubState,
    /// Keluaran `git describe` di dalam kurung, bila ada.
    pub describe: Option<String>,
}

impl SubmoduleInfo {
    pub fn short(&self) -> &str {
        &self.hash[..self.hash.len().min(7)]
    }
}

/// Parse `git submodule status`: `<prefix><sha> <path>[ (<describe>)]`.
pub fn parse_status(raw: &str) -> Vec<SubmoduleInfo> {
    raw.lines()
        .filter_map(|line| {
            let mut chars = line.chars();
            let prefix = chars.next()?;
            let state = match prefix {
                ' ' => SubState::UpToDate,
                '-' => SubState::NotInitialized,
                '+' => SubState::Modified,
                'U' => SubState::Conflict,
                _ => return None,
            };
            let rest = chars.as_str();
            let (hash, tail) = rest.split_once(' ')?;
            if hash.len() < 7 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let (path, describe) = match tail.rsplit_once(" (") {
                Some((p, d)) if d.ends_with(')') => {
                    (p.to_string(), Some(d.trim_end_matches(')').to_string()))
                }
                _ => (tail.to_string(), None),
            };
            if path.is_empty() {
                return None;
            }
            Some(SubmoduleInfo {
                path,
                hash: hash.to_string(),
                state,
                describe,
            })
        })
        .collect()
}

pub fn list(repo: &Path) -> Result<Vec<SubmoduleInfo>, GitError> {
    Ok(parse_status(&cli::run_text(
        repo,
        &["submodule", "status", "--recursive"],
    )?))
}

fn update_args(init: bool) -> Vec<&'static str> {
    let mut args = vec!["submodule", "update"];
    if init {
        args.push("--init");
    }
    args.push("--recursive");
    args
}

/// `git submodule update [--init] --recursive` lewat jalur jaringan (progres,
/// askpass, pembatalan mematikan seluruh pohon proses).
pub fn update(repo: &Path, init: bool, ctx: &cli::NetCtx) -> Result<(), GitError> {
    cli::run_network(Some(repo), &update_args(init), ctx).map(|_| ())
}

/// Seperti [`update`] dengan variabel lingkungan tambahan (tes memakai
/// `GIT_CONFIG_*` untuk `protocol.file.allow`; env proses tidak diubah).
pub(crate) fn update_with_env(
    repo: &Path,
    init: bool,
    cancel: &AtomicBool,
    env: &[(&str, &str)],
) -> Result<(), GitError> {
    let mut opts = cli::RunOpts {
        env,
        ..Default::default()
    };
    cli::run_opts(
        Some(repo),
        &update_args(init),
        cancel,
        cli::DEFAULT_TIMEOUT,
        &mut opts,
    )
    .map(|_| ())
}

/// Salin URL dari `.gitmodules` ke konfigurasi lokal (`submodule sync`).
pub fn sync(repo: &Path) -> Result<(), GitError> {
    cli::run_text(repo, &["submodule", "sync", "--recursive"]).map(|_| ())
}

/// Kosongkan folder submodule dan hapus konfigurasinya (`submodule deinit`).
/// `force` juga bila ada perubahan lokal di dalamnya.
pub fn deinit(repo: &Path, path: &str, force: bool) -> Result<(), GitError> {
    if path.trim().is_empty() {
        return Err(GitError::Parse("empty submodule path".to_string()));
    }
    let mut args = vec!["submodule", "deinit"];
    if force {
        args.push("--force");
    }
    args.push("--");
    args.push(path);
    cli::run_text(repo, &args).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::test_support::{commit_file, git, temp_repo};

    #[test]
    fn parse_status_states() {
        let raw = " 1111111111111111111111111111111111111111 lib (v1.0-2-g1111111)\n\
-2222222222222222222222222222222222222222 vendor/empty\n\
+3333333333333333333333333333333333333333 path with space (heads/main)\n\
U4444444444444444444444444444444444444444 conflicted\n\
garbage line\n";
        let s = parse_status(raw);
        assert_eq!(s.len(), 4);
        assert_eq!(s[0].state, SubState::UpToDate);
        assert_eq!(s[0].describe.as_deref(), Some("v1.0-2-g1111111"));
        assert_eq!(s[1].state, SubState::NotInitialized);
        assert_eq!(s[1].path, "vendor/empty");
        assert_eq!(s[1].describe, None);
        assert_eq!(s[2].state, SubState::Modified);
        assert_eq!(s[2].path, "path with space");
        assert_eq!(s[3].state, SubState::Conflict);
        assert_eq!(s[0].short(), "1111111");
    }

    #[test]
    fn add_then_update_roundtrip() {
        let (Some(sub), Some(sup)) = (temp_repo("sub-child"), temp_repo("sub-super")) else {
            return;
        };
        commit_file(&sub.0, "lib.txt", "lib\n", "lib");
        commit_file(&sup.0, "app.txt", "app\n", "app");
        let sub_path = sub.0.to_string_lossy().into_owned();
        git(
            &sup.0,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                &sub_path,
                "lib",
            ],
        );
        git(&sup.0, &["commit", "-q", "-m", "add lib"]);
        let dest = sup.0.with_file_name(format!(
            "{}-clone",
            sup.0
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        ));
        let dest_s = dest.to_string_lossy().into_owned();
        let sup_s = sup.0.to_string_lossy().into_owned();
        git(&sup.0, &["clone", "-q", &sup_s, &dest_s]);
        let before = list(&dest).unwrap();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].state, SubState::NotInitialized);
        let env = [
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "protocol.file.allow"),
            ("GIT_CONFIG_VALUE_0", "always"),
        ];
        update_with_env(&dest, true, &cli::NEVER, &env).unwrap();
        let after = list(&dest).unwrap();
        assert_eq!(after[0].state, SubState::UpToDate);
        assert!(dest.join("lib").join("lib.txt").is_file());
        let _ = std::fs::remove_dir_all(&dest);
    }
}
