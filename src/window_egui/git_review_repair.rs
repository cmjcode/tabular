//! Merge & Fix/Repair di tab Merge Review: cek syarat, konfirmasi, merge, pull
//! branch target di clone lokal, lalu Claude Code memperbaiki temuan review AI
//! di panel Terminal. Semua syarat dicek sebelum merge.
//!
//! Langkahnya fungsi murni ([`RepairRun::advance`]); modul ini menjalankan
//! efeknya. Perintah git dan prompt ada di [`crate::git::review::repair`].

use std::path::{Path, PathBuf};

use eframe::egui;
use egui_icons::icons as i;

use super::git_jobs::{self, GitTabState, GitView, JobResult};
use crate::agent::harness;
use crate::config::CliAgentKind;
use crate::git::GitError;
use crate::git::review::repair::{self, RepairBlock};
use crate::git::review::{self, MergeRequest, MrState};
use crate::window_egui::{Tabular, style};

/// Label operasi pull di sidebar Git; juga penanda hasilnya di `git_jobs`.
pub const PULL_LABEL: &str = "Pull for repair";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepairStep {
    Checking,
    Confirm,
    Merging,
    Pulling,
    Launching,
    Done,
    Failed,
}

/// Satu alur repair milik sebuah tab MR.
#[derive(Debug, Clone)]
pub struct RepairRun {
    pub step: RepairStep,
    /// Merge sudah berhasil: kegagalan sesudahnya tidak mengaktifkan Merge lagi.
    pub merged: bool,
    pub error: Option<String>,
    pub repo_key: String,
    pub repo: PathBuf,
    /// Path binary Claude Code, diisi hasil pemeriksaan.
    claude: PathBuf,
    /// Teks review saat tombol ditekan; tidak berubah bila review diulang.
    analysis: String,
}

/// Hasil sebuah langkah.
#[derive(Debug)]
pub enum RepairEvent {
    /// Syarat terpenuhi; isinya path Claude Code.
    Checked(Result<PathBuf, RepairBlock>),
    Confirmed,
    Merged(Result<(), String>),
    Pulled(Result<(), String>),
    /// File prompt sudah ditulis.
    Prepared(Result<PathBuf, String>),
    Launched(Result<(), String>),
}

impl RepairRun {
    fn new(repo_key: String, repo: PathBuf, analysis: String) -> Self {
        Self {
            step: RepairStep::Checking,
            merged: false,
            error: None,
            repo_key,
            repo,
            claude: PathBuf::new(),
            analysis,
        }
    }

    fn fail(&mut self, error: String) {
        self.step = RepairStep::Failed;
        self.error = Some(error);
    }

    /// Pindah ke langkah berikutnya sesuai hasil `ev`. Hasil yang bukan milik
    /// langkah sekarang diabaikan.
    fn advance(&mut self, ev: RepairEvent) {
        use RepairStep::*;
        match (self.step, ev) {
            (Checking, RepairEvent::Checked(Ok(claude))) => {
                self.claude = claude;
                self.step = Confirm;
            }
            (Checking, RepairEvent::Checked(Err(e))) => self.fail(e.to_string()),
            (Confirm, RepairEvent::Confirmed) => self.step = Merging,
            (Merging, RepairEvent::Merged(Ok(()))) => {
                self.merged = true;
                self.step = Pulling;
            }
            (Merging, RepairEvent::Merged(Err(e))) => self.fail(e),
            (Pulling, RepairEvent::Pulled(Ok(()))) => self.step = Launching,
            (Pulling, RepairEvent::Pulled(Err(e))) => self.fail(format!("pulling failed: {e}")),
            (Launching, RepairEvent::Prepared(Err(e)) | RepairEvent::Launched(Err(e))) => {
                self.fail(format!("Claude Code could not start: {e}"))
            }
            (Launching, RepairEvent::Launched(Ok(()))) => self.step = Done,
            _ => {}
        }
    }

    /// Teks untuk `GitTabState::busy`; `None` bila tidak ada yang berjalan.
    fn busy_label(&self) -> Option<&'static str> {
        match self.step {
            RepairStep::Checking => Some("Checking…"),
            RepairStep::Merging => Some("Merging…"),
            RepairStep::Pulling => Some("Merged. Pulling…"),
            RepairStep::Launching => Some("Pulled. Starting Claude Code…"),
            RepairStep::Confirm | RepairStep::Done | RepairStep::Failed => None,
        }
    }

    /// Baris hasil akhir di atas tombol aksi.
    pub fn result_line(&self) -> Option<(style::Tone, String)> {
        let error = self.error.as_deref().unwrap_or_default();
        match self.step {
            RepairStep::Done => Some((
                style::Tone::Success,
                "Merged and pulled. Claude Code is fixing the issues (see the Terminal panel)."
                    .to_string(),
            )),
            RepairStep::Failed if self.merged => Some((
                style::Tone::Warning,
                format!("Merged, but the repair step failed: {error}"),
            )),
            RepairStep::Failed => {
                Some((style::Tone::Danger, format!("Merge & Fix failed: {error}")))
            }
            _ => None,
        }
    }
}

/// Alasan tombol nonaktif (hover); `None` = boleh ditekan.
fn blocked_reason(
    mr: &MergeRequest,
    tab_busy: bool,
    reviewing: bool,
    repo_busy: bool,
) -> Option<&'static str> {
    if mr.state != MrState::Open {
        Some("This merge request is not open")
    } else if mr.is_draft {
        Some("Draft merge requests cannot be merged")
    } else if tab_busy {
        Some("Another action is running")
    } else if reviewing {
        Some("Wait until the AI review finishes")
    } else if repo_busy {
        Some("A git operation is running in this repository")
    } else if !local_repair_available() {
        Some("Needs an SSH repair host")
    } else {
        None
    }
}

/// Clone dan Claude Code lokal tersedia di platform ini.
pub fn local_repair_available() -> bool {
    cfg!(not(any(target_os = "ios", target_os = "android"))) && !harness::is_app_sandboxed()
}

/// Kunci repository MR, tanpa menyentuh disk (dipanggil tiap frame).
fn repo_key(t: &mut Tabular, mr: &MergeRequest) -> String {
    let host = t.git.provider_access().gitlab_host();
    git_jobs::mr_repo_key(mr.provider, &mr.repo_full_name, &host)
}

fn block_of(
    t: &mut Tabular,
    tab_id: usize,
    st: &GitTabState,
    mr: &MergeRequest,
) -> Option<&'static str> {
    let reviewing = t.git.reviews.get(&tab_id).is_some_and(|r| r.is_running());
    let key = repo_key(t, mr);
    blocked_reason(mr, st.busy.is_some(), reviewing, t.git.is_busy(&key))
}

/// Tombol di sebelah Merge.
pub fn button(
    t: &mut Tabular,
    ui: &mut egui::Ui,
    tab_id: usize,
    st: &mut GitTabState,
    mr: &MergeRequest,
) {
    let blocked = block_of(t, tab_id, st, mr);
    if ui
        .add_enabled(
            blocked.is_none(),
            style::btn_secondary(format!(
                "{} Merge & Fix/Repair",
                i::ICON_AUTO_FIX_HIGH.codepoint
            )),
        )
        .on_hover_text(
            "Merge, pull the target branch, then let Claude Code fix the issues from the AI review (run Analyze with AI first)",
        )
        .on_disabled_hover_text(blocked.unwrap_or_default())
        .clicked()
    {
        start(t, tab_id, st);
    }
}

/// Mulai alur untuk tab `tab_id`: cek syarat di job latar, lalu konfirmasi.
pub fn start(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let mr = mr.clone();
    if let Some(reason) = block_of(t, tab_id, st, &mr) {
        t.toasts.info(reason);
        return;
    }
    let analysis = t
        .git
        .reviews
        .get(&tab_id)
        .filter(|r| !r.is_running())
        .map(|r| r.text.trim().to_string())
        .unwrap_or_default();
    if analysis.is_empty() {
        t.toasts.warning(RepairBlock::NoAnalysis.to_string());
        return;
    }
    let Some((key, repo)) = git_jobs::local_repo_for(t, &mr) else {
        t.toasts
            .warning(RepairBlock::NoLocalRepo(mr.repo_full_name.clone()).to_string());
        return;
    };
    let bin = t
        .ai_cli_config_for(CliAgentKind::ClaudeCode)
        .effective_bin();
    let run = RepairRun::new(key, repo.clone(), analysis);
    set_run(st, Some(run));
    spawn(t, tab_id, RepairEvent::Checked, move || {
        let claude = harness::resolve_binary(&bin).ok_or(RepairBlock::NoClaude)?;
        repair::check_clean(&repo)?;
        Ok(claude)
    });
}

/// Jalankan satu langkah di thread; job yang panic tetap memberi hasil gagal.
fn spawn<T: Send + 'static, E: FromPanic + Send + 'static>(
    t: &mut Tabular,
    tab_id: usize,
    event: fn(Result<T, E>) -> RepairEvent,
    job: impl FnOnce() -> Result<T, E> + Send + 'static,
) {
    let result = move |ev| JobResult::Repair { tab_id, ev };
    t.git.spawn_or(
        move || result(event(job())),
        Some(result(event(Err(E::from_panic())))),
    );
}

/// Error pengganti untuk job yang panic.
trait FromPanic {
    fn from_panic() -> Self;
}
impl FromPanic for String {
    fn from_panic() -> Self {
        git_jobs::JOB_PANICKED.to_string()
    }
}
impl FromPanic for RepairBlock {
    fn from_panic() -> Self {
        RepairBlock::Check(git_jobs::JOB_PANICKED.to_string())
    }
}

fn set_run(st: &mut GitTabState, run: Option<RepairRun>) {
    st.busy = run
        .as_ref()
        .and_then(RepairRun::busy_label)
        .map(str::to_string);
    st.repair = run;
}

/// Terapkan hasil langkah ke tab lalu mulai langkah berikutnya.
pub fn apply(t: &mut Tabular, tab_id: usize, ev: RepairEvent) {
    let merged_now = matches!(ev, RepairEvent::Merged(Ok(())));
    if merged_now {
        git_jobs::reload_mr_lists(t);
    }
    if !git_jobs::has_mr_tab(t, tab_id) {
        match ev {
            RepairEvent::Merged(Ok(())) => t.toasts.warning(
                "Merged, but its tab was closed: the branch was not pulled and Claude Code was not started",
            ),
            RepairEvent::Merged(Err(e)) => t.toasts.error(format!("Merge & Fix failed: {e}")),
            _ => {}
        }
        return;
    }
    git_jobs::with_tab_state(t, tab_id, |t, st| step(t, tab_id, st, ev));
}

fn step(t: &mut Tabular, tab_id: usize, st: &mut GitTabState, ev: RepairEvent) {
    let GitView::MergeRequest { mr } = &mut st.view else {
        return;
    };
    let Some(mut run) = st.repair.take() else {
        return;
    };
    let prompt = match &ev {
        RepairEvent::Prepared(Ok(p)) => Some(p.clone()),
        _ => None,
    };
    let before = run.step;
    run.advance(ev);
    if run.merged {
        mr.state = MrState::Merged;
    }
    let mr = mr.clone();
    if run.step == RepairStep::Failed && before != RepairStep::Failed {
        let error = run.error.clone().unwrap_or_default();
        log::warn!(
            "[GIT] Merge & Fix of {} stopped at {before:?}",
            mr.display_number()
        );
        match before {
            // Belum ada yang berubah: cukup beri tahu alasannya.
            RepairStep::Checking => {
                t.toasts.warning(error);
                set_run(st, None);
                return;
            }
            // Kegagalan pull sudah diberi toast oleh penangan operasi git.
            RepairStep::Pulling => {}
            _ => t.toasts.error(run.result_line().map_or(error, |(_, l)| l)),
        }
    }
    let entered = run.step != before;
    match run.step {
        RepairStep::Merging if entered => {
            let access = t.git.provider_access();
            let (method, message) = (st.merge_method, st.merge_message.clone());
            let repo = run.repo.clone();
            log::info!(
                "[GIT] Merge & Fix {} {}",
                mr.repo_full_name,
                mr.display_number()
            );
            spawn(t, tab_id, RepairEvent::Merged, move || {
                // Dialog bisa lama terbuka: pastikan repo masih bersih.
                repair::check_clean(&repo).map_err(|e| e.to_string())?;
                review::merge(&access, &mr, method, &message).map_err(|e| e.to_string())
            });
        }
        RepairStep::Pulling if entered => {
            let target = mr.target_branch.clone();
            let key = run.repo_key.clone();
            if t.git.is_busy(&key) {
                run.advance(RepairEvent::Pulled(Err(
                    "another git operation is running in this repository".to_string(),
                )));
            } else {
                git_jobs::run_net_op(t, &key, PULL_LABEL, move |path: &Path, ctx| {
                    repair::pull_target(path, &target, ctx).map(|()| String::new())
                });
                if !t.git.is_busy(&key) {
                    run.advance(RepairEvent::Pulled(Err(
                        "the repository folder is no longer available".to_string(),
                    )));
                }
            }
        }
        RepairStep::Launching if entered => {
            let (files, analysis) = (st.mr_files.clone(), run.analysis.clone());
            spawn(t, tab_id, RepairEvent::Prepared, move || {
                repair::write_prompt(&repair::prompt_dir(), &mr, &files, &analysis)
                    .map_err(|e| format!("could not write the instructions: {e}"))
            });
        }
        RepairStep::Launching => {
            if let Some(prompt) = prompt {
                let res = launch(t, &run, &mr, &prompt);
                run.advance(RepairEvent::Launched(res));
            }
        }
        _ => {}
    }
    set_run(st, Some(run));
}

/// Buka sesi terminal yang menjalankan Claude Code di clone lokal.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn launch(
    t: &mut Tabular,
    run: &RepairRun,
    mr: &MergeRequest,
    prompt: &Path,
) -> Result<(), String> {
    let cfg = t.ai_cli_config_for(CliAgentKind::ClaudeCode);
    let kickoff = repair::build_repair_kickoff(&prompt.to_string_lossy());
    let dir = prompt.parent().unwrap_or(prompt).to_string_lossy();
    let spec = crate::terminal::LaunchSpec {
        program: run.claude.to_string_lossy().into_owned(),
        args: repair::claude_args(&cfg, &dir, &kickoff),
        cwd: run.repo.clone(),
        env: vec![(
            "PATH".to_string(),
            harness::augmented_path().to_string_lossy().into_owned(),
        )],
        title: format!("Claude Repair {}", mr.display_number()),
    };
    super::terminal_ui::open_launch(t, spec)
}

#[cfg(any(target_os = "ios", target_os = "android"))]
fn launch(_: &mut Tabular, _: &RepairRun, _: &MergeRequest, _: &Path) -> Result<(), String> {
    Err("Needs an SSH repair host".to_string())
}

/// Operasi [`PULL_LABEL`] di repository `key` selesai.
pub fn on_pulled(t: &mut Tabular, key: &str, res: Result<(), String>) {
    let tab = t.query_tabs.iter().find(|q| {
        q.git_state
            .as_ref()
            .and_then(|st| st.repair.as_ref())
            .is_some_and(|r| r.step == RepairStep::Pulling && r.repo_key == key)
    });
    match tab.map(|q| q.id) {
        Some(tab_id) => apply(t, tab_id, RepairEvent::Pulled(res)),
        None if res.is_ok() => t.toasts.warning(
            "Merged and pulled, but the request's tab was closed: Claude Code was not started",
        ),
        None => {}
    }
}

/// Dialog konfirmasi; merge baru berjalan setelah disetujui.
pub fn render_confirm(
    t: &mut Tabular,
    ctx: &egui::Context,
    tab_id: usize,
    st: &mut GitTabState,
    mr: &MergeRequest,
) {
    let Some(run) = st.repair.as_ref().filter(|r| r.step == RepairStep::Confirm) else {
        return;
    };
    let msg = confirm_text(mr, &run.repo);
    match style::confirm_dialog_with(
        ctx,
        &format!("git_mr_repair_{tab_id}"),
        &super::git_sidebar::git_confirm_spec("Merge & Fix/Repair", &msg, "Merge & Fix", false),
    ) {
        style::ConfirmChoice::Pending => {}
        style::ConfirmChoice::Cancelled => set_run(st, None),
        style::ConfirmChoice::Confirmed => step(t, tab_id, st, RepairEvent::Confirmed),
    }
}

fn confirm_text(mr: &MergeRequest, repo: &Path) -> String {
    let folder = repo.file_name().unwrap_or(repo.as_os_str());
    format!(
        "Merge \"{}\", pull {} into {}, then let Claude Code fix the issues from the AI review?",
        mr.title,
        mr.target_branch,
        folder.to_string_lossy()
    )
}

/// Perintah palette: bertindak pada tab MR yang aktif.
pub fn command(t: &mut Tabular) {
    let tab = t
        .query_tabs
        .get(t.active_tab_index)
        .filter(|q| {
            q.git_state
                .as_ref()
                .is_some_and(|s| matches!(s.view, GitView::MergeRequest { .. }))
        })
        .map(|q| q.id);
    match tab {
        Some(tab_id) => git_jobs::with_tab_state(t, tab_id, |t, st| start(t, tab_id, st)),
        None => t.toasts.info("Open a merge request first"),
    }
}

/// Ringkas hasil operasi git untuk [`on_pulled`].
pub fn pull_result(res: &Result<String, GitError>) -> Result<(), String> {
    match res {
        Ok(_) => Ok(()),
        Err(e) => Err(git_jobs::describe(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::Provider;
    use crate::git::review::types::sample_mr;

    fn run_at(step: RepairStep) -> RepairRun {
        let mut r = RepairRun::new("h/o/r".into(), "/code/app".into(), "## Issues".into());
        r.step = step;
        r.merged = matches!(step, RepairStep::Pulling | RepairStep::Launching);
        r
    }

    #[test]
    fn happy_path_reaches_done() {
        let mut r = run_at(RepairStep::Checking);
        for (ev, step) in [
            (
                RepairEvent::Checked(Ok("/bin/claude".into())),
                RepairStep::Confirm,
            ),
            (RepairEvent::Confirmed, RepairStep::Merging),
            (RepairEvent::Merged(Ok(())), RepairStep::Pulling),
            (RepairEvent::Pulled(Ok(())), RepairStep::Launching),
            (
                RepairEvent::Prepared(Ok("/p.md".into())),
                RepairStep::Launching,
            ),
            (RepairEvent::Launched(Ok(())), RepairStep::Done),
        ] {
            r.advance(ev);
            assert_eq!(r.step, step);
        }
        assert!(r.merged && r.error.is_none());
        assert_eq!(r.claude, PathBuf::from("/bin/claude"));
    }

    #[test]
    fn merge_failure_keeps_merge_enabled() {
        let mut r = run_at(RepairStep::Merging);
        r.advance(RepairEvent::Merged(Err("HTTP 405".into())));
        assert!(!r.merged);
        assert_eq!(r.busy_label(), None);
        assert_eq!(
            r.result_line(),
            Some((style::Tone::Danger, "Merge & Fix failed: HTTP 405".into()))
        );
    }

    #[test]
    fn pull_failure_keeps_merge_disabled() {
        let mut r = run_at(RepairStep::Pulling);
        r.advance(RepairEvent::Pulled(Err("diverged".into())));
        assert!(r.merged);
        assert_eq!(r.step, RepairStep::Failed);
        assert_eq!(r.result_line().map(|(t, _)| t), Some(style::Tone::Warning));
    }

    #[test]
    fn late_results_are_ignored() {
        let mut r = run_at(RepairStep::Confirm);
        r.advance(RepairEvent::Merged(Ok(())));
        assert_eq!((r.step, r.merged), (RepairStep::Confirm, false));
    }

    #[test]
    fn button_blocked_reasons() {
        let mr = sample_mr(Provider::GitLab, "g/r", 1);
        assert_eq!(blocked_reason(&mr, false, false, false), None);
        assert!(blocked_reason(&mr, true, false, false).is_some());
        assert!(blocked_reason(&mr, false, true, false).is_some());
        assert!(blocked_reason(&mr, false, false, true).is_some());
        let mut draft = mr.clone();
        draft.is_draft = true;
        assert!(blocked_reason(&draft, false, false, false).is_some());
        let mut merged = mr;
        merged.state = MrState::Merged;
        assert!(blocked_reason(&merged, false, false, false).is_some());
    }

    #[test]
    fn confirm_names_branch_and_folder() {
        let mr = sample_mr(Provider::GitHub, "o/r", 3);
        let text = confirm_text(&mr, Path::new("/code/app"));
        assert!(text.contains("pull main into app,"), "{text}");
    }
}
