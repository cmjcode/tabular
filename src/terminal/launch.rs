//! Memilih shell, folder kerja, dan environment untuk terminal baru di
//! project aktif. Murni dari input, supaya bisa diuji.

use std::path::{Path, PathBuf};

use super::LaunchSpec;

pub struct LaunchInputs<'a> {
    pub project_name: Option<&'a str>,
    /// Repo project yang sudah di-clone, urutan GitRepo.
    pub repo_paths: &'a [PathBuf],
    pub home: Option<PathBuf>,
    /// `$SHELL` (unix) / `%COMSPEC%` (Windows).
    pub shell_env: Option<String>,
    pub exe_dir: Option<PathBuf>,
    pub data_dir: PathBuf,
    pub path_env: Option<String>,
}

/// Shell bawaan: unix `$SHELL` atau `/bin/zsh` (macOS) / `/bin/bash`, sebagai
/// login shell (`-l`); Windows `pwsh.exe` bila ada di PATH, lalu
/// `powershell.exe`, lalu `%COMSPEC%`.
pub fn default_shell(shell_env: Option<&str>) -> (String, Vec<String>) {
    #[cfg(windows)]
    {
        let on_path = |exe: &str| {
            std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).any(|d| d.join(exe).is_file()))
                .unwrap_or(false)
        };
        if on_path("pwsh.exe") {
            return ("pwsh.exe".into(), vec!["-NoLogo".into()]);
        }
        if on_path("powershell.exe") {
            return ("powershell.exe".into(), vec!["-NoLogo".into()]);
        }
        let comspec = shell_env
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("cmd.exe");
        (comspec.to_string(), Vec::new())
    }
    #[cfg(not(windows))]
    {
        let program = match shell_env.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None if cfg!(target_os = "macos") => "/bin/zsh".to_string(),
            None => "/bin/bash".to_string(),
        };
        (program, vec!["-l".to_string()])
    }
}

fn root_dir() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from("C:\\")
    } else {
        PathBuf::from("/")
    }
}

fn folder_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

pub fn launch_spec(inp: &LaunchInputs) -> LaunchSpec {
    let repo = inp.repo_paths.iter().find(|p| p.is_dir());
    let (cwd, title) = match repo {
        Some(p) => {
            let folder = folder_name(p);
            let title = match inp.project_name {
                Some(name) if !name.is_empty() => format!("{name} · {folder}"),
                _ => folder,
            };
            (p.clone(), title)
        }
        None => match inp.home.as_ref().filter(|h| h.is_dir()) {
            Some(h) => (h.clone(), "~".to_string()),
            None => {
                let root = root_dir();
                let title = root.display().to_string();
                (root, title)
            }
        },
    };
    let (program, args) = default_shell(inp.shell_env.as_deref());
    let mut env = vec![
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "Tabular".to_string()),
        (
            "TABULAR_DATA_DIR".to_string(),
            inp.data_dir.display().to_string(),
        ),
    ];
    // Folder aplikasi di depan PATH supaya `tabular` di terminal = build ini.
    if let Some(dir) = &inp.exe_dir {
        let mut parts = vec![dir.clone()];
        if let Some(p) = &inp.path_env {
            parts.extend(std::env::split_paths(p));
        }
        if let Ok(joined) = std::env::join_paths(parts) {
            env.push(("PATH".to_string(), joined.to_string_lossy().into_owned()));
        }
    }
    LaunchSpec {
        program,
        args,
        cwd,
        env,
        title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folder sementara unik untuk satu tes.
    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tabular-terminal-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn inputs<'a>(repos: &'a [PathBuf], home: Option<PathBuf>) -> LaunchInputs<'a> {
        LaunchInputs {
            project_name: Some("Shop"),
            repo_paths: repos,
            home,
            shell_env: Some("/bin/sh".into()),
            exe_dir: Some(PathBuf::from("/opt/tabular/bin")),
            data_dir: PathBuf::from("/tmp/tabular-data"),
            path_env: Some(
                if cfg!(windows) {
                    "C:\\a;C:\\b"
                } else {
                    "/usr/bin:/bin"
                }
                .into(),
            ),
        }
    }

    fn env<'a>(spec: &'a LaunchSpec, key: &str) -> Option<&'a str> {
        spec.env
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn cwd_prefers_existing_repo() {
        let dir = temp_dir("repo");
        let repo = dir.join("shop-api");
        std::fs::create_dir(&repo).expect("mkdir");
        let repos = vec![dir.join("missing"), repo.clone()];
        let spec = launch_spec(&inputs(&repos, Some(dir.clone())));
        assert_eq!(spec.cwd, repo);
        assert_eq!(spec.title, "Shop · shop-api");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cwd_falls_back_to_home() {
        let home = temp_dir("home");
        let spec = launch_spec(&inputs(&[], Some(home.clone())));
        assert_eq!(spec.cwd, home);
        assert_eq!(spec.title, "~");
        // Home yang tidak ada tidak dipakai.
        let gone = home.join("nope");
        let spec = launch_spec(&inputs(&[], Some(gone)));
        assert!(spec.cwd.is_dir(), "{}", spec.cwd.display());
        assert_ne!(spec.title, "~");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn env_sets_term_and_data_dir() {
        let spec = launch_spec(&inputs(&[], None));
        assert_eq!(env(&spec, "TERM"), Some("xterm-256color"));
        assert_eq!(env(&spec, "COLORTERM"), Some("truecolor"));
        assert_eq!(env(&spec, "TERM_PROGRAM"), Some("Tabular"));
        assert_eq!(
            env(&spec, "TABULAR_DATA_DIR"),
            Some(
                PathBuf::from("/tmp/tabular-data")
                    .display()
                    .to_string()
                    .as_str()
            )
        );
        let path = env(&spec, "PATH").expect("PATH");
        let first = std::env::split_paths(path).next().expect("entry");
        assert_eq!(first, PathBuf::from("/opt/tabular/bin"));
        assert!(std::env::split_paths(path).count() >= 3);
    }

    #[cfg(unix)]
    #[test]
    fn shell_from_env_or_default() {
        assert_eq!(
            default_shell(Some("/usr/local/bin/fish")),
            ("/usr/local/bin/fish".to_string(), vec!["-l".to_string()])
        );
        let (program, args) = default_shell(None);
        if cfg!(target_os = "macos") {
            assert_eq!(program, "/bin/zsh");
        } else {
            assert_eq!(program, "/bin/bash");
        }
        assert_eq!(args, ["-l"]);
        assert_eq!(default_shell(Some("  ")).0, program);
    }
}
