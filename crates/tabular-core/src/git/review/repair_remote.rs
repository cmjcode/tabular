//! Merge & Fix/Repair di mesin lain lewat SSH (iPad, atau desktop tanpa clone
//! lokal): cek clone, pull, tulis prompt dan perintah Claude Code untuk host.
//!
//! Yang dikirim ke host hanya perintah git, isi prompt dan argumen Claude;
//! token provider tidak pernah. Login git dan Claude memakai yang ada di host.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::repair::{self, RepairBlock};
use super::repo_match::is_mr_in_repos;
use super::types::{ChangedFile, MergeRequest};
use crate::agent::harness::CliAgentConfig;
use crate::repo_scan::repo_key;
use crate::ssh_client::{ExecOutput, SshConn, SshError, sh_quote};

const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
const PULL_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Shell non-interaktif sering tidak memuat profil, jadi folder instalasi yang
/// umum ditambahkan sendiri.
const PATH_PREFIX: &str = r#"PATH="$HOME/.local/bin:$HOME/.claude/local:$HOME/.npm-global/bin:$HOME/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; export PATH"#;

/// Tempat repair untuk satu repository. Personal: tersimpan di
/// `git_repos.json`, tidak ikut sync.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairHost {
    pub ssh_profile_id: i64,
    /// Folder clone di host: absolut atau diawali `~/`.
    pub remote_path: String,
    /// Nama atau path `claude` di host.
    #[serde(default = "default_claude")]
    pub claude_bin: String,
    /// Pakai host ini walaupun repository ada di komputer ini.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefer: bool,
}

fn default_claude() -> String {
    "claude".to_string()
}

impl Default for RepairHost {
    fn default() -> Self {
        Self {
            ssh_profile_id: 0,
            remote_path: String::new(),
            claude_bin: default_claude(),
            prefer: false,
        }
    }
}

impl RepairHost {
    /// Rapikan isian form; `Err` = alasan tidak bisa disimpan.
    pub fn validated(&self) -> Result<Self, &'static str> {
        let path = self.remote_path.trim();
        let claude = self.claude_bin.trim();
        if [path, claude]
            .iter()
            .any(|s| s.contains(['\n', '\r', '\0']))
        {
            return Err("The folder and the Claude Code path must be a single line");
        }
        if !(path.starts_with('/') || path.starts_with("~/")) {
            return Err("The folder must start with / or ~/");
        }
        if claude.starts_with('-') {
            return Err("The Claude Code path cannot start with -");
        }
        Ok(Self {
            remote_path: path.to_string(),
            claude_bin: if claude.is_empty() {
                default_claude()
            } else {
                claude.to_string()
            },
            ..self.clone()
        })
    }
}

/// Repair berjalan di host bila tidak ada clone lokal, atau host dipilih.
pub fn use_host(local_clone: bool, host: Option<&RepairHost>) -> bool {
    !local_clone || host.is_some_and(|h| h.prefer)
}

/// Path di host sebagai kata shell; `~/` menjadi `$HOME`.
fn path_word(path: &str) -> String {
    match path.strip_prefix("~/") {
        Some(rest) => format!("\"$HOME\"/{}", sh_quote(rest)),
        None => sh_quote(path),
    }
}

/// Login shell di host bisa fish atau csh: skripnya selalu dijalankan `sh`.
fn sh(script: &str) -> String {
    format!("sh -c {}", sh_quote(&format!("{PATH_PREFIX}\n{script}")))
}

/// Satu perintah yang mencetak semua yang perlu dicek, dengan penanda bagian.
fn check_cmd(host: &RepairHost) -> String {
    sh(&format!(
        "\
cd {path} 2>/dev/null && g=$(git rev-parse --git-dir) || {{ echo '##end'; exit 0; }}
echo '##remotes'; git remote -v
echo '##status'; git status --porcelain | head -n 1
echo '##state'
for f in MERGE_HEAD rebase-merge rebase-apply CHERRY_PICK_HEAD REVERT_HEAD; do
  if [ -e \"$g/$f\" ]; then echo \"$f\"; fi
done
echo '##claude'; command -v {claude}
echo '##tmux'; command -v tmux
echo '##end'",
        path = path_word(&host.remote_path),
        claude = path_word(&host.claude_bin),
    ))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct RemoteCheck {
    is_repo: bool,
    /// Kunci repository tiap remote.
    remotes: Vec<String>,
    dirty: bool,
    busy: bool,
    claude: Option<String>,
    tmux: bool,
}

/// `None` bila jawabannya terpotong (penanda akhir tidak ada).
fn parse_check(out: &str) -> Option<RemoteCheck> {
    let mut check = RemoteCheck::default();
    let mut section = "";
    for line in out.lines().map(str::trim_end) {
        if let Some(name) = line.strip_prefix("##") {
            section = name;
            check.is_repo |= name == "remotes";
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        match section {
            // `origin\t<url> (fetch)`
            "remotes" => {
                if let Some(url) = line.split_whitespace().nth(1) {
                    check.remotes.extend(repo_key(url));
                }
            }
            "status" => check.dirty = true,
            "state" => check.busy = true,
            "claude" => check.claude = Some(line.to_string()),
            "tmux" => check.tmux = true,
            // Sambutan login shell sebelum penanda pertama.
            _ => {}
        }
    }
    (section == "end").then_some(check)
}

fn verdict(
    check: RemoteCheck,
    host: &RepairHost,
    label: &str,
    mr: &MergeRequest,
) -> Result<(String, bool), RepairBlock> {
    let place = || format!("{} on {label}", host.remote_path);
    if !check.is_repo {
        return Err(RepairBlock::RemoteNotRepo(place()));
    }
    // Wajib: salah ketik folder berarti pull dan Claude berjalan di project lain.
    let keys = check.remotes.iter().map(String::as_str);
    if !is_mr_in_repos(&mr.url, &mr.repo_full_name, keys) {
        return Err(RepairBlock::RemoteWrongRepo {
            place: place(),
            repo: mr.repo_full_name.clone(),
        });
    }
    if check.busy {
        return Err(RepairBlock::Busy(place()));
    }
    if check.dirty {
        return Err(RepairBlock::Dirty(place()));
    }
    let claude = check
        .claude
        .ok_or_else(|| RepairBlock::RemoteNoClaude(label.to_string()))?;
    Ok((claude, check.tmux))
}

/// Padanan remote dari [`repair::pull_target`].
fn pull_cmd(host: &RepairHost, target: &str) -> String {
    let local = sh_quote(&format!("refs/heads/{target}"));
    let remote = sh_quote(&format!("origin/{target}"));
    let upstream = sh_quote(&format!("{target}@{{upstream}}"));
    let branch = sh_quote(target);
    sh(&format!(
        "\
set -e
cd {path}
export GIT_TERMINAL_PROMPT=0
git fetch --prune
if [ \"$(git branch --show-current)\" != {branch} ]; then
  if git show-ref --verify --quiet {local}; then git checkout {branch}
  else git checkout -b {branch} --track {remote}; fi
fi
if git rev-parse --verify --quiet {upstream} >/dev/null; then git pull --ff-only
else git pull --ff-only origin {branch}; fi",
        path = path_word(&host.remote_path),
    ))
}

/// Simpan stdin sebagai file prompt dan cetak path absolutnya.
fn write_prompt_cmd(file_name: &str) -> String {
    sh(&format!(
        "\
set -e
umask 077
d=\"$HOME/.tabular/git_repair\"
mkdir -p \"$d\"
cat > \"$d\"/{name}
printf '##prompt\\n%s\\n' \"$d\"/{name}",
        name = sh_quote(file_name),
    ))
}

/// Nama sesi tmux; tmux mengganti `.` dan `:`, jadi dihindari.
fn tmux_session(mr: &MergeRequest) -> String {
    let name = repair::prompt_file_name(&mr.repo_full_name, mr.number);
    let name = name.trim_end_matches(".md").replace('.', "_");
    format!("tabular-repair-{name}")
}

fn claude_cmd(
    host: &RepairHost,
    cfg: &CliAgentConfig,
    claude: &str,
    prompt_path: &str,
    tmux: Option<&str>,
) -> String {
    let dir = prompt_path.rsplit_once('/').map_or("", |(d, _)| d);
    let kickoff = repair::build_repair_kickoff(prompt_path);
    let args: Vec<String> = repair::claude_args(cfg, dir, &kickoff)
        .iter()
        .map(|a| sh_quote(a))
        .collect();
    // Server tmux yang sudah berjalan punya PATH sendiri.
    let wrap = tmux.map_or(String::new(), |s| {
        format!("tmux new-session -A -s {} env PATH=\"$PATH\" ", sh_quote(s))
    });
    sh(&format!(
        "cd {path} && exec {wrap}{claude} {args}",
        path = path_word(&host.remote_path),
        claude = sh_quote(claude),
        args = args.join(" "),
    ))
}

/// Clone di host yang sudah lolos pemeriksaan, dengan sambungannya.
pub struct RemoteRepair {
    conn: Arc<SshConn>,
    host: RepairHost,
    claude: String,
    tmux: bool,
}

impl std::fmt::Debug for RemoteRepair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RemoteRepair({})", self.place())
    }
}

/// Baris error terakhir yang berguna dari sebuah perintah.
fn failure(out: &ExecOutput) -> String {
    let text = if out.stderr.trim().is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return match out.code {
            Some(c) => format!("the command exited with code {c}"),
            None => "the command was stopped".to_string(),
        };
    }
    lines[lines.len().saturating_sub(6)..].join("\n")
}

impl RemoteRepair {
    /// Periksa clone di host. Dijalankan sebelum merge.
    pub async fn check(
        conn: Arc<SshConn>,
        host: RepairHost,
        mr: &MergeRequest,
    ) -> Result<Self, RepairBlock> {
        let failed = |e: SshError| RepairBlock::Check(e.to_string());
        let out = conn
            .exec(
                &check_cmd(&host),
                None,
                &AtomicBool::new(false),
                CHECK_TIMEOUT,
            )
            .await
            .map_err(failed)?;
        log::info!(
            "[GIT] repair check on {}: exit {:?}",
            conn.label(),
            out.code
        );
        let check = parse_check(&out.stdout).ok_or_else(|| RepairBlock::Check(failure(&out)))?;
        let (claude, tmux) = verdict(check, &host, conn.label(), mr)?;
        Ok(Self {
            conn,
            host,
            claude,
            tmux,
        })
    }

    /// Cek ulang tepat sebelum merge; dialog konfirmasi bisa lama terbuka.
    pub async fn recheck(&self, mr: &MergeRequest) -> Result<(), RepairBlock> {
        Self::check(self.conn.clone(), self.host.clone(), mr)
            .await
            .map(drop)
    }

    /// `user@host`.
    pub fn label(&self) -> &str {
        self.conn.label()
    }

    /// `<folder> on <user@host>`.
    pub fn place(&self) -> String {
        format!("{} on {}", self.host.remote_path, self.label())
    }

    pub fn has_tmux(&self) -> bool {
        self.tmux
    }

    pub fn conn(&self) -> Arc<SshConn> {
        self.conn.clone()
    }

    pub fn profile_id(&self) -> i64 {
        self.host.ssh_profile_id
    }

    pub async fn pull(&self, target: &str, cancel: &AtomicBool) -> Result<(), String> {
        if target.is_empty() || target.starts_with('-') {
            return Err(format!("invalid branch name \"{target}\""));
        }
        let out = self
            .conn
            .exec(&pull_cmd(&self.host, target), None, cancel, PULL_TIMEOUT)
            .await
            .map_err(|e| e.to_string())?;
        log::info!("[GIT] repair pull on {}: exit {:?}", self.label(), out.code);
        if out.success() {
            return Ok(());
        }
        Err(format!(
            "{}\nGit on {} must be able to pull on its own.",
            failure(&out),
            self.label()
        ))
    }

    /// Tulis prompt di `~/.tabular/git_repair` host (isinya lewat stdin) dan
    /// kembalikan path absolutnya.
    pub async fn write_prompt(
        &self,
        mr: &MergeRequest,
        files: &[ChangedFile],
        analysis: &str,
    ) -> Result<String, String> {
        let name = repair::prompt_file_name(&mr.repo_full_name, mr.number);
        let text = repair::build_repair_prompt(mr, files, analysis);
        let out = self
            .conn
            .exec(
                &write_prompt_cmd(&name),
                Some(text.as_bytes()),
                &AtomicBool::new(false),
                CHECK_TIMEOUT,
            )
            .await
            .map_err(|e| e.to_string())?;
        let path = out
            .stdout
            .rsplit_once("##prompt\n")
            .map(|(_, p)| p.trim_end_matches('\n').to_string());
        match path {
            Some(p) if out.success() => Ok(p),
            _ => Err(failure(&out)),
        }
    }

    /// Perintah untuk sesi terminal. Dengan tmux, menjalankannya lagi
    /// menyambung ke sesi Claude yang sama.
    pub fn claude_command(
        &self,
        cfg: &CliAgentConfig,
        mr: &MergeRequest,
        prompt_path: &str,
    ) -> String {
        let session = self.tmux.then(|| tmux_session(mr));
        claude_cmd(
            &self.host,
            cfg,
            &self.claude,
            prompt_path,
            session.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::types::{Provider, sample_mr};

    fn host(path: &str) -> RepairHost {
        RepairHost {
            ssh_profile_id: 1,
            remote_path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn remote_path_validation() {
        for ok in ["/srv/app", " ~/code/my app ", "~/it's"] {
            assert!(host(ok).validated().is_ok(), "{ok}");
        }
        for bad in ["", "app", "~", "~bob/app", "/a\nrm -rf /", "-C"] {
            assert!(host(bad).validated().is_err(), "{bad:?}");
        }
        let mut h = host(" /srv/app ");
        h.claude_bin = " ".into();
        let h = h.validated().expect("valid");
        assert_eq!(
            (h.remote_path.as_str(), h.claude_bin.as_str()),
            ("/srv/app", "claude")
        );
        let bad = RepairHost {
            claude_bin: "--version".into(),
            ..h
        };
        assert!(bad.validated().is_err());
    }

    #[test]
    fn target_selection() {
        let mut h = host("/srv/app");
        assert!(!use_host(true, None));
        assert!(!use_host(true, Some(&h)));
        assert!(use_host(false, Some(&h)) && use_host(false, None));
        h.prefer = true;
        assert!(use_host(true, Some(&h)));
    }

    #[test]
    fn parse_check_sections() {
        let out = "Welcome!\n##remotes\norigin\tgit@gitlab.x:g/r.git (fetch)\n##status\n##state\n##claude\n/usr/bin/claude\n##tmux\n##end\n";
        assert_eq!(
            parse_check(out),
            Some(RemoteCheck {
                is_repo: true,
                remotes: vec!["gitlab.x/g/r".into()],
                claude: Some("/usr/bin/claude".into()),
                ..Default::default()
            })
        );
        assert_eq!(parse_check("##end"), Some(RemoteCheck::default()));
        assert_eq!(parse_check("##remotes\n##status\n"), None, "terpotong");
        assert_eq!(parse_check(""), None);
    }

    #[test]
    fn claude_cmd_with_and_without_tmux() {
        let cfg = CliAgentConfig {
            extra_args: "--dangerously-skip-permissions".into(),
            ..Default::default()
        };
        let h = host("~/app");
        let plain = claude_cmd(&h, &cfg, "/bin/claude", "/h/p.md", None);
        assert!(!plain.contains("tmux") && !plain.contains("--model"));
        let tmux = claude_cmd(&h, &cfg, "/bin/claude", "/h/p.md", Some("s-1"));
        assert!(
            tmux.contains("tmux new-session -A -s s-1 env PATH="),
            "{tmux}"
        );
        for c in [plain, tmux] {
            assert!(!c.contains("skip-permissions") && !c.contains(" -p "));
            assert!(c.contains("--add-dir /h"));
        }
    }

    #[test]
    fn tmux_session_differs_per_repository() {
        let a = tmux_session(&sample_mr(Provider::GitHub, "o/a.b", 3));
        assert_eq!(a, "tabular-repair-o_a_b-3");
        assert_ne!(a, tmux_session(&sample_mr(Provider::GitHub, "o/c", 3)));
    }
}

/// Alur lengkap terhadap server SSH di dalam proses, dengan git sungguhan.
#[cfg(all(test, unix))]
mod ssh_tests {
    use super::*;
    use crate::git::review::types::{Provider, sample_mr};
    use crate::git::test_support::{git, temp_repo};
    use crate::ssh_client::test_server::{TempDir, TestServer, ask_with, new_key};
    use std::path::{Path, PathBuf};

    struct Rig {
        server: TestServer,
        known: TempDir,
        origin: crate::git::test_support::TempRepo,
        clone: PathBuf,
        mr: MergeRequest,
    }

    fn commit(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), name).expect("write");
        git(dir, &["add", "-A"]);
        git(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "commit",
                "-qm",
                name,
            ],
        );
    }

    fn executable(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    /// Host dengan clone di `~/my app's repo` dan claude palsu yang mencetak
    /// argumennya.
    async fn rig() -> Option<Rig> {
        let origin = temp_repo("remote-repair")?;
        git(&origin.0, &["checkout", "-q", "-b", "main"]);
        commit(&origin.0, "a.txt");
        let server = TestServer::start(new_key(), None).await;
        let home = server.home.path().to_path_buf();
        let clone = home.join("my app's repo");
        std::fs::create_dir(&clone).expect("mkdir");
        git(&clone, &["init", "-q"]);
        // `origin` lokal untuk pull; remote kedua membuat clone ini milik MR.
        let local = origin.0.to_string_lossy().into_owned();
        git(&clone, &["remote", "add", "origin", &local]);
        git(
            &clone,
            &["remote", "add", "web", "https://github.com/o/r.git"],
        );
        git(&clone, &["fetch", "-q", "origin"]);
        git(
            &clone,
            &["checkout", "-q", "-b", "main", "--track", "origin/main"],
        );
        executable(
            &home.join(".local/bin/claude"),
            "#!/bin/sh\npwd\nfor a in \"$@\"; do echo \"[$a]\"; done\n",
        );
        let mut mr = sample_mr(Provider::GitHub, "o/r", 3);
        mr.url = "https://github.com/o/r/pull/3".into();
        Some(Rig {
            server,
            known: TempDir::new(),
            origin,
            clone,
            mr,
        })
    }

    impl Rig {
        async fn check_path(&self, path: &str) -> Result<RemoteRepair, RepairBlock> {
            let (ask, _) = ask_with(true, &[]);
            let conn = crate::ssh_client::connect(
                self.server.target(),
                self.known.path().to_path_buf(),
                ask,
            )
            .await
            .expect("connect");
            let host = RepairHost {
                remote_path: path.into(),
                ..Default::default()
            };
            RemoteRepair::check(Arc::new(conn), host, &self.mr).await
        }

        async fn check(&self) -> Result<RemoteRepair, RepairBlock> {
            self.check_path("~/my app's repo").await
        }
    }

    #[tokio::test]
    async fn remote_flow_pulls_writes_prompt_and_starts_claude() {
        let Some(r) = rig().await else { return };
        let remote = r.check().await.expect("check");
        commit(&r.origin.0, "merged.txt");
        let go = AtomicBool::new(false);
        remote.pull("main", &go).await.expect("pull");
        assert!(r.clone.join("merged.txt").is_file());

        let text = "fix $(touch /tmp/never) 'quoted' é\n##prompt\n";
        let path = remote.write_prompt(&r.mr, &[], text).await.expect("write");
        assert!(path.ends_with("/.tabular/git_repair/o_r-3.md"), "{path}");
        let written = std::fs::read_to_string(&path).expect("prompt");
        assert!(written.contains(text.trim_end()));
        let sent = r.server.commands.lock().expect("lock").join("\n");
        assert!(!sent.contains("never"), "isi prompt di baris perintah");

        // Tanpa tmux supaya outputnya langsung terbaca.
        let cmd = claude_cmd(
            &remote.host,
            &CliAgentConfig {
                model: "opus".into(),
                ..Default::default()
            },
            &remote.claude,
            &path,
            None,
        );
        let out = remote
            .conn
            .exec(&cmd, None, &go, CHECK_TIMEOUT)
            .await
            .expect("claude");
        assert!(out.stdout.contains("my app's repo\n"), "{}", out.stdout);
        let kickoff = repair::build_repair_kickoff(&path);
        assert!(out.stdout.contains(&format!("[{kickoff}]\n[--add-dir]\n")));
        assert!(out.stdout.contains("[--model]\n[opus]\n"));
    }

    #[tokio::test]
    async fn remote_pull_switches_branch_and_reports_failure() {
        let Some(r) = rig().await else { return };
        git(&r.clone, &["checkout", "-q", "-b", "feature"]);
        let remote = r.check().await.expect("check");
        commit(&r.origin.0, "b.txt");
        let go = AtomicBool::new(false);
        remote.pull("main", &go).await.expect("pull");
        assert!(r.clone.join("b.txt").is_file());
        // Riwayat bercabang: --ff-only menolak.
        commit(&r.clone, "local.txt");
        commit(&r.origin.0, "c.txt");
        let e = remote.pull("main", &go).await.expect_err("diverged");
        assert!(e.contains("must be able to pull"), "{e}");
        assert!(remote.pull("--upload-pack=x", &go).await.is_err());
        let gone = remote.pull("no'such", &go).await.expect_err("no branch");
        assert!(gone.contains("no'such"), "{gone}");
    }

    #[tokio::test]
    async fn remote_check_reports_every_block() {
        let Some(mut r) = rig().await else { return };
        let missing = r.check_path("~/nope").await.expect_err("missing");
        assert!(
            matches!(missing, RepairBlock::RemoteNotRepo(_)),
            "{missing}"
        );

        std::fs::write(r.clone.join("new.txt"), "x").expect("write");
        let dirty = r.check().await.expect_err("dirty");
        assert!(matches!(dirty, RepairBlock::Dirty(_)), "{dirty}");
        assert!(dirty.to_string().contains("on ann@127.0.0.1"), "{dirty}");
        std::fs::remove_file(r.clone.join("new.txt")).expect("rm");

        std::fs::write(r.clone.join(".git/MERGE_HEAD"), "x").expect("write");
        assert!(matches!(r.check().await, Err(RepairBlock::Busy(_))));
        std::fs::remove_file(r.clone.join(".git/MERGE_HEAD")).expect("rm");

        r.mr.url = "https://github.com/o/other/pull/3".into();
        let wrong = r.check().await.expect_err("other repository");
        assert!(
            matches!(wrong, RepairBlock::RemoteWrongRepo { .. }),
            "{wrong}"
        );
    }
}
