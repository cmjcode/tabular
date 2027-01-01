//! State tab Git di `Tabular`, job latar (git CLI & API GitHub/GitLab), dan
//! polling hasilnya per frame.
//!
//! Sidebar menampilkan banyak repository sekaligus (seperti Source Control VS
//! Code), jadi state per repository ada di [`RepoUi`] dengan kunci repository
//! ([`RepoEntry::key`]); setiap job membawa kunci itu dan hasilnya dirutekan ke
//! repository yang benar. Satu repository hanya menjalankan satu operasi yang
//! mengubah isi pada satu waktu, tetapi repository berbeda bisa paralel.
//!
//! Semua operasi git/jaringan berjalan di thread terpisah dan mengirim
//! [`JobResult`] lewat satu channel; UI tidak pernah menunggu proses git.
//! State tab tengah ([`GitTabState`]) hanya berisi data polos karena
//! `QueryTab` harus `Clone`; hal runtime (stream AI, handle pembatalan, cache
//! markdown, data Git Graph) disimpan di [`GitUiState`] per id tab.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use eframe::egui;

use super::git_graph_jobs::{self, GraphJob, GraphState};
use crate::agent::harness::{AgentEvent, CancelHandle};
use crate::config::ChatTarget;
use crate::git::askpass::AskRequest;
use crate::git::branch::BranchInfo;
use crate::git::cli::{AskAnswer, NetCtx, NetEvent};
use crate::git::conflict::{self, ConflictContent, Resolution};
use crate::git::diff::DiffRow;
use crate::git::graph::GraphRow;
use crate::git::history::DiffRange;
use crate::git::history_ops::RepoState;
use crate::git::log::{CommitInfo, FileRevision};
use crate::git::ops::PartialOp;
use crate::git::patch::{FilePatch, LineSel, PartialBlock, Pick};
use crate::git::progress::Progress;
use crate::git::repos::{GitRepoStore, LinkKind, LinkSource, RepoEntry, RepoPrefs};
use crate::git::review::insights::{InsightsInput, ReviewConnection, ReviewInsights};
use crate::git::review::{
    self, ChangedFile, MergeMethod, MergeRequest, Provider, ProviderAccess, Recommendation,
};
use crate::git::status::{ConflictKind, FileChange, RepoStatus};
use crate::git::{GitError, diff, history, log as gitlog, ops, status};
use crate::window_egui::Tabular;

/// Batas baris diff yang dirender sebelum user meminta "Show all".
pub const MAX_DIFF_ROWS: usize = 20_000;

/// Status semua repository hanya dimuat otomatis bila jumlahnya tidak lebih dari ini.
const MAX_AUTO_STATUS: usize = 24;

// ─── State tab tengah ────────────────────────────────────────────────────────

/// Asal diff file lokal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSource {
    Worktree,
    Staged,
    Untracked,
    Conflict,
}

/// Isi tab Git di area tengah.
#[derive(Debug, Clone)]
pub enum GitView {
    FileDiff {
        key: String,
        repo: PathBuf,
        path: String,
        orig: Option<String>,
        source: DiffSource,
    },
    Commit {
        repo: PathBuf,
        commit: CommitInfo,
    },
    MergeRequest {
        mr: MergeRequest,
    },
    /// Git Graph satu repository; datanya di [`GitUiState::graphs`].
    Graph {
        key: String,
        repo: PathBuf,
    },
    /// Editor konflik satu file (merge/rebase/cherry-pick/revert berhenti).
    Conflict {
        key: String,
        repo: PathBuf,
        path: String,
    },
    /// Riwayat satu file mengikuti rename, dengan diff tiap revisi.
    FileHistory {
        repo: PathBuf,
        /// Path relatif terhadap root repo (pemisah `/`).
        path: String,
    },
    /// Rebase interaktif branch aktif di atas `base` (hash atau `@{upstream}`).
    Rebase {
        key: String,
        repo: PathBuf,
        base: String,
    },
    /// Diff satu file pada rentang revisi (dibuka dari Git Graph).
    RangeDiff {
        repo: PathBuf,
        range: DiffRange,
        change: FileChange,
    },
}

/// Konfirmasi aksi MR yang tidak bisa dibatalkan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MrConfirm {
    Merge,
    Close,
    /// Approve di provider; komentar ikut sebagai body review.
    Approve,
    /// Request changes; komentar (wajib) jadi alasannya.
    RequestChanges,
}

/// Aksi seluruh file di editor konflik (tanpa resolusi per blok).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WholeAction {
    Take(conflict::Side),
    Keep,
    Delete,
}

/// State editor konflik satu file.
#[derive(Debug, Clone)]
pub struct ConflictEditor {
    pub content: ConflictContent,
    pub kind: Option<ConflictKind>,
    /// Pilihan per blok (urutan sama dengan `ConflictDoc::blocks`).
    pub choices: Vec<Resolution>,
    /// Blok yang sedang diedit manual.
    pub editing: Option<usize>,
    /// Teks `Custom` per blok.
    pub drafts: Vec<String>,
    /// Blok yang sedang difokuskan (tombol Prev/Next).
    pub current: usize,
    pub saving: bool,
    /// Aksi seluruh file yang akan dijalankan `save_conflict` (bukan per blok).
    pub whole: Option<WholeAction>,
    /// Permintaan gulir ke blok `current` pada frame berikutnya.
    pub scroll_to_current: bool,
}

impl ConflictEditor {
    pub fn new(content: ConflictContent, kind: Option<ConflictKind>) -> Self {
        let n = match &content {
            ConflictContent::Text { doc, .. } => doc.block_count(),
            _ => 0,
        };
        Self {
            content,
            kind,
            choices: vec![Resolution::Unresolved; n],
            editing: None,
            drafts: vec![String::new(); n],
            current: 0,
            saving: false,
            whole: None,
            scroll_to_current: false,
        }
    }

    pub fn resolved_count(&self) -> usize {
        self.choices
            .iter()
            .filter(|c| **c != Resolution::Unresolved)
            .count()
    }

    /// Ada pilihan yang belum disimpan.
    pub fn is_dirty(&self) -> bool {
        self.resolved_count() > 0
    }

    pub fn block_count(&self) -> usize {
        self.choices.len()
    }
}

#[derive(Debug, Clone)]
pub struct GitTabState {
    pub view: GitView,
    pub loading: bool,
    pub error: Option<String>,
    /// Diff yang sedang ditampilkan (file lokal, file commit, atau file MR).
    pub rows: Vec<DiffRow>,
    pub binary: bool,
    pub side_by_side: bool,
    pub show_all_rows: bool,
    /// Commit: pesan lengkap dan file berubah.
    pub commit_message: String,
    pub commit_files: Vec<FileChange>,
    /// MR: file berubah dan detail yang sudah dilengkapi.
    pub mr_files: Vec<ChangedFile>,
    pub file_filter: String,
    /// Kueri (huruf kecil) yang sudah dihitung di `search_hits`.
    pub search_key: Option<String>,
    /// File MR yang cocok dengan kueri, sejajar `mr_files`.
    pub search_hits: Vec<bool>,
    pub selected_file: Option<usize>,
    pub comment: String,
    pub comment_preview: bool,
    pub merge_method: MergeMethod,
    pub merge_message: String,
    pub confirm: Option<MrConfirm>,
    /// Aksi jaringan MR yang sedang berjalan (merge/close/comment).
    pub busy: Option<String>,
    /// Alur Merge & Fix/Repair di tab ini.
    pub repair: Option<super::git_review_repair::RepairRun>,
    pub show_ai: bool,
    /// Hasil cek Tabular (merge lokal, schema, SQL, API, test) untuk MR ini.
    pub insights: Option<Arc<ReviewInsights>>,
    pub insights_loading: bool,
    pub insights_error: Option<String>,
    pub show_insights: bool,
    /// Pembatalan job insights yang sedang berjalan.
    pub insights_cancel: Arc<AtomicBool>,
    /// Teks diff mentah yang sedang ditampilkan (dibandingkan ulang sebelum
    /// stage/unstage/discard parsial).
    pub raw_patch: String,
    /// Model hunk dari `raw_patch` (file pertama).
    pub file_patch: Option<Arc<FilePatch>>,
    /// Baris +/- yang dipilih pengguna.
    pub selection: BTreeSet<LineSel>,
    /// Titik awal shift-click.
    pub sel_anchor: Option<LineSel>,
    /// Alasan diff ini tidak bisa di-stage per baris.
    pub partial_block: Option<PartialBlock>,
    /// Editor konflik (hanya untuk [`GitView::Conflict`]).
    pub conflict: Option<ConflictEditor>,
    /// Cache warna sintaks dan tanda kata untuk diff yang tampil.
    pub decor: super::git_diff_view::DiffDecor,
    /// Pengaturan tampilan diff (disalin dari GitSettings tiap frame).
    pub look: super::git_diff_view::DiffLook,
    /// Diff gambar (sisi lama dan baru) bila file-nya gambar.
    pub image: Option<super::git_image_diff::ImageDiff>,
    /// Riwayat file (tampilan FileHistory), terbaru dulu.
    pub revisions: Vec<FileRevision>,
    /// Semua revisi sudah dimuat (tidak ada "Load more").
    pub revisions_done: bool,
    pub revisions_loading: bool,
    pub revisions_error: Option<String>,
    pub selected_rev: Option<usize>,
    /// Editor rencana rebase (hanya untuk [`GitView::Rebase`]).
    pub rebase: Option<super::git_rebase_view::RebaseEditor>,
    /// MR: komentar baris, CI, diff_refs/head terbaru.
    pub extras: Option<review::MrExtras>,
    pub extras_loading: bool,
    pub extras_error: Option<String>,
    /// Waktu CI terakhir diperiksa (auto-refresh tiap 30 detik saat pending).
    pub ci_checked_at: Option<Instant>,
    /// Baris diff yang sedang diberi komentar.
    pub comment_anchor: Option<review::LineAnchor>,
    pub line_comment: String,
    pub line_comment_preview: bool,
}

impl GitTabState {
    pub fn new(view: GitView) -> Self {
        Self {
            view,
            loading: true,
            error: None,
            rows: Vec::new(),
            binary: false,
            side_by_side: true,
            show_all_rows: false,
            commit_message: String::new(),
            commit_files: Vec::new(),
            mr_files: Vec::new(),
            file_filter: String::new(),
            search_key: None,
            search_hits: Vec::new(),
            selected_file: None,
            comment: String::new(),
            comment_preview: false,
            merge_method: MergeMethod::default(),
            merge_message: String::new(),
            confirm: None,
            busy: None,
            repair: None,
            show_ai: true,
            insights: None,
            insights_loading: false,
            insights_error: None,
            show_insights: true,
            insights_cancel: Arc::new(AtomicBool::new(false)),
            raw_patch: String::new(),
            file_patch: None,
            selection: BTreeSet::new(),
            sel_anchor: None,
            partial_block: None,
            conflict: None,
            decor: Default::default(),
            look: Default::default(),
            image: None,
            revisions: Vec::new(),
            revisions_done: false,
            revisions_loading: false,
            revisions_error: None,
            selected_rev: None,
            rebase: None,
            extras: None,
            extras_loading: false,
            extras_error: None,
            ci_checked_at: None,
            comment_anchor: None,
            line_comment: String::new(),
            line_comment_preview: false,
        }
    }

    /// Buang hasil cek (MR dimuat ulang: head bisa sudah berubah) dan
    /// batalkan job yang masih berjalan.
    pub fn clear_insights(&mut self) {
        self.insights_cancel.store(true, Ordering::SeqCst);
        self.insights = None;
        self.insights_error = None;
        self.insights_loading = false;
    }

    pub(crate) fn set_patch(&mut self, patch: &str) {
        self.decor.clear();
        self.binary = diff::is_binary_patch(patch);
        let files = FilePatch::parse(patch);
        self.rows = if self.binary {
            Vec::new()
        } else {
            diff::parse_patch(patch)
        };
        self.show_all_rows = false;
        self.raw_patch = patch.to_string();
        let files_len = files.len();
        self.file_patch = files.into_iter().next().map(Arc::new);
        self.selection.clear();
        self.sel_anchor = None;
        let renamed = self.file_patch.as_ref().is_some_and(|p| p.is_rename());
        let multi = files_len > 1;
        if diff::is_combined(patch) {
            // Diff konflik tidak bisa dipilih per baris.
            self.file_patch = None;
        }
        self.partial_block = match &self.view {
            GitView::FileDiff { source, .. } => match source {
                DiffSource::Untracked => Some(PartialBlock::Untracked),
                _ if self.binary => Some(PartialBlock::Binary),
                // Mis. file biasa diganti symlink: dua entri untuk satu path.
                _ if multi => Some(PartialBlock::MultiFile),
                DiffSource::Staged if renamed => Some(PartialBlock::Rename),
                // Teks diff dibaca lossy; karakter pengganti berarti file
                // bukan UTF-8 sehingga patch parsial tidak akan cocok.
                _ if patch.contains('\u{FFFD}') => Some(PartialBlock::NotUtf8),
                _ => None,
            },
            _ => None,
        };
    }
}

// ─── State sidebar ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSubMenu {
    Changes,
    Branches,
    History,
    Review,
    /// Pohon file working tree; klik membuka file di File Viewer.
    Files,
}

impl GitSubMenu {
    pub fn key(self) -> &'static str {
        match self {
            GitSubMenu::Changes => "Changes",
            GitSubMenu::Branches => "Branches",
            GitSubMenu::History => "History",
            GitSubMenu::Review => "Review",
            GitSubMenu::Files => "Files",
        }
    }

    pub fn from_key(key: &str) -> Self {
        match key {
            "Branches" => GitSubMenu::Branches,
            "History" => GitSubMenu::History,
            "Review" => GitSubMenu::Review,
            "Files" => GitSubMenu::Files,
            _ => GitSubMenu::Changes,
        }
    }
}

/// Konfirmasi aksi destruktif di sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarConfirm {
    DiscardTracked(Vec<String>),
    DiscardUntracked(Vec<String>),
    RemoveBranch {
        name: String,
        force: bool,
    },
    /// Checkout saat ada perubahan belum di-commit.
    Checkout {
        name: String,
        remote: bool,
    },
    RemoveRepo,
    AbortOperation(RepoState),
    /// Editor konflik: ambil seluruh isi satu sisi (menimpa pilihan per blok).
    ConflictTakeSide {
        tab_id: usize,
        path: String,
        side: conflict::Side,
    },
    /// Editor konflik: hapus file (konflik modify/delete).
    ConflictDelete {
        tab_id: usize,
        path: String,
    },
    /// Tutup tab konflik yang punya pilihan belum disimpan.
    CloseConflict {
        tab_id: usize,
        path: String,
    },
    /// Buang hunk atau baris terpilih dari working tree.
    DiscardLines {
        path: String,
        /// Diff mentah yang dilihat pengguna saat memilih.
        shown: String,
        pick: Pick,
        count: usize,
    },
    /// Merge atau tutup beberapa MR sekaligus. Menyimpan MR yang dilihat
    /// pengguna, supaya refresh daftar tidak mengubah sasarannya.
    BulkMr {
        kind: review::bulk::BulkKind,
        mrs: Vec<MergeRequest>,
    },
}

/// Dialog clone repository.
#[derive(Debug, Clone, Default)]
pub struct CloneDialog {
    pub url: String,
    pub dest: String,
    /// Kunci entri asal (tautan diagram/API diisi folder hasil clone).
    pub entry_key: Option<String>,
}

/// Satu proses review AI untuk tab MR.
pub struct ReviewRun {
    pub text: String,
    pub rx: Option<mpsc::Receiver<AgentEvent>>,
    pub cancel: Option<CancelHandle>,
    pub error: Option<String>,
    pub recommendation: Option<Recommendation>,
    pub backend_label: String,
    pub status_line: String,
    pub started: Instant,
    pub md_cache: egui_commonmark::CommonMarkCache,
    /// `display_markdown(text)` dan panjang `text` saat dihitung.
    pub shown: (usize, String),
    /// Worktree yang dibuat untuk review ini: (repo, dest). Thread review
    /// yang membuatnya juga menghapusnya saat selesai atau dibatalkan.
    pub worktree: Option<(PathBuf, PathBuf)>,
    /// Sinyal berhenti untuk thread review ber-worktree.
    pub stop: Arc<AtomicBool>,
    /// Prompt pengguna, dipakai lagi oleh backend cadangan.
    user: String,
    /// Backend cadangan yang belum dicoba.
    rest: std::collections::VecDeque<ReviewBackend>,
    /// Error backend pertama: ditampilkan bila semua cadangan gagal.
    first_error: Option<String>,
    /// "A failed (…). Trying B…" untuk ditampilkan di panel.
    pub fallback_note: Option<String>,
}

/// Satu backend yang siap dijalankan untuk review (dihitung di awal, karena
/// perpindahan backend terjadi di `poll_reviews` tanpa akses ke `Tabular`).
struct ReviewBackend {
    cfg: crate::ai_assistant::ChatBackend,
    label: String,
    system: String,
    /// (repo, tujuan, sha) bila agen boleh membaca kode di worktree.
    worktree: Option<(PathBuf, PathBuf, String)>,
}

impl ReviewRun {
    pub fn is_running(&self) -> bool {
        self.rx.is_some()
    }

    /// Siapkan `shown` untuk ditampilkan; hanya dihitung ulang bila teks berubah.
    pub fn refresh_shown(&mut self) {
        if self.shown.0 != self.text.len() {
            self.shown = (
                self.text.len(),
                review::prompt::display_markdown(&self.text),
            );
        }
    }
}

/// Pertanyaan askpass yang sedang ditampilkan. `input` ditimpa nol saat
/// di-drop; `Debug` sengaja tidak diturunkan.
pub struct PendingAsk {
    /// Repository pemilik pertanyaan; `None` = clone.
    pub key: Option<String>,
    pub req: AskRequest,
    pub input: String,
}

impl Drop for PendingAsk {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.input);
    }
}

/// Pesan bila operasi gagal karena pertanyaan masuk dibatalkan atau tidak
/// dijawab sampai batas waktu.
pub const SIGN_IN_CANCELLED: &str = "Sign-in was cancelled";

/// State sidebar satu repository.
pub struct RepoUi {
    pub sub: GitSubMenu,
    pub expanded: bool,
    pub status: Option<RepoStatus>,
    pub status_error: Option<String>,
    pub status_loading: bool,
    /// Merge/rebase/cherry-pick yang sedang berhenti.
    pub repo_state: RepoState,
    pub branches: Vec<BranchInfo>,
    pub commits: Vec<CommitInfo>,
    /// Tata letak graf mini untuk `commits`.
    pub commit_rows: Vec<GraphRow>,
    pub commits_done: bool,
    pub commits_loading: bool,
    pub commit_message: String,
    pub amend: bool,
    pub new_branch: String,
    pub branch_filter: String,
    pub history_filter: String,
    /// Operasi yang mengubah repository sedang berjalan.
    pub busy: Option<String>,
    pub cancel: Arc<AtomicBool>,
    pub last_error: Option<String>,
    pub commit_ai_busy: bool,
    /// Merge request repository ini.
    pub mrs: Vec<MergeRequest>,
    pub mr_errors: Vec<String>,
    pub mrs_loading: bool,
    pub mrs_loaded_at: Option<Instant>,
    /// Review menampilkan MR "Assigned to me" dari semua repository.
    pub mrs_mine: bool,
    /// Submenu Files: semua path relatif (terurut) dan pohonnya.
    pub files: Option<Arc<Vec<String>>>,
    pub file_tree: Option<Arc<crate::git::files::FileTree>>,
    pub files_loading: bool,
    pub files_error: Option<String>,
    pub files_filter: String,
    /// Folder yang sedang dibuka di pohon (path relatif).
    pub files_open: std::collections::HashSet<String>,
    /// Setelah konflik ini disimpan: buka konflik berikutnya saat status
    /// baru tiba.
    pub open_next_conflict_after: Option<String>,
    /// Progres operasi jaringan yang sedang berjalan.
    pub progress: Option<Progress>,
    /// Pertanyaan masuk dari git yang menunggu jawaban.
    pub ask: Option<PendingAsk>,
    /// Saluran jawaban ke job operasi jaringan yang sedang berjalan.
    pub answer_tx: Option<mpsc::Sender<AskAnswer>>,
    /// Operasi yang berjalan adalah operasi jaringan (bisa dibatalkan).
    pub net_op: bool,
    /// Pengguna membatalkan pertanyaan masuk pada operasi ini.
    pub sign_in_cancelled: bool,
}

impl RepoUi {
    fn new(prefs: Option<&RepoPrefs>) -> Self {
        Self {
            sub: prefs.map_or(GitSubMenu::Changes, |p| GitSubMenu::from_key(&p.sub)),
            expanded: prefs.is_some_and(|p| p.expanded),
            status: None,
            status_error: None,
            status_loading: false,
            repo_state: RepoState::Clean,
            branches: Vec::new(),
            commits: Vec::new(),
            commit_rows: Vec::new(),
            commits_done: false,
            commits_loading: false,
            commit_message: String::new(),
            amend: false,
            new_branch: String::new(),
            branch_filter: String::new(),
            history_filter: String::new(),
            busy: None,
            cancel: Arc::new(AtomicBool::new(false)),
            last_error: None,
            commit_ai_busy: false,
            mrs: Vec::new(),
            mr_errors: Vec::new(),
            mrs_loading: false,
            mrs_loaded_at: None,
            mrs_mine: false,
            files: None,
            file_tree: None,
            files_loading: false,
            files_error: None,
            files_filter: String::new(),
            files_open: std::collections::HashSet::new(),
            open_next_conflict_after: None,
            progress: None,
            ask: None,
            answer_tx: None,
            net_op: false,
            sign_in_cancelled: false,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    fn set_commits(&mut self, commits: Vec<CommitInfo>) {
        self.commit_rows = crate::git::graph::layout(
            commits
                .iter()
                .map(|c| (c.hash.as_str(), c.parents.as_slice())),
        );
        self.commits = commits;
    }
}

/// Hasil job latar.
pub enum JobResult {
    /// Progres atau pertanyaan dari operasi jaringan yang masih berjalan
    /// (`key` = `None` untuk clone). Tidak dihitung sebagai job selesai.
    Net {
        key: Option<String>,
        event: NetEvent,
    },
    Status {
        key: String,
        res: Result<(RepoStatus, RepoState), GitError>,
    },
    Branches {
        key: String,
        res: Result<Vec<BranchInfo>, GitError>,
    },
    Log {
        key: String,
        skip: usize,
        res: Result<Vec<CommitInfo>, GitError>,
    },
    /// Daftar file working tree (submenu Files).
    Files {
        key: String,
        res: Result<Vec<String>, GitError>,
    },
    /// Operasi yang mengubah repository selesai.
    Op {
        key: String,
        label: String,
        res: Result<String, GitError>,
    },
    Cloned {
        entry_key: Option<String>,
        project: Option<String>,
        dest: PathBuf,
        res: Result<(), GitError>,
    },
    /// Daftar MR; `key` = repository, `None` = "Assigned to me".
    Mrs {
        key: Option<String>,
        results: Vec<(Option<Provider>, Result<Vec<MergeRequest>, GitError>)>,
    },
    MrDetails {
        tab_id: usize,
        res: Result<(MergeRequest, Vec<ChangedFile>), GitError>,
    },
    /// Insights MR; `cancel` = flag job ini (hasil job lama diabaikan).
    MrInsights {
        tab_id: usize,
        cancel: Arc<AtomicBool>,
        res: Result<ReviewInsights, String>,
    },
    MrAction {
        tab_id: usize,
        action: MrConfirm,
        res: Result<(), GitError>,
    },
    /// Satu langkah Merge & Fix/Repair selesai.
    Repair {
        tab_id: usize,
        ev: super::git_review_repair::RepairEvent,
    },
    Comment {
        tab_id: usize,
        res: Result<(), GitError>,
    },
    Patch {
        tab_id: usize,
        res: Result<String, GitError>,
    },
    /// Satu halaman riwayat file mulai `skip`.
    FileHistory {
        tab_id: usize,
        skip: usize,
        res: Result<Vec<FileRevision>, GitError>,
    },
    /// Rencana rebase interaktif untuk tab `tab_id`.
    RebasePlan {
        tab_id: usize,
        res: Result<Box<super::git_rebase_view::RebaseEditor>, String>,
    },
    /// Repo dan path untuk [`open_file_history_for_file`].
    FileHistoryTarget {
        res: Result<(PathBuf, String), String>,
    },
    /// Info commit untuk [`open_commit_by_hash`].
    CommitByHash {
        repo: PathBuf,
        res: Result<Option<CommitInfo>, GitError>,
    },
    /// Kedua sisi diff gambar untuk `path` sudah dibaca dan didekode.
    ImageDiff {
        tab_id: usize,
        path: String,
        res: Box<super::git_image_diff::ImageDiff>,
    },
    ConflictLoaded {
        tab_id: usize,
        res: Result<ConflictContent, GitError>,
    },
    ConflictSaved {
        tab_id: usize,
        key: String,
        res: Result<(), GitError>,
    },
    CommitDetail {
        tab_id: usize,
        res: Result<(String, Vec<FileChange>), GitError>,
    },
    CommitMessage {
        key: String,
        res: Result<String, String>,
    },
    Graph(GraphJob),
    /// Stash, reflog, worktree dan submodule (Wave 4g, `git_extras_ui`).
    Extras {
        key: String,
        update: super::git_extras_ui::ExtrasUpdate,
    },
    /// Nilai awal dialog Create Pull Request.
    PrDefaults {
        key: String,
        res: Result<super::git_review_create::PrDefaults, GitError>,
    },
    /// Pull/merge request baru dibuat (atau gagal, termasuk push yang gagal).
    PrCreated {
        key: String,
        res: Result<MergeRequest, GitError>,
    },
    /// Komentar baris + CI tab MR.
    MrExtras {
        tab_id: usize,
        res: Result<review::MrExtras, GitError>,
    },
    /// Komentar baris atau balasan utas terkirim.
    LineComment {
        tab_id: usize,
        res: Result<(), GitError>,
    },
    /// Job tanpa hasil pengganti panic; hanya menurunkan `pending`.
    Panicked,
}

pub struct GitUiState {
    pub store: GitRepoStore,
    pub repos: Vec<RepoEntry>,
    pub repos_loaded: bool,
    pub repo_ui: HashMap<String, RepoUi>,
    /// Stash, reflog, worktree dan submodule per repository (Wave 4g).
    pub extras: HashMap<String, super::git_extras_ui::RepoExtras>,
    /// Konfirmasi yang menunggu: (kunci repository, aksi).
    pub confirm: Option<(String, SidebarConfirm)>,
    pub clone_dialog: Option<CloneDialog>,
    /// Clone sedang berjalan (bukan milik repository mana pun).
    pub clone_busy: bool,
    pub clone_cancel: Arc<AtomicBool>,
    pub clone_progress: Option<Progress>,
    pub clone_ask: Option<PendingAsk>,
    pub clone_answer_tx: Option<mpsc::Sender<AskAnswer>>,
    pub clone_sign_in_cancelled: bool,
    /// Section "Other repositories" di luar project aktif terbuka.
    pub show_other_repos: bool,
    // Merge Review "Assigned to me"
    pub mrs: Vec<MergeRequest>,
    pub mr_errors: Vec<String>,
    pub mrs_loading: bool,
    pub mrs_loaded_at: Option<Instant>,
    pub mr_filter: String,
    /// Pilihan dan aksi massal di daftar Review.
    pub bulk: super::git_review_bulk::BulkState,
    /// Ukuran panel tab MR hasil geseran; berlaku selama sesi.
    pub review_layout: super::git_review_layout::ReviewLayout,
    /// Dialog "Repair host" yang terbuka.
    pub repair_host: Option<super::git_repair_host::HostDialog>,
    pub reviews: HashMap<usize, ReviewRun>,
    /// Git Graph per id tab.
    pub graphs: HashMap<usize, GraphState>,
    pub avatars: super::git_avatar::AvatarCache,
    /// Cache markdown untuk deskripsi MR dan preview komentar.
    pub md_cache: egui_commonmark::CommonMarkCache,
    /// Draft token di Preferences (tidak pernah dirender ulang dari keychain).
    pub github_token_draft: String,
    pub gitlab_token_draft: String,
    /// Token & URL provider yang sudah dibaca dari keychain; `None` = baca ulang.
    access_cache: Option<ProviderAccess>,
    pub(crate) tx: mpsc::Sender<JobResult>,
    rx: mpsc::Receiver<JobResult>,
    pending: usize,
    was_focused: bool,
    /// Tab konflik yang penutupannya sudah dikonfirmasi.
    pub confirmed_close_conflict: Option<usize>,
    /// Tab yang minta ditutup dari render (ditutup di [`poll`]).
    pub close_tabs: Vec<usize>,
    /// Dialog Create Pull Request yang terbuka.
    pub create_pr: Option<super::git_review_create::CreatePrDialog>,
}

impl Default for GitUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl GitUiState {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        // Sisa checkout review dari sesi sebelumnya (aplikasi ditutup di tengah review).
        std::thread::spawn(|| {
            review::local::sweep_review_worktrees(&review::local::review_worktree_base())
        });
        Self {
            store: GitRepoStore::load(GitRepoStore::default_file()),
            repos: Vec::new(),
            repos_loaded: false,
            repo_ui: HashMap::new(),
            extras: HashMap::new(),
            confirm: None,
            clone_dialog: None,
            clone_busy: false,
            clone_cancel: Arc::new(AtomicBool::new(false)),
            clone_progress: None,
            clone_ask: None,
            clone_answer_tx: None,
            clone_sign_in_cancelled: false,
            show_other_repos: false,
            mrs: Vec::new(),
            mr_errors: Vec::new(),
            mrs_loading: false,
            mrs_loaded_at: None,
            mr_filter: String::new(),
            bulk: Default::default(),
            review_layout: Default::default(),
            repair_host: None,
            reviews: HashMap::new(),
            graphs: HashMap::new(),
            avatars: Default::default(),
            md_cache: Default::default(),
            github_token_draft: String::new(),
            gitlab_token_draft: String::new(),
            access_cache: None,
            tx,
            rx,
            pending: 0,
            was_focused: true,
            confirmed_close_conflict: None,
            close_tabs: Vec::new(),
            create_pr: None,
        }
    }

    pub fn entry(&self, key: &str) -> Option<&RepoEntry> {
        self.repos.iter().find(|r| r.key == key)
    }

    /// Working tree repository `key`, bila ada di komputer ini.
    pub fn path_of(&self, key: &str) -> Option<PathBuf> {
        self.entry(key).and_then(|r| r.path.clone())
    }

    /// Kunci repository yang working tree-nya `path`.
    pub fn key_for_path(&self, path: &Path) -> Option<String> {
        self.repos
            .iter()
            .find(|r| r.path.as_deref() == Some(path))
            .map(|r| r.key.clone())
    }

    /// State sidebar repository `key` (dibuat bila belum ada).
    pub fn ui_mut(&mut self, key: &str) -> &mut RepoUi {
        if !self.repo_ui.contains_key(key) {
            let ui = RepoUi::new(self.store.prefs.get(key));
            self.repo_ui.insert(key.to_string(), ui);
        }
        self.repo_ui.get_mut(key).expect("repo ui inserted above")
    }

    pub fn ui(&self, key: &str) -> Option<&RepoUi> {
        self.repo_ui.get(key)
    }

    pub fn is_busy(&self, key: &str) -> bool {
        self.ui(key).is_some_and(RepoUi::is_busy)
    }

    pub fn has_pending(&self) -> bool {
        self.pending > 0
            || self.bulk.run.is_some()
            || self.reviews.values().any(ReviewRun::is_running)
    }

    /// Job yang mengirim satu hasil tambahan lewat `tx` (mis. push lalu
    /// create pull request): hitung supaya repaint tetap berjalan.
    pub(crate) fn expect_extra_result(&mut self) {
        self.pending += 1;
    }

    pub(crate) fn spawn(&mut self, job: impl FnOnce() -> JobResult + Send + 'static) {
        self.spawn_or(job, None);
    }

    /// Seperti [`spawn`](Self::spawn); bila job panic, `on_panic` dikirim
    /// sebagai gantinya (mis. `Op` dengan error supaya `busy` repository
    /// lepas). Tanpa `on_panic` dikirim [`JobResult::Panicked`], jadi
    /// `pending` tetap turun.
    pub(crate) fn spawn_or(
        &mut self,
        job: impl FnOnce() -> JobResult + Send + 'static,
        on_panic: Option<JobResult>,
    ) {
        self.pending += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(run_job_catching(job, on_panic));
        });
    }

    pub fn save_store(&self) -> Result<(), String> {
        self.store.save().map_err(|e| {
            log::warn!("[GIT] cannot save {}: {e}", crate::git::repos::FILE_NAME);
            format!("Cannot save Git settings: {e}")
        })
    }

    /// Simpan sub-tab dan status buka/tutup repository `key`.
    pub fn remember_ui(&mut self, key: &str) {
        let Some(ui) = self.repo_ui.get(key) else {
            return;
        };
        let (sub, expanded) = (ui.sub.key().to_string(), ui.expanded);
        let p = self.store.prefs.entry(key.to_string()).or_default();
        if p.sub == sub && p.expanded == expanded {
            return;
        }
        p.sub = sub;
        p.expanded = expanded;
        let _ = self.save_store();
    }

    /// Akses provider (token dari keychain), di-cache supaya keychain tidak
    /// dibaca setiap frame.
    pub fn provider_access(&mut self) -> ProviderAccess {
        if self.access_cache.is_none() {
            self.access_cache = Some(ProviderAccess::load(&self.store.settings.gitlab_url));
        }
        self.access_cache.clone().unwrap_or_default()
    }

    /// Baca ulang token/URL pada pemakaian berikutnya.
    pub fn invalidate_access(&mut self) {
        self.access_cache = None;
    }
}

// ─── Daftar repository ──────────────────────────────────────────────────────

fn collect_http_folders(
    folders: &[crate::http_collection::HttpFolder],
    workspace: &str,
    project: Option<&str>,
    out: &mut Vec<LinkSource>,
) {
    for f in folders {
        if f.has_repository() {
            out.push(LinkSource {
                kind: LinkKind::HttpFolder,
                id: f.id.clone(),
                label: format!("{workspace} / {}", f.name),
                url: f.shared_repo_url().map(str::to_string),
                path: f.local_repo_path(),
                project: project.map(str::to_string),
            });
        }
        collect_http_folders(&f.children, workspace, project, out);
    }
}

/// Project pemilik koneksi `conn_id`.
fn project_of_connection(t: &Tabular, conn_id: i64) -> Option<String> {
    t.connections
        .iter()
        .find(|c| c.id == Some(conn_id))
        .and_then(|c| super::project_ui::project_for_connection(t, c))
        .map(|p| p.id.clone())
}

/// Kumpulkan semua pemakai repository: group diagram (tab terbuka dan file
/// tersimpan), folder HTTP API, project, dan folder yang ditambahkan di Git.
/// Setiap sumber membawa project pemiliknya untuk tampilan per project.
pub fn collect_sources(t: &Tabular) -> Vec<LinkSource> {
    let mut out = Vec::new();
    let mut seen_groups = std::collections::HashSet::new();
    let mut add_state = |db: &str,
                         project: Option<String>,
                         state: &crate::models::structs::DiagramState,
                         out: &mut Vec<LinkSource>| {
        for g in &state.groups {
            if !g.has_repository() || !seen_groups.insert(g.id.clone()) {
                continue;
            }
            out.push(LinkSource {
                kind: LinkKind::Diagram,
                id: g.id.clone(),
                label: format!("{} ({db})", g.title),
                url: g.shared_repo_url().map(str::to_string),
                path: g.local_repo_path(),
                project: project.clone(),
            });
        }
    };
    for tab in &t.query_tabs {
        if let (Some(db), Some(state)) = (tab.database_name.as_deref(), tab.diagram_state.as_ref())
        {
            let project = tab
                .connection_id
                .and_then(|id| project_of_connection(t, id));
            add_state(db, project, state, &mut out);
        }
    }
    if let Some(dir) = t
        .get_diagram_path(0, "_")
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        for (conn_id, db, _, state) in crate::repo_links::load_diagram_files(&dir) {
            add_state(&db, project_of_connection(t, conn_id), &state, &mut out);
        }
    }
    for ws in &t.yaak_workspaces {
        let project = super::project_ui::project_of_workspace(t, &ws.id).map(|p| p.id.clone());
        collect_http_folders(&ws.folders, &ws.name, project.as_deref(), &mut out);
    }
    for p in &t.projects.list {
        if let Some(url) = p.repo_url.as_deref().filter(|u| !u.trim().is_empty()) {
            out.push(LinkSource {
                kind: LinkKind::Project,
                id: p.id.clone(),
                label: p.name.clone(),
                url: Some(url.to_string()),
                path: None,
                project: Some(p.id.clone()),
            });
        }
    }
    for m in &t.git.store.repos {
        out.push(LinkSource {
            kind: LinkKind::Manual,
            id: m.path.clone(),
            label: m.path.clone(),
            url: None,
            path: Some(m.path.clone()),
            project: m.project_id.clone(),
        });
    }
    out
}

/// Project yang dipilih di switcher (id, nama).
/// Repository sasaran perintah Git dari palette/menu: repo tab Git aktif,
/// lalu satu-satunya repo project aktif, lalu satu-satunya repo yang terbuka
/// di sidebar. Tidak pernah menebak bila ada lebih dari satu kandidat.
pub(crate) fn command_repo_key(t: &Tabular) -> Result<String, String> {
    let local: Vec<&RepoEntry> = t.git.repos.iter().filter(|r| r.path.is_some()).collect();
    if let Some(view) = t
        .query_tabs
        .get(super::split_view::focused_tab_index(t))
        .and_then(|tab| tab.git_state.as_ref())
        .map(|s| &s.view)
    {
        let key = match view {
            GitView::FileDiff { key, .. }
            | GitView::Graph { key, .. }
            | GitView::Conflict { key, .. }
            | GitView::Rebase { key, .. } => Some(key.clone()),
            GitView::Commit { repo, .. }
            | GitView::RangeDiff { repo, .. }
            | GitView::FileHistory { repo, .. } => local
                .iter()
                .find(|r| r.path.as_ref() == Some(repo))
                .map(|r| r.key.clone()),
            GitView::MergeRequest { .. } => None,
        };
        if let Some(key) = key {
            return Ok(key);
        }
    }
    let single = |repos: Vec<&&RepoEntry>| (repos.len() == 1).then(|| repos[0].key.clone());
    if let Some((pid, _)) = active_project(t)
        && let Some(key) = single(local.iter().filter(|r| r.in_project(&pid)).collect())
    {
        return Ok(key);
    }
    if local.len() == 1 {
        return Ok(local[0].key.clone());
    }
    single(
        local
            .iter()
            .filter(|r| t.git.ui(&r.key).is_some_and(|u| u.expanded))
            .collect(),
    )
    .ok_or_else(|| "Choose a repository in the Git sidebar first".to_string())
}

/// Sasaran perintah Git dari palette/menu. Memuat daftar repo bila belum
/// dimuat (perintah bisa dipakai tanpa membuka sidebar Git). `needs_status`:
/// Push/Commit butuh status repo; bila belum ada, status dimuat dan perintah
/// ditolak dengan pesan, bukan diam saja atau salah melapor.
pub(crate) fn command_target(t: &mut Tabular, needs_status: bool) -> Result<String, String> {
    if !t.git.repos_loaded {
        reload_repos(t);
    }
    let key = command_repo_key(t)?;
    if needs_status && t.git.ui(&key).and_then(|u| u.status.as_ref()).is_none() {
        refresh_status_of(t, &key);
        return Err("Repository status is still loading; try again in a moment".to_string());
    }
    Ok(key)
}

pub fn active_project(t: &Tabular) -> Option<(String, String)> {
    super::project_ui::active(t).map(|p| (p.id.clone(), p.name.clone()))
}

/// Repository yang tampil: (milik project aktif, lainnya). Tanpa project aktif
/// semua masuk daftar pertama.
pub fn visible_repos(t: &Tabular) -> (Vec<RepoEntry>, Vec<RepoEntry>) {
    match active_project(t) {
        Some((id, _)) => t.git.repos.iter().cloned().partition(|r| r.in_project(&id)),
        None => (t.git.repos.clone(), Vec::new()),
    }
}

/// Susun ulang daftar repository dan muat status repository yang tampil.
pub fn reload_repos(t: &mut Tabular) {
    let sources = collect_sources(t);
    let repos = crate::git::repos::merge(&sources, crate::repo_scan::git_remote_url);
    let git = &mut t.git;
    git.repos = repos;
    git.repos_loaded = true;
    let active_ok = git
        .store
        .active
        .as_deref()
        .is_some_and(|k| git.repos.iter().any(|r| r.key == k));
    if !active_ok {
        git.store.active = git
            .repos
            .iter()
            .find(|r| r.path.is_some())
            .map(|r| r.key.clone());
    }
    let (mine, _) = visible_repos(t);
    // Repository satu-satunya langsung dibuka seperti VS Code.
    if mine.len() == 1 && !t.git.store.prefs.contains_key(&mine[0].key) {
        t.git.ui_mut(&mine[0].key).expanded = true;
    }
    let few = mine.len() <= MAX_AUTO_STATUS;
    for r in mine.iter().filter(|r| r.path.is_some()) {
        let expanded = t.git.ui_mut(&r.key).expanded;
        if expanded {
            refresh_all(t, &r.key);
        } else if few {
            refresh_status_of(t, &r.key);
        }
    }
}

/// Jadikan `key` repository terfokus (dipakai sebagai default aksi global).
pub fn focus_repo(t: &mut Tabular, key: &str) {
    if t.git.store.active.as_deref() == Some(key) {
        return;
    }
    t.git.store.active = Some(key.to_string());
    if let Err(e) = t.git.save_store() {
        t.toasts.error(e);
    }
}

/// Buka/tutup section repository; saat dibuka muat semua datanya.
pub fn set_expanded(t: &mut Tabular, key: &str, expanded: bool) {
    let ui = t.git.ui_mut(key);
    if ui.expanded == expanded {
        return;
    }
    ui.expanded = expanded;
    t.git.remember_ui(key);
    if expanded {
        focus_repo(t, key);
        refresh_all(t, key);
        if t.git.ui_mut(key).sub == GitSubMenu::Review {
            load_mrs(t, Some(key.to_string()));
        }
    }
}

/// Ganti sub-tab repository `key`.
pub fn set_sub(t: &mut Tabular, key: &str, sub: GitSubMenu) {
    let ui = t.git.ui_mut(key);
    if ui.sub == sub {
        return;
    }
    ui.sub = sub;
    let (needs_log, needs_mrs) = (
        ui.commits.is_empty(),
        ui.mrs_loaded_at.is_none() && !ui.mrs_mine,
    );
    t.git.remember_ui(key);
    focus_repo(t, key);
    match sub {
        GitSubMenu::Review if needs_mrs => load_mrs(t, Some(key.to_string())),
        GitSubMenu::History if needs_log => refresh_log(t, key, true),
        GitSubMenu::Changes => refresh_status_of(t, key),
        GitSubMenu::Files if t.git.ui_mut(key).files.is_none() => refresh_files(t, key),
        _ => {}
    }
}

/// Tambah folder lokal (harus berada di dalam repository git). Bila sebuah
/// project sedang dipilih, folder dicatat sebagai milik project itu.
pub fn add_folder(t: &mut Tabular, dir: &Path) {
    add_folders(t, std::slice::from_ref(&dir.to_path_buf()));
}

/// Tambahkan banyak folder repository ke project aktif; store disimpan sekali.
/// Mengembalikan root repository yang berhasil ditambahkan (urutan masukan,
/// tanpa duplikat).
pub fn add_folders(t: &mut Tabular, dirs: &[PathBuf]) -> Vec<PathBuf> {
    let (roots, errors) = resolve_roots(dirs);
    for (_, message) in errors {
        t.toasts.error(message);
    }
    if roots.is_empty() {
        return roots;
    }
    let project = active_project(t).map(|(id, _)| id);
    for root in &roots {
        let root_s = root.to_string_lossy().to_string();
        t.git.store.add_to_project(&root_s, project.as_deref());
    }
    if let Err(e) = t.git.save_store() {
        t.toasts.error(e);
    }
    reload_repos(t);
    let keys: Vec<String> = roots
        .iter()
        .filter_map(|root| {
            t.git
                .repos
                .iter()
                .find(|r| r.path.as_ref().is_some_and(|p| same_dir(p, root)))
                .map(|r| r.key.clone())
        })
        .collect();
    for k in repos_to_expand(&keys) {
        set_expanded(t, k, true);
        focus_repo(t, k);
    }
    roots
}

/// Hanya satu repository baru yang dibuka dan difokuskan. Membuka puluhan
/// repository sekaligus berarti puluhan simpan store dan job git, dan status
/// "expanded" itu memicu refresh semuanya di setiap start.
fn repos_to_expand(keys: &[String]) -> &[String] {
    if keys.len() == 1 { keys } else { &[] }
}

/// Resolusi root repository saja, tanpa menyentuh `Tabular` (agar bisa diuji).
/// Hasil: root unik menurut [`same_dir`], dan `(folder, pesan error)` per kegagalan.
pub(super) fn resolve_roots(dirs: &[PathBuf]) -> (Vec<PathBuf>, Vec<(PathBuf, String)>) {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut errors = Vec::new();
    for dir in dirs {
        match ops::discover_root(dir) {
            Ok(root) => {
                if !roots.iter().any(|r| same_dir(r, &root)) {
                    roots.push(root);
                }
            }
            Err(GitError::NotARepo(_)) | Err(GitError::Command { .. }) => errors.push((
                dir.clone(),
                format!(
                    "{} is not inside a git repository. Use \"Init repository\" to create one.",
                    dir.display()
                ),
            )),
            Err(e) => errors.push((dir.clone(), e.to_string())),
        }
    }
    (roots, errors)
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

pub fn init_repo(t: &mut Tabular, dir: PathBuf) {
    match ops::init(&dir) {
        Ok(()) => {
            t.toasts
                .success(format!("Initialized git repository in {}", dir.display()));
            add_folder(t, &dir);
        }
        Err(e) => t.toasts.error(e.to_string()),
    }
}

pub fn remove_repo(t: &mut Tabular, key: &str) {
    let Some(entry) = t.git.entry(key).cloned() else {
        return;
    };
    for link in entry.links.iter().filter(|l| l.kind == LinkKind::Manual) {
        t.git.store.remove(&link.id);
    }
    if t.git.store.active.as_deref() == Some(key) {
        t.git.store.active = None;
    }
    t.git.store.prefs.remove(key);
    t.git.repo_ui.remove(key);
    if let Err(e) = t.git.save_store() {
        t.toasts.error(e);
    }
    reload_repos(t);
}

/// Catat repository `key` sebagai milik project aktif (folder manual).
pub fn add_to_active_project(t: &mut Tabular, key: &str) {
    let (Some((pid, pname)), Some(path)) = (active_project(t), t.git.path_of(key)) else {
        return;
    };
    let path_s = path.to_string_lossy().to_string();
    if !t.git.store.add_to_project(&path_s, Some(&pid))
        && let Some(r) = t
            .git
            .store
            .repos
            .iter_mut()
            .find(|r| same_dir(Path::new(&r.path), &path))
    {
        r.project_id = Some(pid);
    }
    if let Err(e) = t.git.save_store() {
        t.toasts.error(e);
        return;
    }
    t.toasts.success(format!("Added to project {pname}"));
    reload_repos(t);
}

/// Pakai folder repository ini untuk group diagram / folder API tertaut yang
/// belum punya folder di komputer ini.
pub fn link_folder_to_items(t: &mut Tabular, key: &str) {
    let Some(entry) = t.git.entry(key).cloned() else {
        return;
    };
    let Some(path) = entry.path.clone() else {
        return;
    };
    match crate::git::repos::assign_folder(&entry, &path) {
        Ok(0) => {}
        Ok(n) => {
            t.toasts
                .success(format!("Project folder set for {n} linked item(s)"));
            reload_repos(t);
        }
        Err(e) => t.toasts.error(e),
    }
}

// ─── Refresh status/branch/log ──────────────────────────────────────────────

pub fn refresh_all(t: &mut Tabular, key: &str) {
    refresh_status_of(t, key);
    refresh_branches(t, key);
    super::git_extras_ui::refresh(t, key);
    let ui = t.git.ui_mut(key);
    if ui.sub == GitSubMenu::History || !ui.commits.is_empty() {
        refresh_log(t, key, true);
    }
}

/// Refresh status semua repository yang sedang dibuka (dipanggil saat tab Git
/// dipilih lagi).
pub fn refresh_status(t: &mut Tabular) {
    let keys: Vec<String> = t
        .git
        .repo_ui
        .iter()
        .filter(|(_, u)| u.expanded && !u.is_busy())
        .map(|(k, _)| k.clone())
        .collect();
    for k in keys {
        refresh_status_of(t, &k);
    }
}

pub fn refresh_status_of(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let git = &mut t.git;
    let ui = git.ui_mut(key);
    if ui.status_loading {
        return;
    }
    ui.status_loading = true;
    let key = key.to_string();
    git.spawn(move || JobResult::Status {
        key,
        res: status::read(&path).map(|s| {
            let st = crate::git::history_ops::state(&path).unwrap_or_default();
            (s, st)
        }),
    });
}

pub fn refresh_branches(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let key = key.to_string();
    t.git.spawn(move || JobResult::Branches {
        key,
        res: crate::git::branch::list(&path),
    });
}

/// Muat riwayat branch aktif; `reset` memulai dari commit terbaru.
pub fn refresh_log(t: &mut Tabular, key: &str, reset: bool) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let git = &mut t.git;
    let ui = git.ui_mut(key);
    if ui.commits_loading {
        return;
    }
    let skip = if reset { 0 } else { ui.commits.len() };
    ui.commits_loading = true;
    let key = key.to_string();
    git.spawn(move || JobResult::Log {
        key,
        skip,
        res: gitlog::page(&path, None, skip, gitlog::PAGE_SIZE),
    });
}

/// Muat ulang daftar file working tree repository `key` (submenu Files).
pub fn refresh_files(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let ui = t.git.ui_mut(key);
    if ui.files_loading {
        return;
    }
    ui.files_loading = true;
    let key = key.to_string();
    t.git.spawn(move || JobResult::Files {
        key,
        res: crate::git::files::list_files(&path),
    });
}

// ─── Operasi yang mengubah repository ───────────────────────────────────────

/// Jalankan operasi di repository `key`. Hanya satu operasi per repository
/// pada satu waktu; repository lain tetap bisa dipakai.
pub fn run_op(
    t: &mut Tabular,
    key: &str,
    label: &str,
    op: impl FnOnce(&Path, &AtomicBool) -> Result<String, GitError> + Send + 'static,
) {
    let Some(path) = t.git.path_of(key) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    let git = &mut t.git;
    let ui = git.ui_mut(key);
    if ui.is_busy() {
        t.toasts
            .info("Another git operation is still running in this repository");
        return;
    }
    ui.busy = Some(label.to_string());
    ui.last_error = None;
    ui.cancel.store(false, Ordering::SeqCst);
    let cancel = ui.cancel.clone();
    let label = label.to_string();
    let key = key.to_string();
    log::info!("[GIT] {label} in {}", path.display());
    let fallback = op_panicked(&key, &label);
    git.spawn_or(
        move || JobResult::Op {
            res: op(&path, &cancel),
            key,
            label,
        },
        Some(fallback),
    );
}

/// Jalankan `op` dengan [`NetCtx`] yang meneruskan progres (dan pertanyaan
/// askpass bila `exe` ada) ke UI lewat `tx` sebagai [`JobResult::Net`].
/// Semua event terkirim sebelum fungsi kembali, jadi tiba sebelum hasil job.
fn with_net_ctx<R>(
    tx: mpsc::Sender<JobResult>,
    key: Option<String>,
    cancel: &AtomicBool,
    answers: mpsc::Receiver<AskAnswer>,
    exe: Option<PathBuf>,
    op: impl FnOnce(&NetCtx) -> R,
) -> R {
    let (ev_tx, ev_rx) = mpsc::channel::<NetEvent>();
    let forward = std::thread::spawn(move || {
        for event in ev_rx {
            if tx
                .send(JobResult::Net {
                    key: key.clone(),
                    event,
                })
                .is_err()
            {
                break;
            }
        }
    });
    let ctx = NetCtx {
        cancel,
        events: Some(&ev_tx),
        answers: exe.as_ref().map(|_| &answers),
        askpass_exe: exe.as_deref(),
    };
    let res = op(&ctx);
    drop(ev_tx);
    let _ = forward.join();
    res
}

/// Executable Tabular untuk askpass, hanya bila pengaturan "Ask for
/// credentials in Tabular" aktif.
fn askpass_exe(t: &Tabular) -> Option<PathBuf> {
    if !t.git.store.settings.in_app_credentials {
        return None;
    }
    std::env::current_exe()
        .map_err(|e| log::warn!("[GIT] cannot resolve the Tabular executable for askpass: {e}"))
        .ok()
}

/// Seperti [`run_op`], tetapi untuk operasi jaringan: `op` menerima
/// [`NetCtx`] dengan progres, dan dengan pertanyaan masuk bila
/// `in_app_credentials` aktif.
pub fn run_net_op(
    t: &mut Tabular,
    key: &str,
    label: &str,
    op: impl FnOnce(&Path, &NetCtx) -> Result<String, GitError> + Send + 'static,
) {
    let Some(path) = t.git.path_of(key) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    let exe = askpass_exe(t);
    let git = &mut t.git;
    let tx = git.tx.clone();
    let ui = git.ui_mut(key);
    if ui.is_busy() {
        t.toasts
            .info("Another git operation is still running in this repository");
        return;
    }
    ui.busy = Some(label.to_string());
    ui.last_error = None;
    ui.cancel.store(false, Ordering::SeqCst);
    ui.progress = None;
    ui.ask = None;
    ui.net_op = true;
    ui.sign_in_cancelled = false;
    let (answer_tx, answer_rx) = mpsc::channel();
    ui.answer_tx = exe.is_some().then_some(answer_tx);
    let cancel = ui.cancel.clone();
    let label = label.to_string();
    let key = key.to_string();
    log::info!("[GIT] {label} in {}", path.display());
    let fallback = op_panicked(&key, &label);
    git.spawn_or(
        move || {
            let res = with_net_ctx(tx, Some(key.clone()), &cancel, answer_rx, exe, |ctx| {
                op(&path, ctx)
            });
            JobResult::Op { res, key, label }
        },
        Some(fallback),
    );
}

/// Kirim jawaban pertanyaan masuk (`None` = batal) ke operasi `key`
/// (`None` = clone). Teks jawaban ditimpa nol setelah dipakai.
pub fn answer_ask(t: &mut Tabular, key: Option<&str>, value: Option<String>) {
    let cancelled = value.is_none();
    let mut answer = AskAnswer {
        id: String::new(),
        value,
    };
    let git = &mut t.git;
    let (ask, tx) = match key {
        Some(k) => {
            let ui = git.ui_mut(k);
            let ask = ui.ask.take();
            if cancelled && ask.is_some() {
                ui.sign_in_cancelled = true;
            }
            (ask, ui.answer_tx.clone())
        }
        None => {
            let ask = git.clone_ask.take();
            if cancelled && ask.is_some() {
                git.clone_sign_in_cancelled = true;
            }
            (ask, git.clone_answer_tx.clone())
        }
    };
    let Some(ask) = ask else {
        return;
    };
    answer.id = ask.req.id.clone();
    if let Some(tx) = tx {
        let _ = tx.send(answer);
    }
}

/// Terapkan progres/pertanyaan dari operasi jaringan.
fn apply_net_event(t: &mut Tabular, key: Option<String>, event: NetEvent) {
    let git = &mut t.git;
    let (progress, ask, tx) = match &key {
        Some(k) => {
            let ui = git.ui_mut(k);
            (&mut ui.progress, &mut ui.ask, ui.answer_tx.clone())
        }
        None => (
            &mut git.clone_progress,
            &mut git.clone_ask,
            git.clone_answer_tx.clone(),
        ),
    };
    match event {
        NetEvent::Progress(p) => *progress = Some(p),
        NetEvent::Ask(req) => {
            // Pertanyaan lama yang belum dijawab dibatalkan supaya kliennya
            // tidak menunggu sampai batas waktu.
            if let (Some(old), Some(tx)) = (ask.take(), tx.as_ref()) {
                let _ = tx.send(AskAnswer {
                    id: old.req.id.clone(),
                    value: None,
                });
            }
            *ask = Some(PendingAsk {
                key: key.clone(),
                req,
                input: String::new(),
            });
        }
    }
}

/// Batalkan semua fetch/pull/push/clone yang sedang berjalan (perintah
/// "Git: Cancel Network Operation"). Mengembalikan jumlah operasi.
pub fn cancel_network_ops(t: &mut Tabular) -> usize {
    let mut n = 0;
    for u in t.git.repo_ui.values() {
        if u.net_op && u.busy.is_some() {
            u.cancel.store(true, Ordering::SeqCst);
            n += 1;
        }
    }
    if t.git.clone_busy {
        t.git.clone_cancel.store(true, Ordering::SeqCst);
        n += 1;
    }
    n
}

pub fn cancel_op(t: &mut Tabular, key: &str) {
    if let Some(ui) = t.git.repo_ui.get(key) {
        ui.cancel.store(true, Ordering::SeqCst);
    }
}

pub fn stage(t: &mut Tabular, key: &str, paths: Vec<String>) {
    run_op(t, key, "Stage", move |p, _| {
        ops::stage(p, &paths).map(|_| String::new())
    });
}

pub fn unstage(t: &mut Tabular, key: &str, paths: Vec<String>) {
    let has_head = t
        .git
        .ui(key)
        .and_then(|u| u.status.as_ref())
        .is_some_and(|s| s.head_oid.is_some());
    run_op(t, key, "Unstage", move |p, _| {
        ops::unstage(p, &paths, has_head).map(|_| String::new())
    });
}

/// Label operasi parsial (juga dipakai untuk menahan toast sukses).
const PARTIAL_LABELS: [&str; 3] = ["Stage lines", "Unstage lines", "Discard lines"];

/// Stage/unstage/buang hunk atau baris terpilih dari tab diff file.
pub fn partial(t: &mut Tabular, key: &str, path: String, op: PartialOp, shown: String, pick: Pick) {
    let label = match op {
        PartialOp::Stage => PARTIAL_LABELS[0],
        PartialOp::Unstage => PARTIAL_LABELS[1],
        PartialOp::Discard => PARTIAL_LABELS[2],
    };
    run_op(t, key, label, move |p, _| {
        ops::apply_partial(p, &path, op, &shown, &pick).map(|_| String::new())
    });
}

/// Mulai operasi parsial dari state tab diff: Stage/Unstage langsung,
/// Discard lewat dialog konfirmasi.
pub(crate) fn start_partial(
    t: &mut Tabular,
    key: &str,
    path: &str,
    st: &GitTabState,
    op: PartialOp,
    pick: Pick,
) {
    let shown = st.raw_patch.clone();
    if op != PartialOp::Discard {
        partial(t, key, path.to_string(), op, shown, pick);
        return;
    }
    let count = match &pick {
        Pick::Lines(set) => set.len(),
        Pick::Hunk(h) => st
            .file_patch
            .as_ref()
            .and_then(|p| p.hunks.get(*h))
            .map_or(0, |h| {
                h.lines
                    .iter()
                    .filter(|l| l.kind != crate::git::patch::LineKind::Context)
                    .count()
            }),
    };
    t.git.confirm = Some((
        key.to_string(),
        SidebarConfirm::DiscardLines {
            path: path.to_string(),
            shown,
            pick,
            count,
        },
    ));
}

/// Perintah palette "Git: Stage/Unstage/Discard Selected Lines": bekerja
/// pada tab diff file di panel yang sedang fokus dengan pilihan barisnya.
pub(crate) fn run_partial_command(t: &mut Tabular, op: PartialOp) -> Result<(), String> {
    let idx = super::split_view::focused_tab_index(t);
    let st = t
        .query_tabs
        .get(idx)
        .and_then(|q| q.git_state.as_ref())
        .filter(|s| matches!(s.view, GitView::FileDiff { .. }))
        .cloned()
        .ok_or("Open a file diff in the Git tab first")?;
    let GitView::FileDiff {
        key, path, source, ..
    } = &st.view
    else {
        return Err("Open a file diff in the Git tab first".into());
    };
    if let Some(block) = st.partial_block {
        return Err(block.reason().into());
    }
    match (op, source) {
        (PartialOp::Unstage, DiffSource::Staged) => {}
        (PartialOp::Stage | PartialOp::Discard, DiffSource::Worktree) => {}
        (PartialOp::Unstage, _) => {
            return Err("Open the staged diff of the file to unstage lines".into());
        }
        _ => return Err("Open the working tree diff of the file to stage or discard lines".into()),
    }
    if st.selection.is_empty() {
        return Err("Select lines in the diff first".into());
    }
    let pick = Pick::Lines(st.selection.clone());
    start_partial(t, key, path, &st, op, pick);
    Ok(())
}

/// Tombol di header hunk per jenis diff.
pub(crate) fn hunk_buttons(source: DiffSource) -> &'static [&'static str] {
    match source {
        DiffSource::Worktree => &["Stage hunk", "Discard hunk"],
        DiffSource::Staged => &["Unstage hunk"],
        DiffSource::Untracked | DiffSource::Conflict => &[],
    }
}

/// Isi diff satu file lokal sesuai sumbernya (dipanggil dari thread job).
fn load_file_patch(
    repo: &Path,
    path: &str,
    orig: Option<&str>,
    source: DiffSource,
) -> Result<String, GitError> {
    match source {
        DiffSource::Staged => diff::staged(repo, path, orig),
        DiffSource::Untracked => diff::untracked(repo, path),
        DiffSource::Worktree | DiffSource::Conflict => diff::worktree(repo, path),
    }
}

/// Muat ulang semua tab diff file milik repository `key` (setelah operasi
/// yang mengubah index/working tree).
pub fn reload_file_diffs(t: &mut Tabular, key: &str) {
    let mut jobs = Vec::new();
    for tab in &mut t.query_tabs {
        let Some(st) = tab.git_state.as_mut() else {
            continue;
        };
        if let GitView::FileDiff {
            key: k,
            repo,
            path,
            orig,
            source,
        } = &st.view
            && k == key
        {
            jobs.push((tab.id, repo.clone(), path.clone(), orig.clone(), *source));
            st.loading = true;
        }
    }
    for (tab_id, repo, path, orig, source) in jobs {
        t.git.spawn(move || JobResult::Patch {
            tab_id,
            res: load_file_patch(&repo, &path, orig.as_deref(), source),
        });
    }
}

pub fn commit(t: &mut Tabular, key: &str) {
    let ui = t.git.ui_mut(key);
    let msg = ui.commit_message.trim().to_string();
    let amend = ui.amend;
    let st = ui.status.clone().unwrap_or_default();
    if msg.is_empty() && !amend {
        t.toasts.error("Enter a commit message");
        return;
    }
    let stage_all = st.staged.is_empty() && !amend;
    if stage_all && st.unstaged.is_empty() && st.untracked.is_empty() {
        t.toasts.info("Nothing to commit");
        return;
    }
    run_op(t, key, "Commit", move |p, _| {
        if stage_all {
            // Seperti VS Code: tanpa file staged, commit semua perubahan.
            ops::stage_all(p)?;
        }
        let msg = if msg.is_empty() {
            gitlog::message(p, "HEAD")?
        } else {
            msg
        };
        ops::commit(p, &msg, amend)
    });
}

pub fn fetch(t: &mut Tabular, key: &str) {
    let s = &t.git.store.settings;
    let (prune, prune_tags) = (s.fetch_prune, s.fetch_prune_tags);
    run_net_op(t, key, "Fetch", move |p, c| {
        crate::git::history_ops::fetch(p, None, prune, prune_tags, c).map(|_| String::new())
    });
}

/// Fetch semua repository yang tampil dan punya folder lokal.
pub fn fetch_all(t: &mut Tabular) {
    let (mine, _) = visible_repos(t);
    for r in mine.iter().filter(|r| r.path.is_some()) {
        if !t.git.is_busy(&r.key) {
            fetch(t, &r.key);
        }
    }
}

pub fn pull(t: &mut Tabular, key: &str) {
    let rebase = t.git.store.settings.pull_rebase;
    run_net_op(t, key, "Pull", move |p, c| ops::pull(p, rebase, c));
}

pub fn push(t: &mut Tabular, key: &str) {
    let Some(st) = t.git.ui(key).and_then(|u| u.status.clone()) else {
        return;
    };
    let Some(branch) = st.branch.clone() else {
        t.toasts.error("Cannot push a detached HEAD");
        return;
    };
    let has_upstream = st.upstream.is_some();
    run_net_op(t, key, "Push", move |p, c| {
        ops::push(p, &branch, has_upstream, c).map(|_| String::new())
    });
}

pub fn checkout(t: &mut Tabular, key: &str, name: String, remote: bool) {
    run_op(t, key, "Checkout", move |p, _| {
        if remote {
            ops::checkout_remote(p, &name)
        } else {
            ops::checkout(p, &name)
        }
        .map(|_| String::new())
    });
}

pub fn create_branch(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let name = t.git.ui_mut(key).new_branch.trim().to_string();
    if !ops::is_valid_branch_name(&path, &name) {
        t.toasts
            .error(format!("\"{name}\" is not a valid branch name"));
        return;
    }
    t.git.ui_mut(key).new_branch.clear();
    run_op(t, key, "Create branch", move |p, _| {
        ops::create_branch(p, &name, true).map(|_| String::new())
    });
}

/// Lanjutkan merge/rebase/cherry-pick yang berhenti.
/// Hapus file pesan rebase interaktif setelah repo kembali bersih.
fn cleanup_rebase_files(p: &std::path::Path) {
    if crate::git::history_ops::state(p).ok() == Some(crate::git::history_ops::RepoState::Clean) {
        crate::git::rebase_todo::cleanup(p);
    }
}

pub fn continue_operation(t: &mut Tabular, key: &str) {
    let st = t.git.ui_mut(key).repo_state;
    run_op(t, key, "Continue", move |p, _| {
        crate::git::history_ops::continue_op(p, st)?;
        cleanup_rebase_files(p);
        Ok(String::new())
    });
}

pub fn confirm_sidebar(t: &mut Tabular, key: &str, c: SidebarConfirm) {
    match c {
        SidebarConfirm::DiscardTracked(paths) => run_op(t, key, "Discard changes", move |p, _| {
            ops::discard_tracked(p, &paths).map(|_| String::new())
        }),
        SidebarConfirm::DiscardUntracked(paths) => {
            run_op(t, key, "Discard untracked files", move |p, _| {
                ops::discard_untracked(p, &paths).map(|_| String::new())
            })
        }
        SidebarConfirm::RemoveBranch { name, force } => {
            run_op(t, key, "Remove branch", move |p, _| {
                ops::remove_branch(p, &name, force).map(|_| String::new())
            })
        }
        SidebarConfirm::Checkout { name, remote } => checkout(t, key, name, remote),
        SidebarConfirm::RemoveRepo => remove_repo(t, key),
        SidebarConfirm::AbortOperation(st) => run_op(t, key, "Abort", move |p, _| {
            crate::git::history_ops::abort_op(p, st)?;
            cleanup_rebase_files(p);
            Ok(String::new())
        }),
        SidebarConfirm::DiscardLines {
            path, shown, pick, ..
        } => partial(t, key, path, PartialOp::Discard, shown, pick),
        SidebarConfirm::ConflictTakeSide { tab_id, side, .. } => {
            run_whole_action(t, tab_id, WholeAction::Take(side))
        }
        SidebarConfirm::ConflictDelete { tab_id, .. } => {
            run_whole_action(t, tab_id, WholeAction::Delete)
        }
        SidebarConfirm::BulkMr { kind, mrs } => super::git_review_bulk::start(t, kind, mrs),
        SidebarConfirm::CloseConflict { tab_id, .. } => {
            t.git.confirmed_close_conflict = Some(tab_id);
            if let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id) {
                crate::editor::close_tab(t, idx);
            }
        }
    }
}

pub fn start_clone(t: &mut Tabular, dlg: CloneDialog) {
    let url = dlg.url.trim().to_string();
    let dest = crate::repo_scan::expand_home(dlg.dest.trim());
    if url.is_empty() || dlg.dest.trim().is_empty() {
        t.toasts
            .error("Enter a repository URL and a destination folder");
        return;
    }
    if crate::repo_scan::has_embedded_credentials(&url) {
        t.toasts.error(
            "Remove the credentials from the URL; git uses your credential helper or SSH key.",
        );
        return;
    }
    if t.git.clone_busy {
        t.toasts.info("A clone is still running");
        return;
    }
    let project = active_project(t).map(|(id, _)| id);
    let exe = askpass_exe(t);
    let git = &mut t.git;
    git.clone_busy = true;
    git.clone_cancel.store(false, Ordering::SeqCst);
    git.clone_progress = None;
    git.clone_ask = None;
    git.clone_sign_in_cancelled = false;
    let (answer_tx, answer_rx) = mpsc::channel();
    git.clone_answer_tx = exe.is_some().then_some(answer_tx);
    let tx = git.tx.clone();
    let cancel = git.clone_cancel.clone();
    let entry_key = dlg.entry_key.clone();
    log::info!(
        "[GIT] clone {} into {}",
        crate::repo_scan::redact(&url),
        dest.display()
    );
    let fallback = JobResult::Cloned {
        entry_key: entry_key.clone(),
        project: project.clone(),
        dest: dest.clone(),
        res: Err(GitError::Command {
            action: "clone".to_string(),
            detail: JOB_PANICKED.to_string(),
        }),
    };
    git.spawn_or(
        move || JobResult::Cloned {
            res: with_net_ctx(tx, None, &cancel, answer_rx, exe, |ctx| {
                ops::clone(&url, &dest, ctx)
            }),
            entry_key,
            project,
            dest,
        },
        Some(fallback),
    );
}

// ─── AI pesan commit ────────────────────────────────────────────────────────

pub fn generate_commit_message(t: &mut Tabular, key: &str) {
    let Some(path) = t.git.path_of(key) else {
        return;
    };
    let target = t.effective_default_target();
    if let Err(e) = crate::gui_glue::ai::backend_ready_for(t, target) {
        t.toasts.error(format!("AI is not configured: {e}"));
        return;
    }
    let cfg = crate::gui_glue::ai::chat_backend_for(t, target);
    let ui = t.git.ui_mut(key);
    let branch = ui.status.as_ref().and_then(|s| s.branch.clone());
    ui.commit_ai_busy = true;
    let key = key.to_string();
    t.git.spawn(move || {
        let res = (|| {
            let mut staged = diff::staged_all(&path).map_err(|e| e.to_string())?;
            if staged.trim().is_empty() {
                // Tanpa file staged, commit akan memakai semua perubahan.
                staged = crate::git::cli::run_text(
                    &path,
                    &["diff", "--no-color", "--no-ext-diff", "HEAD"],
                )
                .map_err(|e| e.to_string())?;
            }
            if staged.trim().is_empty() {
                return Err("No changes to describe".to_string());
            }
            let rx = crate::ai_assistant::request_text(
                &cfg,
                review::prompt::commit_message_system_prompt(),
                review::prompt::commit_message_user_prompt(&staged, branch.as_deref()),
            );
            rx.recv()
                .map_err(|_| "AI backend stopped without a reply".to_string())?
                .map(|m| review::prompt::clean_commit_message(&m))
        })();
        JobResult::CommitMessage { key, res }
    });
}

// ─── Tab tengah ─────────────────────────────────────────────────────────────

pub(crate) fn find_tab(t: &Tabular, pred: impl Fn(&GitTabState) -> bool) -> Option<usize> {
    t.query_tabs
        .iter()
        .position(|tab| tab.git_state.as_ref().is_some_and(&pred))
}

fn tab_by_id(t: &mut Tabular, tab_id: usize) -> Option<&mut GitTabState> {
    t.query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.git_state.as_mut())
}

/// Tab `tab_id` masih terbuka dan menampilkan sebuah MR.
pub(crate) fn has_mr_tab(t: &mut Tabular, tab_id: usize) -> bool {
    tab_by_id(t, tab_id).is_some_and(|st| matches!(st.view, GitView::MergeRequest { .. }))
}

/// Buka tab Git baru (atau pakai ulang tab `reuse`) dan kembalikan id-nya.
pub(crate) fn open_tab(
    t: &mut Tabular,
    reuse: Option<usize>,
    title: String,
    state: GitTabState,
) -> usize {
    if let Some(idx) = reuse {
        crate::editor::switch_to_tab(t, idx);
        if let Some(tab) = t.query_tabs.get_mut(idx) {
            tab.title = title;
            tab.git_state = Some(state);
            return tab.id;
        }
    }
    crate::editor::create_new_tab(t, title, String::new());
    let idx = t.active_tab_index;
    match t.query_tabs.get_mut(idx) {
        Some(tab) => {
            tab.git_state = Some(state);
            tab.is_table_browse_mode = false;
            tab.id
        }
        None => 0,
    }
}

pub(crate) fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Buka diff file lokal. Satu tab "preview" dipakai ulang seperti VS Code.
pub fn open_file_diff(t: &mut Tabular, key: &str, change: &FileChange, source: DiffSource) {
    let Some(repo) = t.git.path_of(key) else {
        return;
    };
    let reuse = find_tab(t, |s| matches!(s.view, GitView::FileDiff { .. }));
    let suffix = match source {
        DiffSource::Staged => " (Index)",
        DiffSource::Untracked => " (Untracked)",
        DiffSource::Conflict => " (Conflict)",
        DiffSource::Worktree => "",
    };
    let title = format!(
        "{} {}{suffix}",
        egui_icons::icons::ICON_DIFFERENCE.codepoint,
        file_name(&change.path)
    );
    let view = GitView::FileDiff {
        key: key.to_string(),
        repo: repo.clone(),
        path: change.path.clone(),
        orig: change.orig_path.clone(),
        source,
    };
    let tab_id = open_tab(t, reuse, title, GitTabState::new(view));
    let path = change.path.clone();
    let orig = change.orig_path.clone();
    if diff::is_image_path(&path) {
        if let Some(refs) = super::git_image_diff::refs_for_source(source) {
            spawn_image_diff(&mut t.git, tab_id, repo.clone(), refs, &path, orig.clone());
        }
    }
    t.git.spawn(move || JobResult::Patch {
        tab_id,
        res: load_file_patch(&repo, &path, orig.as_deref(), source),
    });
}

/// Job latar: baca dan dekode kedua sisi diff gambar.
fn spawn_image_diff(
    git: &mut GitUiState,
    tab_id: usize,
    repo: PathBuf,
    refs: (Option<diff::BlobRef>, Option<diff::BlobRef>),
    path: &str,
    orig: Option<String>,
) {
    let path = path.to_string();
    git.spawn(move || {
        let res = super::git_image_diff::load(&repo, refs, &path, orig.as_deref());
        JobResult::ImageDiff {
            tab_id,
            path,
            res: Box::new(res),
        }
    });
}

/// Buka editor konflik untuk `path`. Tab konflik yang sudah terbuka untuk
/// file yang sama dipakai lagi (pilihan yang belum disimpan tetap ada).
pub fn open_conflict(t: &mut Tabular, key: &str, path: &str) {
    let Some(repo) = t.git.path_of(key) else {
        return;
    };
    let same = |s: &GitTabState| matches!(&s.view, GitView::Conflict { key: k, path: p, .. } if k == key && p == path);
    if let Some(idx) = find_tab(t, same) {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    let title = format!(
        "{} {} (Conflict)",
        egui_icons::icons::ICON_CALL_MERGE.codepoint,
        file_name(path)
    );
    let view = GitView::Conflict {
        key: key.to_string(),
        repo,
        path: path.to_string(),
    };
    let tab_id = open_tab(t, None, title, GitTabState::new(view));
    load_conflict(t, tab_id);
}

/// Muat (ulang) isi file konflik untuk tab `tab_id` di thread latar.
pub fn load_conflict(t: &mut Tabular, tab_id: usize) {
    with_tab_state(t, tab_id, |t, st| load_conflict_in(t, tab_id, st));
}

/// Seperti [`load_conflict`] untuk state yang sedang dirender.
pub(crate) fn load_conflict_in(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::Conflict { repo, path, .. } = st.view.clone() else {
        return;
    };
    st.loading = true;
    st.error = None;
    st.conflict = None;
    t.git.spawn(move || JobResult::ConflictLoaded {
        tab_id,
        res: conflict::load(&repo, &path),
    });
}

/// Simpan resolusi editor konflik tab `tab_id`: aksi seluruh file
/// (`whole`) atau hasil render pilihan per blok.
pub fn save_conflict(t: &mut Tabular, tab_id: usize) {
    with_tab_state(t, tab_id, |t, st| save_conflict_in(t, tab_id, st));
}

/// Seperti [`save_conflict`] untuk state yang sedang dirender.
pub(crate) fn save_conflict_in(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::Conflict { key, repo, path } = st.view.clone() else {
        return;
    };
    let Some(ed) = st.conflict.as_mut() else {
        return;
    };
    if ed.saving {
        return;
    }
    // Jangan menulis/men-stage saat operasi lain (mis. abort) sedang
    // mengubah repository ini.
    if t.git.is_busy(&key) {
        ed.whole = None;
        t.toasts
            .info("Another git operation is still running in this repository");
        return;
    }
    let job: Box<dyn FnOnce() -> Result<(), GitError> + Send> = match (ed.whole, &ed.content) {
        (Some(action), _) => Box::new(move || match action {
            WholeAction::Take(side) => conflict::take_side(&repo, &path, side),
            WholeAction::Keep => conflict::keep_file(&repo, &path),
            WholeAction::Delete => conflict::delete_file(&repo, &path),
        }),
        (None, ConflictContent::Text { doc, hash }) => {
            let Some(text) = doc.render(&ed.choices) else {
                t.toasts.error("Resolve every conflict block before saving");
                return;
            };
            let hash = *hash;
            Box::new(move || conflict::save_resolved(&repo, &path, &text, hash))
        }
        (None, _) => return,
    };
    ed.saving = true;
    t.git.ui_mut(&key).busy = Some(CONFLICT_SAVE_LABEL.to_string());
    let fallback = JobResult::ConflictSaved {
        tab_id,
        key: key.clone(),
        res: Err(GitError::Command {
            action: "conflict save".to_string(),
            detail: JOB_PANICKED.to_string(),
        }),
    };
    t.git.spawn_or(
        move || JobResult::ConflictSaved {
            tab_id,
            key,
            res: job(),
        },
        Some(fallback),
    );
}

/// Jalankan aksi seluruh file (dipanggil setelah konfirmasi).
pub fn run_whole_action(t: &mut Tabular, tab_id: usize, action: WholeAction) {
    with_tab_state(t, tab_id, |t, st| {
        run_whole_action_in(t, tab_id, st, action)
    });
}

/// Seperti [`run_whole_action`] untuk state yang sedang dirender.
pub(crate) fn run_whole_action_in(
    t: &mut Tabular,
    tab_id: usize,
    st: &mut GitTabState,
    action: WholeAction,
) {
    if let Some(ed) = st.conflict.as_mut() {
        ed.whole = Some(action);
    }
    save_conflict_in(t, tab_id, st);
}

/// Label `RepoUi::busy` selama simpan resolusi konflik.
pub(crate) const CONFLICT_SAVE_LABEL: &str = "Resolving conflict";

/// Arti hasil simpan resolusi bagi UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConflictSaveOutcome {
    Resolved,
    /// File berubah di disk sejak dimuat.
    FileChanged,
    /// File sudah tidak konflik (tab basi): muat ulang.
    Stale,
    /// File sudah ditulis tetapi `git add` gagal: muat ulang.
    NotStaged(String),
    Failed(String),
}

pub(crate) fn conflict_save_outcome(res: &Result<(), GitError>) -> ConflictSaveOutcome {
    match res {
        Ok(()) => ConflictSaveOutcome::Resolved,
        Err(GitError::Command { action, detail }) if action == conflict::STAGE_ACTION => {
            ConflictSaveOutcome::NotStaged(detail.clone())
        }
        Err(e) => {
            let msg = describe(e);
            if msg.contains(conflict::FILE_CHANGED) {
                ConflictSaveOutcome::FileChanged
            } else if msg.contains(conflict::NOT_CONFLICTED) {
                ConflictSaveOutcome::Stale
            } else {
                ConflictSaveOutcome::Failed(msg)
            }
        }
    }
}

/// Tab adalah editor konflik.
pub fn is_conflict_tab(tab: &crate::ui_models::QueryTab) -> bool {
    tab.git_state
        .as_ref()
        .is_some_and(|s| matches!(s.view, GitView::Conflict { .. }))
}

/// Tab editor konflik dengan pilihan yang belum disimpan.
pub fn conflict_tab_dirty(tab: &crate::ui_models::QueryTab) -> bool {
    tab.git_state.as_ref().is_some_and(|s| {
        matches!(s.view, GitView::Conflict { .. })
            && s.conflict
                .as_ref()
                .is_some_and(|ed| ed.is_dirty() && !ed.saving)
    })
}

/// Judul tab konflik yang pilihannya akan hilang saat aplikasi ditutup
/// (pilihan konflik tidak ikut dipulihkan sesi).
pub fn unsaved_conflict_titles(t: &Tabular) -> Vec<String> {
    t.query_tabs
        .iter()
        .filter(|q| conflict_tab_dirty(q))
        .map(|q| q.title.clone())
        .collect()
}

/// Perintah palette "Git: Open Next Conflict": konflik pertama (abjad) di
/// repository perintah.
pub(crate) fn open_next_conflict_command(t: &mut Tabular) -> Result<(), String> {
    let key = command_target(t, true)?;
    let first = t
        .git
        .ui(&key)
        .and_then(|u| u.status.as_ref())
        .and_then(|s| s.conflicted.iter().map(|f| f.path.clone()).min());
    let Some(path) = first else {
        return Err("No conflicted files in this repository".to_string());
    };
    open_conflict(t, &key, &path);
    Ok(())
}

/// Konflik berikutnya setelah `current` (urut abjad, kembali ke awal);
/// tidak pernah `current` sendiri.
pub fn next_conflict_path(st: &RepoStatus, current: &str) -> Option<String> {
    let mut paths: Vec<&str> = st
        .conflicted
        .iter()
        .map(|f| f.path.as_str())
        .filter(|p| *p != current)
        .collect();
    paths.sort_unstable();
    paths
        .iter()
        .find(|p| **p > current)
        .or_else(|| paths.first())
        .map(|p| p.to_string())
}

/// Penutupan tab konflik dengan pilihan yang belum disimpan perlu
/// konfirmasi. `true` = tahan penutupan (dialog sudah dipasang).
pub fn conflict_close_blocked(t: &mut Tabular, tab_id: usize) -> bool {
    if t.git.confirmed_close_conflict == Some(tab_id) {
        t.git.confirmed_close_conflict = None;
        return false;
    }
    let Some(st) = t
        .query_tabs
        .iter()
        .find(|q| q.id == tab_id)
        .and_then(|q| q.git_state.as_ref())
    else {
        return false;
    };
    let (GitView::Conflict { key, path, .. }, Some(ed)) = (&st.view, &st.conflict) else {
        return false;
    };
    if !ed.is_dirty() || ed.saving {
        return false;
    }
    let confirm = SidebarConfirm::CloseConflict {
        tab_id,
        path: path.clone(),
    };
    t.git.confirm = Some((key.clone(), confirm));
    true
}

/// Buka diff satu file pada rentang revisi (tab preview dipakai ulang).
pub fn open_range_diff(t: &mut Tabular, repo: PathBuf, range: DiffRange, change: FileChange) {
    let reuse = find_tab(t, |s| matches!(s.view, GitView::RangeDiff { .. }));
    let title = format!(
        "{} {}",
        egui_icons::icons::ICON_DIFFERENCE.codepoint,
        file_name(&change.path)
    );
    let view = GitView::RangeDiff {
        repo: repo.clone(),
        range: range.clone(),
        change: change.clone(),
    };
    let tab_id = open_tab(t, reuse, title, GitTabState::new(view));
    if diff::is_image_path(&change.path) {
        let refs = super::git_image_diff::refs_for_range(&range);
        spawn_image_diff(
            &mut t.git,
            tab_id,
            repo.clone(),
            refs,
            &change.path,
            change.orig_path.clone(),
        );
    }
    t.git.spawn(move || JobResult::Patch {
        tab_id,
        res: history::range_file_patch(&repo, &range, &change),
    });
}

/// Buka detail commit (pesan + daftar file) di tab tengah.
pub fn open_commit(t: &mut Tabular, key: &str, commit: &CommitInfo) {
    let Some(repo) = t.git.path_of(key) else {
        return;
    };
    open_commit_in(t, repo, commit);
}

/// Jumlah revisi per halaman riwayat file.
pub(crate) const HISTORY_PAGE: usize = 100;

/// Buka riwayat `path` (relatif terhadap root `repo`). Tab riwayat untuk
/// file yang sama dipakai lagi; file lain mendapat tab sendiri.
pub fn open_file_history(t: &mut Tabular, repo: PathBuf, path: String) {
    let same = |s: &GitTabState| matches!(&s.view, GitView::FileHistory { repo: r, path: p } if *r == repo && *p == path);
    if let Some(idx) = find_tab(t, same) {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    let title = format!(
        "{} {} (History)",
        egui_icons::icons::ICON_HISTORY.codepoint,
        file_name(&path)
    );
    let mut st = GitTabState::new(GitView::FileHistory {
        repo: repo.clone(),
        path: path.clone(),
    });
    st.loading = false;
    let tab_id = open_tab(t, None, title, st);
    if let Some(st) = tab_by_id(t, tab_id) {
        st.revisions_loading = true;
    }
    t.git.spawn(move || JobResult::FileHistory {
        tab_id,
        skip: 0,
        res: gitlog::file_history(&repo, &path, 0, HISTORY_PAGE),
    });
}

/// Buka tab rebase interaktif untuk repository `key` di atas `base`
/// (hash commit atau `@{upstream}`). Rentang dimuat di job latar.
pub fn open_rebase(t: &mut Tabular, key: &str, base: String) {
    let Some(repo) = t.git.path_of(key) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    let same = |s: &GitTabState| matches!(&s.view, GitView::Rebase { key: k, .. } if k == key);
    let reuse = find_tab(t, same);
    let name = repo
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let title = format!(
        "{} Rebase {name}",
        egui_icons::icons::ICON_DRAG_INDICATOR.codepoint
    );
    let view = GitView::Rebase {
        key: key.to_string(),
        repo: repo.clone(),
        base: base.clone(),
    };
    let tab_id = open_tab(t, reuse, title, GitTabState::new(view));
    t.git.spawn(move || JobResult::RebasePlan {
        tab_id,
        res: load_rebase_editor(&repo, &base).map(Box::new),
    });
}

/// Job latar [`open_rebase`]: resolve base, cek leluhur, muat rencana dan
/// tanda commit yang sudah di-push.
fn load_rebase_editor(
    repo: &Path,
    base: &str,
) -> Result<super::git_rebase_view::RebaseEditor, String> {
    use crate::git::{cli, rebase_todo};
    let branch = cli::run_text(repo, &["rev-parse", "--abbrev-ref", "HEAD"])
        .map_err(|e| describe(&e))?
        .trim()
        .to_string();
    if branch == "HEAD" || branch.is_empty() {
        return Err("Interactive rebase needs a checked-out branch.".to_string());
    }
    let spec = format!("{base}^{{commit}}");
    let hash = cli::run_text(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .map_err(|_| format!("Cannot find the base commit {base}."))?
        .trim()
        .to_string();
    if !rebase_todo::is_ancestor_of_head(repo, &hash).map_err(|e| describe(&e))? {
        return Err(format!(
            "The base commit is not an ancestor of {branch}; choose a commit on this branch."
        ));
    }
    let plan = rebase_todo::load_plan(repo, &hash).map_err(|e| describe(&e))?;
    // Commit yang sudah ada di upstream; tanpa upstream semuanya belum di-push.
    let pushed: std::collections::HashSet<String> =
        cli::run_text(repo, &["rev-list", &format!("{hash}..@{{upstream}}"), "--"])
            .map(|out| out.lines().map(str::to_string).collect())
            .unwrap_or_default();
    Ok(super::git_rebase_view::RebaseEditor::new(
        plan, &pushed, branch,
    ))
}

/// Jalankan rencana rebase di repository `key` sebagai operasi latar.
pub fn start_rebase(t: &mut Tabular, key: &str, plan: crate::git::rebase_todo::RebasePlan) {
    use crate::git::rebase_todo::{self, RebaseOutcome};
    run_op(
        t,
        key,
        super::git_rebase_view::REBASE_LABEL,
        move |p, _| match rebase_todo::run(p, &plan)? {
            RebaseOutcome::Done { note } => Ok(note),
            RebaseOutcome::Stopped { reason } => {
                let conflict =
                    crate::git::cli::run_text(p, &["diff", "--name-only", "--diff-filter=U"])
                        .ok()
                        .and_then(|o| o.lines().find(|l| !l.is_empty()).map(str::to_string));
                Ok(super::git_rebase_view::encode_stopped(
                    &reason,
                    conflict.as_deref(),
                ))
            }
        },
    );
}

/// Riwayat file di disk: root repo dan path relatif dicari di job latar,
/// lalu tab riwayat dibuka.
pub fn open_file_history_for_file(t: &mut Tabular, file: PathBuf) {
    t.git.spawn(move || JobResult::FileHistoryTarget {
        res: (|| -> Result<(PathBuf, String), String> {
            let dir = file.parent().ok_or("Not in a git repository")?;
            let repo =
                ops::discover_root(dir).map_err(|_| "Not in a git repository".to_string())?;
            let rel =
                super::blame_view::relative_path(&repo, &file).ok_or("Not in a git repository")?;
            Ok((repo, rel))
        })(),
    });
}

/// Muat halaman riwayat berikutnya ("Load more").
pub fn load_more_history(git: &mut GitUiState, tab_id: usize, st: &mut GitTabState) {
    let GitView::FileHistory { repo, path } = &st.view else {
        return;
    };
    if st.revisions_loading || st.revisions_done {
        return;
    }
    let (repo, path, skip) = (repo.clone(), path.clone(), st.revisions.len());
    st.revisions_loading = true;
    git.spawn(move || JobResult::FileHistory {
        tab_id,
        skip,
        res: gitlog::file_history(&repo, &path, skip, HISTORY_PAGE),
    });
}

/// Tampilkan diff file pada revisi `index` (terhadap parent pertama),
/// memakai path file di revisi itu (rename diikuti).
pub fn load_file_revision(git: &mut GitUiState, tab_id: usize, st: &mut GitTabState, index: usize) {
    let GitView::FileHistory { repo, .. } = &st.view else {
        return;
    };
    let Some(rev) = st.revisions.get(index).cloned() else {
        return;
    };
    let repo = repo.clone();
    st.selected_rev = Some(index);
    st.loading = true;
    st.error = None;
    st.rows.clear();
    st.image = None;
    let range = DiffRange::Commit {
        hash: rev.commit.hash.clone(),
        parent: rev.commit.parents.first().cloned(),
    };
    let change = FileChange {
        path: rev.path.clone(),
        orig_path: rev.orig_path.clone(),
        kind: rev.kind,
    };
    if diff::is_image_path(&change.path) {
        let refs = super::git_image_diff::refs_for_range(&range);
        spawn_image_diff(
            git,
            tab_id,
            repo.clone(),
            refs,
            &change.path,
            change.orig_path.clone(),
        );
    }
    git.spawn(move || JobResult::Patch {
        tab_id,
        res: history::range_file_patch(&repo, &range, &change),
    });
}

/// Buka commit berdasarkan hash (mis. dari gutter blame). Info commit
/// dibaca di job latar, lalu tab commit dibuka.
pub fn open_commit_by_hash(t: &mut Tabular, repo: PathBuf, hash: String) {
    t.git.spawn(move || JobResult::CommitByHash {
        res: gitlog::page(&repo, Some(&hash), 0, 1).map(|v| v.into_iter().next()),
        repo,
    });
}

/// Buka detail commit di repository `repo` (tidak harus terdaftar).
fn open_commit_in(t: &mut Tabular, repo: PathBuf, commit: &CommitInfo) {
    let reuse = find_tab(t, |s| matches!(s.view, GitView::Commit { .. }));
    let title = format!(
        "{} {}",
        egui_icons::icons::ICON_COMMIT.codepoint,
        commit.short
    );
    let view = GitView::Commit {
        repo: repo.clone(),
        commit: commit.clone(),
    };
    let tab_id = open_tab(t, reuse, title, GitTabState::new(view));
    let hash = commit.hash.clone();
    let parent = commit.parents.first().cloned();
    t.git.spawn(move || JobResult::CommitDetail {
        tab_id,
        res: gitlog::message(&repo, &hash)
            .and_then(|m| gitlog::commit_files(&repo, &hash, parent.as_deref()).map(|f| (m, f))),
    });
}

/// Muat diff satu file di tab commit.
pub fn load_commit_file(t: &mut Tabular, tab_id: usize, index: usize) {
    let Some(st) = t
        .query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.git_state.as_mut())
    else {
        return;
    };
    load_commit_file_for(&mut t.git, tab_id, st, index);
}

/// Seperti [`load_commit_file`] untuk state yang sedang dirender.
pub fn load_commit_file_for(
    git: &mut GitUiState,
    tab_id: usize,
    st: &mut GitTabState,
    index: usize,
) {
    let GitView::Commit { repo, commit } = &st.view else {
        return;
    };
    let Some(file) = st.commit_files.get(index).cloned() else {
        return;
    };
    let (repo, hash, parent) = (
        repo.clone(),
        commit.hash.clone(),
        commit.parents.first().cloned(),
    );
    st.selected_file = Some(index);
    st.loading = true;
    st.error = None;
    st.rows.clear();
    st.image = None;
    if diff::is_image_path(&file.path) {
        let refs = super::git_image_diff::refs_for_range(&DiffRange::Commit {
            hash: hash.clone(),
            parent: parent.clone(),
        });
        spawn_image_diff(
            git,
            tab_id,
            repo.clone(),
            refs,
            &file.path,
            file.orig_path.clone(),
        );
    }
    git.spawn(move || JobResult::Patch {
        tab_id,
        res: diff::commit_file(
            &repo,
            &hash,
            parent.as_deref(),
            &file.path,
            file.orig_path.as_deref(),
        ),
    });
}

/// Judul tab MR: `[repo] !12 judul`.
fn mr_tab_title(mr: &MergeRequest) -> String {
    let repo = mr
        .repo_full_name
        .rsplit('/')
        .next()
        .unwrap_or(&mr.repo_full_name);
    format!(
        "{} [{repo}] {} {}",
        egui_icons::icons::ICON_SOURCE_PULL.codepoint,
        mr.display_number(),
        short_title(&mr.title, 40)
    )
}

/// Buka merge request; satu tab per MR.
pub fn open_merge_request(t: &mut Tabular, mr: &MergeRequest) {
    let key = mr.key();
    if let Some(idx) = find_tab(
        t,
        |s| matches!(&s.view, GitView::MergeRequest { mr: m } if m.key() == key),
    ) {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    let title = mr_tab_title(mr);
    let tab_id = open_tab(
        t,
        None,
        title,
        GitTabState::new(GitView::MergeRequest { mr: mr.clone() }),
    );
    with_tab_state(t, tab_id, |t, st| reload_merge_request(t, tab_id, st));
}

pub fn reload_merge_request(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let access = t.git.provider_access();
    let mr = mr.clone();
    st.loading = true;
    st.error = None;
    st.clear_insights();
    t.git.spawn(move || JobResult::MrDetails {
        tab_id,
        res: review::load_details(&access, &mr),
    });
}

/// Jalankan `f` dengan state tab `tab_id` yang dikeluarkan sementara dari tab.
pub fn with_tab_state(
    t: &mut Tabular,
    tab_id: usize,
    f: impl FnOnce(&mut Tabular, &mut GitTabState),
) {
    let Some(mut st) = t
        .query_tabs
        .iter_mut()
        .find(|q| q.id == tab_id)
        .and_then(|q| q.git_state.take())
    else {
        return;
    };
    f(t, &mut st);
    if let Some(tab) = t.query_tabs.iter_mut().find(|q| q.id == tab_id) {
        tab.git_state = Some(st);
    }
}

pub(crate) fn short_title(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>())
    }
}

/// Hitung ulang file yang cocok dengan kolom pencarian tab MR. Hanya bekerja
/// bila kueri berubah; kueri baru yang punya hasil memilih file pertama yang
/// cocok.
pub fn update_mr_search(st: &mut GitTabState) {
    let q = st.file_filter.trim().to_lowercase();
    if st.search_key.as_deref() == Some(q.as_str()) {
        return;
    }
    st.search_hits = st
        .mr_files
        .iter()
        .map(|f| review::search::file_matches(f, &q))
        .collect();
    // `None` = file baru dimuat: pertahankan file yang sedang dilihat bila cocok.
    let keep = st.search_key.is_none()
        && st
            .selected_file
            .is_some_and(|i| st.search_hits.get(i) == Some(&true));
    if !q.is_empty()
        && !keep
        && let Some(first) = st.search_hits.iter().position(|h| *h)
        && st.selected_file != Some(first)
    {
        select_mr_file(st, first);
    }
    st.search_key = Some(q);
}

/// Pilih file di tab MR dan tampilkan diff-nya (tanpa jaringan: patch sudah ada).
pub fn select_mr_file(st: &mut GitTabState, index: usize) {
    let patch = st.mr_files.get(index).and_then(|f| f.patch.clone());
    st.selected_file = Some(index);
    match patch {
        Some(p) => st.set_patch(&p),
        None => {
            st.rows.clear();
            st.binary = true;
        }
    }
}

pub fn mr_action(t: &mut Tabular, tab_id: usize, st: &mut GitTabState, action: MrConfirm) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let access = t.git.provider_access();
    let (mr, method, message) = (mr.clone(), st.merge_method, st.merge_message.clone());
    let body = st.comment.trim().to_string();
    st.busy = Some(match action {
        MrConfirm::Merge => "Merging…".to_string(),
        MrConfirm::Close => "Closing…".to_string(),
        MrConfirm::Approve | MrConfirm::RequestChanges => "Submitting review…".to_string(),
    });
    log::info!(
        "[GIT] {:?} {} {}",
        action,
        mr.repo_full_name,
        mr.display_number()
    );
    t.git.spawn(move || JobResult::MrAction {
        tab_id,
        action,
        res: match action {
            MrConfirm::Merge => review::merge(&access, &mr, method, &message),
            MrConfirm::Close => review::close(&access, &mr),
            MrConfirm::Approve => {
                review::submit_verdict(&access, &mr, review::Verdict::Approve, &body)
            }
            MrConfirm::RequestChanges => {
                review::submit_verdict(&access, &mr, review::Verdict::RequestChanges, &body)
            }
        },
    });
}

pub fn post_comment(t: &mut Tabular, tab_id: usize, st: &mut GitTabState, body: String) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let access = t.git.provider_access();
    let mr = mr.clone();
    st.busy = Some("Posting comment…".to_string());
    t.git.spawn(move || JobResult::Comment {
        tab_id,
        res: review::comment(&access, &mr, &body),
    });
}

/// Jeda auto-refresh CI selama check masih berjalan/menunggu.
pub(crate) const CI_REFRESH: Duration = Duration::from_secs(30);

/// CI perlu dicek ulang: masih pending/running, sudah ≥ 30 detik, dan tidak
/// sedang memuat.
pub(crate) fn ci_due(st: &GitTabState, now: Instant) -> bool {
    if st.extras_loading {
        return false;
    }
    let active = st
        .extras
        .as_ref()
        .and_then(|x| x.ci.as_ref())
        .is_some_and(|ci| ci.summary().is_active());
    active
        && st
            .ci_checked_at
            .is_none_or(|at| now.saturating_duration_since(at) >= CI_REFRESH)
}

/// Muat komentar baris, CI dan head terbaru untuk tab MR (job latar).
pub fn load_mr_extras(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    if st.extras_loading {
        return;
    }
    let access = t.git.provider_access();
    let mr = mr.clone();
    st.extras_loading = true;
    t.git.spawn(move || JobResult::MrExtras {
        tab_id,
        res: review::load_extras(&access, &mr),
    });
}

/// Kirim komentar baris baru (`reply_to` = None) atau balasan utas.
pub fn post_line_comment(
    t: &mut Tabular,
    tab_id: usize,
    st: &mut GitTabState,
    body: String,
    reply_to: Option<review::ReviewComment>,
) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let access = t.git.provider_access();
    let mr = mr.clone();
    let extras = st.extras.clone().unwrap_or_default();
    let anchor = st.comment_anchor.clone();
    st.busy = Some("Posting comment…".to_string());
    t.git.spawn(move || JobResult::LineComment {
        tab_id,
        res: match (reply_to, anchor) {
            (Some(c), _) => review::reply_comment(&access, &mr, &c, &body),
            (None, Some(a)) => review::add_line_comment(&access, &mr, &extras, &a, &body),
            (None, None) => Err(GitError::Parse("Choose a line to comment on".to_string())),
        },
    });
}

// ─── Merge Review: daftar & AI ──────────────────────────────────────────────

/// Muat daftar MR: milik repository `key`, atau semua yang relevan untuk user
/// ("Assigned to me") bila `None`.
pub fn load_mrs(t: &mut Tabular, key: Option<String>) {
    let access = t.git.provider_access();
    let include_closed = t.git.store.settings.show_closed;
    let no_token = access.github_token.is_none() && access.gitlab_token.is_none();
    let git = &mut t.git;
    let remote = match &key {
        Some(k) => {
            let ui = git.ui_mut(k);
            if ui.mrs_loading {
                return;
            }
            if no_token {
                ui.mrs.clear();
                ui.mr_errors.clear();
                ui.mrs_loaded_at = Some(Instant::now());
                return;
            }
            match review::remote_from_key(k, &access.gitlab_host()) {
                Some(r) => {
                    ui.mrs_loading = true;
                    Some(r)
                }
                None => {
                    ui.mrs.clear();
                    ui.mr_errors = vec![
                        "This repository is not hosted on GitHub or the configured GitLab."
                            .to_string(),
                    ];
                    ui.mrs_loaded_at = Some(Instant::now());
                    return;
                }
            }
        }
        None => {
            if git.mrs_loading {
                return;
            }
            if no_token {
                git.mrs.clear();
                git.mr_errors.clear();
                git.mrs_loaded_at = Some(Instant::now());
                return;
            }
            git.mrs_loading = true;
            None
        }
    };
    git.spawn(move || {
        let results = match remote {
            Some(r) => vec![(
                Some(r.provider),
                review::list_repo(&access, &r, include_closed),
            )],
            None => review::list_mine(&access)
                .into_iter()
                .map(|(p, r)| (Some(p), r))
                .collect(),
        };
        JobResult::Mrs { key, results }
    });
}

/// Muat ulang semua daftar MR yang pernah dimuat (setelah merge/close).
pub(crate) fn reload_mr_lists(t: &mut Tabular) {
    if t.git.mrs_loaded_at.is_some() {
        load_mrs(t, None);
    }
    let keys: Vec<String> = t
        .git
        .repo_ui
        .iter()
        .filter(|(_, u)| u.mrs_loaded_at.is_some())
        .map(|(k, _)| k.clone())
        .collect();
    for k in keys {
        load_mrs(t, Some(k));
    }
}

/// Pilih backend review: tersimpan bila masih enabled, selain itu `default`.
pub fn pick_review_target(
    saved: Option<ChatTarget>,
    enabled: &[ChatTarget],
    default: ChatTarget,
) -> ChatTarget {
    saved.filter(|t| enabled.contains(t)).unwrap_or(default)
}

/// Target review efektif: `settings.review_target` bila masih enabled, else
/// `effective_default_target()`.
pub fn review_target(t: &Tabular) -> ChatTarget {
    pick_review_target(
        t.git.store.settings.review_target,
        &t.enabled_chat_targets(),
        t.effective_default_target(),
    )
}

/// Kunci repository (`host/owner/name`, lowercase) untuk MR.
pub fn mr_repo_key(provider: Provider, full_name: &str, gitlab_host: &str) -> String {
    let host = match provider {
        Provider::GitHub => "github.com",
        Provider::GitLab if gitlab_host.trim().is_empty() => "gitlab.com",
        Provider::GitLab => gitlab_host.trim(),
    };
    format!(
        "{}/{}",
        host.to_ascii_lowercase(),
        full_name.trim_matches('/').to_ascii_lowercase()
    )
}

/// Entri repository lokal untuk MR ini (kunci `host/full_name`,
/// `RepoEntry.path` ada di disk).
pub fn local_repo_for(t: &mut Tabular, mr: &MergeRequest) -> Option<(String, PathBuf)> {
    let host = t.git.provider_access().gitlab_host();
    let key = mr_repo_key(mr.provider, &mr.repo_full_name, &host);
    let path = t.git.path_of(&key).filter(|p| p.is_dir())?;
    Some((key, path))
}

/// Koneksi project aktif yang berdialek SQL, untuk korelasi database.
pub fn review_connections(t: &Tabular) -> Vec<ReviewConnection> {
    let project = active_project(t).map(|(id, _)| id);
    super::project_ui::scoped_connections(t, project.as_deref())
        .into_iter()
        .filter(|c| crate::query_diagnostics::dialect_for_type(&c.connection_type).is_some())
        .filter_map(|c| {
            Some(ReviewConnection {
                id: c.id?,
                name: c.name.clone(),
                db_type: c.connection_type.clone(),
                database: (!c.database.trim().is_empty()).then(|| c.database.clone()),
            })
        })
        .collect()
}

/// Jalankan cek Tabular untuk tab MR di thread latar; job sebelumnya dibatalkan.
pub fn start_insights(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let mr = mr.clone();
    st.insights_cancel.store(true, Ordering::SeqCst);
    let cancel = Arc::new(AtomicBool::new(false));
    st.insights_cancel = cancel.clone();
    st.insights_loading = true;
    st.insights_error = None;
    let gitlab_host = t.git.provider_access().gitlab_host();
    let input = InsightsInput {
        repo_key: mr_repo_key(mr.provider, &mr.repo_full_name, &gitlab_host),
        repo_path: local_repo_for(t, &mr).map(|(_, p)| p),
        files: st.mr_files.clone(),
        mr,
        gitlab_host,
        data_dir: crate::config::get_data_dir(),
        cache_pool: t.db_pool.as_deref().cloned(),
        connections: review_connections(t),
        project_id: active_project(t).map(|(id, _)| id),
        local_checks: t.git.store.settings.review_local_checks,
        workspaces: None,
    };
    t.git.spawn(move || {
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            review::insights::build_insights(input, &cancel)
        }))
        .map_err(|_| {
            log::error!("[GIT] merge request checks panicked");
            "Tabular's checks stopped unexpectedly".to_string()
        });
        JobResult::MrInsights {
            tab_id,
            cancel,
            res,
        }
    });
}

/// Checkout head MR ke branch lokal `review/<number>` di clone lokal.
pub fn start_checkout(t: &mut Tabular, st: &GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    let Some(head) = st
        .insights
        .as_ref()
        .and_then(|i| i.local.as_ref())
        .map(|f| f.head_sha.clone())
    else {
        t.toasts
            .info("Wait until Tabular has fetched this request into your local clone");
        return;
    };
    let mr = mr.clone();
    let Some((key, _)) = local_repo_for(t, &mr) else {
        t.toasts
            .error("This repository has no local folder on this computer");
        return;
    };
    run_op(t, &key, "Check out review branch", move |p, _| {
        review::local::checkout_head(p, &mr, &head)
    });
}

/// Mulai review AI untuk tab MR memakai backend review (Preferences > Git).
pub fn start_review(t: &mut Tabular, tab_id: usize, st: &mut GitTabState) {
    let GitView::MergeRequest { mr } = &st.view else {
        return;
    };
    if let Some(reason) = review_blocked(st) {
        t.toasts.info(reason);
        return;
    }
    let mr = mr.clone();
    let target = review_target(t);
    if let Err(e) = crate::gui_glue::ai::backend_ready_for(t, target) {
        t.toasts.error(format!("AI is not configured: {e}"));
        return;
    }
    let language = t.git.store.settings.review_language.clone();
    // Worktree hanya untuk agen CLI yang benar-benar dibatasi baca saja.
    let head = st
        .insights
        .as_ref()
        .and_then(|i| i.local.as_ref())
        .map(|f| f.head_sha.clone())
        .filter(|_| t.git.store.settings.review_worktree);
    let code = head.and_then(|sha| local_repo_for(t, &mr).map(|(_, repo)| (repo, sha)));
    let mut backends: std::collections::VecDeque<ReviewBackend> = review_targets(t, target)
        .into_iter()
        .map(|target| {
            let worktree =
                code.clone()
                    .filter(|_| reads_code_read_only(target))
                    .map(|(repo, sha)| {
                        static RUN: std::sync::atomic::AtomicU64 =
                            std::sync::atomic::AtomicU64::new(0);
                        let run = RUN.fetch_add(1, Ordering::Relaxed);
                        let base = review::local::review_worktree_base();
                        (repo, review::local::run_worktree_dir(&base, &mr, run), sha)
                    });
            ReviewBackend {
                cfg: crate::gui_glue::ai::chat_backend_for(t, target),
                label: crate::gui_glue::ai::backend_label_for(t, target),
                system: review::prompt::review_system_prompt_with(&language, worktree.is_some()),
                worktree,
            }
        })
        .collect();
    let Some(first) = backends.pop_front() else {
        return;
    };
    let insights_md = st
        .insights
        .as_deref()
        .map(|i| review::insights::to_markdown(i, review::insights::MAX_INSIGHTS_CHARS))
        .unwrap_or_default();
    let user = review::prompt::review_user_prompt_with(&mr, &st.mr_files, &insights_md);
    st.show_ai = true;
    cancel_review(t, tab_id);
    drop_review_worktree(t, tab_id);
    log::info!(
        "[GIT] AI review of {} {} via {}{}",
        mr.repo_full_name,
        mr.display_number(),
        first.label,
        if first.worktree.is_some() {
            " (reads the code)"
        } else {
            ""
        }
    );
    let mut run = ReviewRun {
        text: String::new(),
        status_line: String::new(),
        rx: None,
        cancel: None,
        error: None,
        recommendation: None,
        backend_label: String::new(),
        started: Instant::now(),
        md_cache: Default::default(),
        shown: Default::default(),
        worktree: None,
        stop: Default::default(),
        user,
        rest: backends,
        first_error: None,
        fallback_note: None,
    };
    if let Err(e) = start_backend(&mut run, first) {
        fail_over(&mut run, e);
    }
    t.git.reviews.insert(tab_id, run);
}

/// Backend untuk satu review: pilihan pengguna lalu cadangannya. Cadangan
/// hanya backend yang diaktifkan pengguna sendiri. Provider lokal tidak punya
/// cadangan (kode sengaja tidak keluar dari mesin), begitu juga bila AI
/// dimatikan di Privacy.
fn review_targets(t: &Tabular, chosen: ChatTarget) -> Vec<ChatTarget> {
    let local_only = chosen == ChatTarget::Api && t.ai_provider.is_local();
    if local_only || !crate::privacy::allowed(crate::privacy::NetCategory::Ai) {
        return vec![chosen];
    }
    let ready: Vec<ChatTarget> = t
        .enabled_chat_targets()
        .into_iter()
        .filter(|x| crate::gui_glue::ai::backend_ready_for(t, *x).is_ok())
        .collect();
    review::chain::review_chain(chosen, &ready)
}

/// Jalankan `b` sebagai backend aktif `run`.
fn start_backend(run: &mut ReviewRun, b: ReviewBackend) -> Result<(), String> {
    run.backend_label = b.label;
    run.stop = Arc::new(AtomicBool::new(false));
    run.cancel = None;
    run.worktree = None;
    if let Some((repo, dest, sha)) = b.worktree {
        run.rx = Some(spawn_worktree_review(
            b.cfg,
            b.system,
            run.user.clone(),
            (repo.clone(), dest.clone(), sha),
            run.stop.clone(),
        ));
        run.worktree = Some((repo, dest));
        run.status_line = "Preparing the code of this request…".to_string();
        return Ok(());
    }
    // Tanpa worktree: tidak butuh tool atau MCP, seluruh diff ada di prompt.
    let workspace = crate::ai_assistant::ChatWorkspace {
        without_mcp: true,
        api: crate::ai_assistant::ApiOptions::REVIEW,
        ..Default::default()
    };
    let (rx, cancel) =
        crate::ai_assistant::start_chat_in(&b.cfg, b.system, run.user.clone(), None, workspace)?;
    run.rx = Some(rx);
    run.cancel = cancel;
    run.status_line = "Starting…".to_string();
    Ok(())
}

/// Backend aktif gagal dengan `error`. Sebelum ada teks, pindah ke backend
/// berikutnya; selain itu review berakhir dengan error.
fn fail_over(run: &mut ReviewRun, error: String) {
    let mut error = error;
    run.rx = None;
    run.cancel = None;
    run.worktree = None;
    run.status_line.clear();
    if !run.text.trim().is_empty() {
        run.error = Some(error);
        return;
    }
    while let Some(next) = run.rest.pop_front() {
        let note = format!(
            "{} failed ({}). Trying {}…",
            run.backend_label,
            review::chain::short_reason(&error),
            next.label
        );
        log::warn!("[GIT] AI review: {note}");
        run.fallback_note = Some(note);
        run.first_error.get_or_insert(error);
        match start_backend(run, next) {
            Ok(()) => return,
            Err(e) => error = e,
        }
    }
    run.error = Some(run.first_error.take().unwrap_or(error));
}

/// Thread review ber-worktree: buat worktree di head MR, jalankan agen CLI
/// dengan `cwd` = worktree dan tool baca saja, teruskan semua event, lalu
/// hapus worktree saat agen selesai, gagal, atau `stop` diset.
fn spawn_worktree_review(
    cfg: crate::ai_assistant::ChatBackend,
    system: String,
    user: String,
    (repo, dest, sha): (PathBuf, PathBuf, String),
    stop: Arc<AtomicBool>,
) -> mpsc::Receiver<AgentEvent> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Err(e) = review::local::add_worktree(&repo, &sha, &dest) {
            review::local::remove_worktree(&repo, &dest);
            let _ = tx.send(AgentEvent::Error(format!(
                "Could not prepare the code of this request: {e}"
            )));
            return;
        }
        review::local::strip_agent_files(&dest);
        if stop.load(Ordering::SeqCst) {
            review::local::remove_worktree(&repo, &dest);
            return;
        }
        let workspace = crate::ai_assistant::ChatWorkspace {
            cwd: Some(dest.clone()),
            allowed_tools: vec!["Read".into(), "Grep".into(), "Glob".into()],
            without_mcp: true,
            api: crate::ai_assistant::ApiOptions::REVIEW,
        };
        match crate::ai_assistant::start_chat_in(&cfg, system, user, None, workspace) {
            Err(e) => {
                let _ = tx.send(AgentEvent::Error(e));
            }
            Ok((inner, cancel)) => {
                if forward_events(&inner, &tx, &stop)
                    && let Some(c) = &cancel
                {
                    c.cancel();
                }
            }
        }
        review::local::remove_worktree(&repo, &dest);
    });
    rx
}

/// Agen yang dibatasi baca saja oleh Tabular sendiri: Claude Code (hanya
/// `allowedTools` Read/Grep/Glob di print mode) dan Gemini CLI
/// (`--approval-mode plan`). Antigravity berjalan dengan
/// `--dangerously-skip-permissions` dan Custom memakai template user, jadi
/// keduanya (dan API) hanya menerima diff, tanpa checkout kode MR.
pub fn reads_code_read_only(target: ChatTarget) -> bool {
    matches!(
        target,
        ChatTarget::Cli(crate::config::CliAgentKind::ClaudeCode)
            | ChatTarget::Cli(crate::config::CliAgentKind::GeminiCli)
    )
}

/// Teruskan event agen ke UI sampai `Done`/`Error`, channel putus, UI
/// berhenti mendengar, atau `stop` diset. `true` = agen harus dihentikan.
fn forward_events(
    inner: &mpsc::Receiver<AgentEvent>,
    tx: &mpsc::Sender<AgentEvent>,
    stop: &AtomicBool,
) -> bool {
    loop {
        if stop.load(Ordering::SeqCst) {
            return true;
        }
        match inner.recv_timeout(Duration::from_millis(200)) {
            Ok(ev) => {
                let last = matches!(ev, AgentEvent::Done { .. } | AgentEvent::Error(_));
                if tx.send(ev).is_err() {
                    return true;
                }
                if last {
                    return false;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

/// Alasan tombol review belum boleh dipakai: file belum dimuat, atau cek
/// Tabular masih berjalan (review tanpa cek kehilangan konteks dan worktree).
pub fn review_blocked(st: &GitTabState) -> Option<&'static str> {
    if st.mr_files.is_empty() {
        Some("Wait until the changed files are loaded")
    } else if st.insights_loading {
        Some("Wait until Tabular's checks finish")
    } else {
        None
    }
}

/// Hentikan satu run: sinyal ke thread review, matikan proses agen bila
/// dipegang UI, dan berhenti mendengar event.
fn stop_run(run: &mut ReviewRun) {
    run.rest.clear();
    run.stop.store(true, Ordering::SeqCst);
    if let Some(c) = run.cancel.take() {
        c.cancel();
    }
    if run.rx.take().is_some() {
        run.status_line = "Cancelled".to_string();
    }
}

pub fn cancel_review(t: &mut Tabular, tab_id: usize) {
    if let Some(run) = t.git.reviews.get_mut(&tab_id) {
        stop_run(run);
    }
}

/// Lepas worktree review tab ini: thread review yang memilikinya berhenti
/// dan menghapusnya (dipanggil `start_review`, akhir review, dan saat tab
/// MR ditutup).
pub fn drop_review_worktree(t: &mut Tabular, tab_id: usize) {
    if let Some(run) = t.git.reviews.get_mut(&tab_id) {
        run.stop.store(true, Ordering::SeqCst);
        if let Some((_, dest)) = run.worktree.take() {
            log::debug!("[GIT] releasing review worktree {}", dest.display());
        }
    }
}

/// Tab Git `tab_id` akan ditutup: hentikan review dan insights, lalu buang
/// state runtime-nya.
pub fn on_tab_closed(t: &mut Tabular, tab_id: usize) {
    cancel_review(t, tab_id);
    drop_review_worktree(t, tab_id);
    if let Some(st) = tab_by_id(t, tab_id) {
        st.insights_cancel.store(true, Ordering::SeqCst);
    }
    t.git.reviews.remove(&tab_id);
    t.git.graphs.remove(&tab_id);
}

fn poll_reviews(git: &mut GitUiState) {
    for run in git.reviews.values_mut() {
        poll_review(run);
    }
}

fn poll_review(run: &mut ReviewRun) {
    let Some(rx) = run.rx.take() else {
        return;
    };
    let failure = loop {
        match rx.try_recv() {
            Ok(AgentEvent::TextDelta(d)) => run.text.push_str(&d),
            Ok(AgentEvent::Progress(p)) => run.status_line = p.description,
            Ok(AgentEvent::ToolUse(name)) => run.status_line = format!("Using {name}…"),
            Ok(AgentEvent::Session(_)) => {}
            Ok(AgentEvent::Done { text, .. }) => {
                if run.text.trim().is_empty() {
                    run.text = text;
                }
                break run
                    .text
                    .trim()
                    .is_empty()
                    .then(|| "The AI returned an empty answer".to_string());
            }
            Ok(AgentEvent::Error(e)) => break Some(e),
            Err(mpsc::TryRecvError::Empty) => {
                run.rx = Some(rx);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                break run
                    .text
                    .trim()
                    .is_empty()
                    .then(|| "AI backend stopped without a reply".to_string());
            }
        }
    };
    match failure {
        Some(e) => fail_over(run, e),
        None => {
            run.cancel = None;
            // Thread review menghapus worktree sendiri saat agen selesai.
            run.worktree = None;
            run.rest.clear();
            run.status_line = format!("Done in {}s", run.started.elapsed().as_secs());
        }
    }
    if run.rx.is_none() {
        run.recommendation = review::prompt::parse_recommendation(&run.text);
    }
}

// ─── Polling per frame ──────────────────────────────────────────────────────

/// Pesan error untuk job yang panic.
pub(crate) const JOB_PANICKED: &str = "internal error (the background task stopped unexpectedly)";

/// Jalankan `job`; panic ditangkap dan diganti `on_panic` (atau
/// [`JobResult::Panicked`]) supaya UI selalu menerima satu hasil.
fn run_job_catching(job: impl FnOnce() -> JobResult, on_panic: Option<JobResult>) -> JobResult {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)) {
        Ok(r) => r,
        Err(payload) => {
            let msg = payload
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            log::error!("[GIT] background job panicked: {msg}");
            on_panic.unwrap_or(JobResult::Panicked)
        }
    }
}

/// Hasil pengganti `Op` untuk job `label` di repository `key` yang panic.
fn op_panicked(key: &str, label: &str) -> JobResult {
    JobResult::Op {
        key: key.to_string(),
        label: label.to_string(),
        res: Err(GitError::Command {
            action: label.to_string(),
            detail: JOB_PANICKED.to_string(),
        }),
    }
}

pub(crate) fn describe(e: &GitError) -> String {
    match e {
        GitError::Auth { action, detail } => format!(
            "git {action} needs credentials. Configure a credential helper or SSH key in a terminal, then try again.\n{detail}"
        ),
        other => other.to_string(),
    }
}

/// Terapkan hasil job dan jalankan refresh berkala. Dipanggil sekali per frame.
pub fn poll(t: &mut Tabular, ctx: &egui::Context) {
    let mut results = Vec::new();
    while let Ok(r) = t.git.rx.try_recv() {
        if !matches!(r, JobResult::Net { .. }) {
            t.git.pending = t.git.pending.saturating_sub(1);
        }
        results.push(r);
    }
    for r in results {
        apply(t, r, ctx);
    }
    for tab_id in std::mem::take(&mut t.git.close_tabs) {
        if let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id) {
            crate::editor::close_tab(t, idx);
        }
    }
    poll_reviews(&mut t.git);
    super::git_review_bulk::poll(t);
    t.git.avatars.poll(ctx);

    // Hentikan review dan buang Git Graph milik tab yang sudah ditutup.
    let live: std::collections::HashSet<usize> = t.query_tabs.iter().map(|q| q.id).collect();
    t.git.reviews.retain(|id, run| {
        let keep = live.contains(id);
        if !keep {
            // Tab ditutup lewat Close Others/Close All: thread review juga berhenti.
            stop_run(run);
        }
        keep
    });
    t.git.graphs.retain(|id, _| live.contains(id));

    // Refresh status saat jendela kembali fokus (file mungkin diubah di luar).
    let focused = ctx.input(|i| i.focused);
    if focused && !t.git.was_focused {
        if t.selected_menu == "Git" {
            refresh_status(t);
        }
        git_graph_jobs::refresh_open_graphs(t);
    }
    t.git.was_focused = focused;

    // Auto-refresh daftar MR yang pernah dimuat.
    let minutes = t.git.store.settings.auto_refresh_min;
    if minutes > 0 && t.git.repos_loaded {
        let due = |at: Option<Instant>| {
            at.is_some_and(|at| at.elapsed() >= Duration::from_secs(u64::from(minutes) * 60))
        };
        if !t.git.mrs_loading && due(t.git.mrs_loaded_at) {
            load_mrs(t, None);
        }
        let keys: Vec<String> = t
            .git
            .repo_ui
            .iter()
            .filter(|(_, u)| u.expanded && !u.mrs_loading && due(u.mrs_loaded_at))
            .map(|(k, _)| k.clone())
            .collect();
        for k in keys {
            load_mrs(t, Some(k));
        }
    }

    refresh_visible_ci(t, ctx);

    if t.git.has_pending() || t.git.avatars.is_loading() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

/// Auto-refresh CI tab MR yang terlihat selama check masih berjalan. Hanya
/// tab yang dibuka pengguna; tab tersembunyi tidak menghubungi provider.
fn refresh_visible_ci(t: &mut Tabular, ctx: &egui::Context) {
    let now = Instant::now();
    let mut due = Vec::new();
    let mut watching = false;
    for q in &t.query_tabs {
        let Some(st) = q.git_state.as_ref() else {
            continue;
        };
        if !matches!(st.view, GitView::MergeRequest { .. })
            || !super::split_view::is_tab_visible(t, q.id)
        {
            continue;
        }
        if st
            .extras
            .as_ref()
            .and_then(|x| x.ci.as_ref())
            .is_some_and(|ci| ci.summary().is_active())
        {
            watching = true;
        }
        if ci_due(st, now) {
            due.push(q.id);
        }
    }
    for id in due {
        with_tab_state(t, id, |t, st| load_mr_extras(t, id, st));
    }
    if watching {
        // Bangunkan UI supaya refresh berikutnya tetap terjadi tanpa input.
        ctx.request_repaint_after(Duration::from_secs(5));
    }
}

fn apply(t: &mut Tabular, r: JobResult, ctx: &egui::Context) {
    match r {
        JobResult::Net { key, event } => {
            apply_net_event(t, key, event);
            ctx.request_repaint();
        }
        JobResult::Status { key, res } => {
            let ui = t.git.ui_mut(&key);
            ui.status_loading = false;
            match res {
                Ok((s, st)) => {
                    ui.status = Some(s);
                    ui.repo_state = st;
                    ui.status_error = None;
                }
                Err(e) => {
                    ui.status = None;
                    ui.status_error = Some(describe(&e));
                }
            }
            // Konflik baru saja disimpan: lanjut ke konflik berikutnya.
            if let Some(done) = ui.open_next_conflict_after.take()
                && let Some(next) = ui
                    .status
                    .as_ref()
                    .and_then(|s| next_conflict_path(s, &done))
            {
                open_conflict(t, &key, &next);
            }
        }
        JobResult::Extras { key, update } => super::git_extras_ui::apply(t, &key, update),
        JobResult::Branches { key, res } => match res {
            Ok(b) => t.git.ui_mut(&key).branches = b,
            Err(e) => log::warn!("[GIT] branch list failed: {e}"),
        },
        JobResult::Files { key, res } => {
            let ui = t.git.ui_mut(&key);
            ui.files_loading = false;
            match res {
                Ok(files) => {
                    ui.file_tree = Some(Arc::new(crate::git::files::FileTree::build(&files)));
                    ui.files = Some(Arc::new(files));
                    ui.files_error = None;
                }
                Err(e) => {
                    log::warn!("[GIT] list files failed: {e}");
                    ui.files_error = Some(e.to_string());
                }
            }
        }
        JobResult::Log { key, skip, res } => {
            let ui = t.git.ui_mut(&key);
            ui.commits_loading = false;
            match res {
                Ok(page) => {
                    ui.commits_done = page.len() < gitlog::PAGE_SIZE;
                    let mut all = if skip == 0 {
                        Vec::new()
                    } else {
                        std::mem::take(&mut ui.commits)
                    };
                    all.extend(page);
                    ui.set_commits(all);
                }
                Err(e) => log::warn!("[GIT] log failed: {e}"),
            }
        }
        JobResult::Op { key, label, res } => {
            let repair_pull = (label == super::git_review_repair::PULL_LABEL)
                .then(|| super::git_review_repair::pull_result(&res));
            let engram_note = res
                .as_ref()
                .ok()
                .and_then(|_| engram_git_note(t, &key, &label));
            if let Some(text) = engram_note {
                t.engram_activity(crate::engram::ActivityKind::Git, text);
            }
            let ui = t.git.ui_mut(&key);
            ui.busy = None;
            // Pertanyaan yang masih terbuka berarti tidak dijawab sampai git berhenti.
            let sign_in_cancelled = ui.sign_in_cancelled || ui.ask.is_some();
            ui.progress = None;
            ui.ask = None;
            ui.answer_tx = None;
            ui.net_op = false;
            ui.sign_in_cancelled = false;
            let mut close_rebase = false;
            let mut rebase_conflict: Option<String> = None;
            match res {
                Ok(note) if label == super::git_rebase_view::REBASE_LABEL => {
                    match super::git_rebase_view::decode_stopped(&note) {
                        Some((reason, conflict)) => {
                            let reason = reason.trim().trim_end_matches('.');
                            let msg = format!(
                                "Rebase stopped: {reason}. Resolve the conflicts, then Continue."
                            );
                            log::warn!("[GIT] interactive rebase stopped");
                            ui.last_error = Some(msg.clone());
                            t.toasts.warning(msg);
                            rebase_conflict = conflict;
                        }
                        None => {
                            t.toasts.success("Interactive rebase completed".to_string());
                            if !note.is_empty() {
                                log::warn!("[GIT] {note}");
                                ui.last_error = Some(note.clone());
                                t.toasts.warning(note);
                            }
                            close_rebase = true;
                        }
                    }
                }
                Ok(note) => {
                    if label == "Commit" {
                        ui.commit_message.clear();
                        ui.amend = false;
                    }
                    // Pull sukses tetapi autostash bentrok: beri peringatan.
                    if label == "Pull" && !note.is_empty() {
                        log::warn!("[GIT] {note}");
                        ui.last_error = Some(note.clone());
                        t.toasts.warning(note);
                    } else if !matches!(label.as_str(), "Stage" | "Unstage")
                        && !PARTIAL_LABELS.contains(&label.as_str())
                    {
                        t.toasts.success(format!("{label} completed"));
                    }
                }
                Err(GitError::Cancelled) => t.toasts.info(format!("{label} cancelled")),
                Err(GitError::Auth { .. }) if sign_in_cancelled => {
                    ui.last_error = Some(SIGN_IN_CANCELLED.to_string());
                    t.toasts.warning(format!("{label}: {SIGN_IN_CANCELLED}"));
                }
                // Diff berubah sejak ditampilkan: bukan kegagalan git, tab dimuat ulang.
                Err(e) if describe(&e).contains(ops::STALE_DIFF) => {
                    log::info!("[GIT] {label} refused: stale diff");
                    t.toasts.warning(ops::STALE_DIFF);
                }
                Err(e) => {
                    let msg = describe(&e);
                    log::warn!("[GIT] {label} failed: {msg}");
                    ui.last_error = Some(msg.clone());
                    t.toasts.error(format!("{label} failed: {msg}"));
                }
            }
            if close_rebase
                && let Some(idx) = find_tab(
                    t,
                    |s| matches!(&s.view, GitView::Rebase { key: k, .. } if *k == key),
                )
            {
                crate::editor::close_tab(t, idx);
            }
            if let Some(path) = rebase_conflict {
                open_conflict(t, &key, &path);
            }
            refresh_all(t, &key);
            reload_file_diffs(t, &key);
            git_graph_jobs::on_repo_changed(t, &key);
            if let Some(res) = repair_pull {
                super::git_review_repair::on_pulled(t, &key, res);
            }
        }
        JobResult::Cloned {
            entry_key,
            project,
            dest,
            res,
        } => {
            t.git.clone_busy = false;
            let sign_in_cancelled = t.git.clone_sign_in_cancelled || t.git.clone_ask.is_some();
            t.git.clone_progress = None;
            t.git.clone_ask = None;
            t.git.clone_answer_tx = None;
            t.git.clone_sign_in_cancelled = false;
            match res {
                Ok(()) => {
                    t.toasts.success(format!("Cloned into {}", dest.display()));
                    t.git
                        .store
                        .add_to_project(&dest.to_string_lossy(), project.as_deref());
                    if let Err(e) = t.git.save_store() {
                        t.toasts.error(e);
                    }
                    reload_repos(t);
                    // Isi folder untuk group diagram / folder API yang menunjuk URL ini.
                    let key = entry_key.or_else(|| {
                        t.git
                            .repos
                            .iter()
                            .find(|r| r.path.as_ref().is_some_and(|p| same_dir(p, &dest)))
                            .map(|r| r.key.clone())
                    });
                    if let Some(k) = key {
                        link_folder_to_items(t, &k);
                        set_expanded(t, &k, true);
                    }
                }
                Err(GitError::Cancelled) => t.toasts.info("Clone cancelled"),
                Err(GitError::Auth { .. }) if sign_in_cancelled => {
                    t.toasts.warning(format!("Clone: {SIGN_IN_CANCELLED}"));
                }
                Err(e) => t.toasts.error(format!("Clone failed: {}", describe(&e))),
            }
        }
        JobResult::Mrs { key, results } => {
            let mut list = Vec::new();
            let mut errors = Vec::new();
            for (provider, res) in results {
                match res {
                    Ok(l) => list.extend(l),
                    Err(e) => {
                        let label = provider.map(Provider::label).unwrap_or("Review");
                        log::warn!("[GIT] {label} merge requests failed: {e}");
                        errors.push(format!("{label}: {e}"));
                    }
                }
            }
            match key {
                Some(k) => {
                    let ui = t.git.ui_mut(&k);
                    ui.mrs_loading = false;
                    ui.mrs_loaded_at = Some(Instant::now());
                    ui.mrs = list;
                    ui.mr_errors = errors;
                }
                None => {
                    let git = &mut t.git;
                    git.mrs_loading = false;
                    git.mrs_loaded_at = Some(Instant::now());
                    git.mrs = list;
                    git.mr_errors = errors;
                }
            }
        }
        JobResult::MrDetails { tab_id, res } => {
            let Some(st) = tab_by_id(t, tab_id) else {
                return;
            };
            st.loading = false;
            match res {
                Ok((mr, files)) => {
                    st.view = GitView::MergeRequest { mr };
                    st.mr_files = files;
                    st.search_key = None;
                    st.error = None;
                    if !st.mr_files.is_empty() {
                        select_mr_file(st, 0);
                    }
                    with_tab_state(t, tab_id, |t, st| {
                        start_insights(t, tab_id, st);
                        load_mr_extras(t, tab_id, st);
                    });
                }
                Err(e) => st.error = Some(e.to_string()),
            }
        }
        JobResult::MrInsights {
            tab_id,
            cancel,
            res,
        } => {
            let Some(st) = tab_by_id(t, tab_id) else {
                return;
            };
            if !Arc::ptr_eq(&st.insights_cancel, &cancel) {
                return;
            }
            st.insights_loading = false;
            match res {
                Ok(i) => {
                    st.insights = Some(Arc::new(i));
                    st.insights_error = None;
                }
                Err(e) => st.insights_error = Some(e),
            }
        }
        JobResult::MrAction {
            tab_id,
            action,
            res,
        } => {
            let mut ok = false;
            if let Some(st) = tab_by_id(t, tab_id) {
                st.busy = None;
                st.confirm = None;
                match &res {
                    Ok(()) => {
                        ok = true;
                        if let GitView::MergeRequest { mr } = &mut st.view {
                            match action {
                                MrConfirm::Merge => mr.state = review::MrState::Merged,
                                MrConfirm::Close => mr.state = review::MrState::Closed,
                                MrConfirm::Approve | MrConfirm::RequestChanges => {}
                            }
                        }
                        if matches!(action, MrConfirm::Approve | MrConfirm::RequestChanges) {
                            st.comment.clear();
                            st.comment_preview = false;
                        }
                    }
                    Err(e) => st.error = Some(e.to_string()),
                }
            }
            match res {
                Ok(()) => t.toasts.success(match action {
                    MrConfirm::Merge => "Merge request merged",
                    MrConfirm::Close => "Merge request closed",
                    MrConfirm::Approve => "Merge request approved",
                    MrConfirm::RequestChanges => "Changes requested",
                }),
                Err(e) => t.toasts.error(format!("Action failed: {e}")),
            }
            if ok && matches!(action, MrConfirm::Merge | MrConfirm::Close) {
                reload_mr_lists(t);
            }
        }
        JobResult::Repair { tab_id, ev } => super::git_review_repair::apply(t, tab_id, ev),
        JobResult::Comment { tab_id, res } => {
            let ok = res.is_ok();
            if let Some(st) = tab_by_id(t, tab_id) {
                st.busy = None;
                if ok {
                    st.comment.clear();
                    st.comment_preview = false;
                }
            }
            match res {
                Ok(()) => t.toasts.success("Comment posted"),
                Err(e) => t.toasts.error(format!("Comment failed: {e}")),
            }
        }
        JobResult::Patch { tab_id, res } => {
            let Some(st) = tab_by_id(t, tab_id) else {
                return;
            };
            st.loading = false;
            match res {
                Ok(p) => {
                    st.error = None;
                    st.set_patch(&p);
                }
                Err(e) => st.error = Some(e.to_string()),
            }
        }
        JobResult::FileHistory { tab_id, skip, res } => {
            if let Some(st) = tab_by_id(t, tab_id) {
                st.revisions_loading = false;
                match res {
                    // Halaman lama yang datang terlambat diabaikan.
                    Ok(page) if skip == st.revisions.len() => {
                        st.revisions_done = page.len() < HISTORY_PAGE;
                        st.revisions.extend(page);
                        st.revisions_error = None;
                    }
                    Ok(_) => {}
                    Err(e) => st.revisions_error = Some(describe(&e)),
                }
            }
        }
        JobResult::RebasePlan { tab_id, res } => {
            if let Some(st) = tab_by_id(t, tab_id) {
                st.loading = false;
                match res {
                    Ok(ed) => {
                        st.error = None;
                        st.rebase = Some(*ed);
                    }
                    Err(e) => st.error = Some(e),
                }
            }
        }
        JobResult::FileHistoryTarget { res } => match res {
            Ok((repo, rel)) => open_file_history(t, repo, rel),
            Err(e) => t.toasts.error(e),
        },
        JobResult::CommitByHash { repo, res } => match res {
            Ok(Some(c)) => open_commit_in(t, repo, &c),
            Ok(None) => t.toasts.error("Commit not found in this repository"),
            Err(e) => t
                .toasts
                .error(format!("Cannot open the commit: {}", describe(&e))),
        },
        JobResult::ImageDiff { tab_id, path, res } => {
            if let Some(st) = tab_by_id(t, tab_id) {
                // Hasil untuk file lain (pengguna sudah pindah file) dibuang.
                if super::git_view::view_path(st).as_deref() == Some(path.as_str()) {
                    st.image = Some(*res);
                }
            }
        }
        JobResult::ConflictLoaded { tab_id, res } => {
            let kind = tab_by_id(t, tab_id).and_then(|st| match &st.view {
                GitView::Conflict { key, path, .. } => Some((key.clone(), path.clone())),
                _ => None,
            });
            let kind = kind.and_then(|(key, path)| {
                t.git
                    .ui(&key)
                    .and_then(|u| u.status.as_ref())
                    .and_then(|s| s.conflict_kinds.get(&path).copied())
            });
            let Some(st) = tab_by_id(t, tab_id) else {
                return;
            };
            st.loading = false;
            match res {
                Ok(content) => {
                    st.error = None;
                    st.conflict = Some(ConflictEditor::new(content, kind));
                }
                Err(e) => st.error = Some(describe(&e)),
            }
        }
        JobResult::ConflictSaved { tab_id, key, res } => {
            if t.git.ui(&key).and_then(|u| u.busy.as_deref()) == Some(CONFLICT_SAVE_LABEL) {
                t.git.ui_mut(&key).busy = None;
            }
            let path = tab_by_id(t, tab_id).and_then(|st| {
                if let Some(ed) = st.conflict.as_mut() {
                    ed.saving = false;
                    ed.whole = None;
                }
                match &st.view {
                    GitView::Conflict { path, .. } => Some(path.clone()),
                    _ => None,
                }
            });
            match conflict_save_outcome(&res) {
                ConflictSaveOutcome::Resolved => {
                    let path = path.unwrap_or_default();
                    t.toasts.success(format!("{} resolved", file_name(&path)));
                    t.git.ui_mut(&key).open_next_conflict_after = Some(path);
                    t.git.confirmed_close_conflict = Some(tab_id);
                    if let Some(idx) = t.query_tabs.iter().position(|q| q.id == tab_id) {
                        crate::editor::close_tab(t, idx);
                    }
                    t.git.confirmed_close_conflict = None;
                    refresh_all(t, &key);
                    reload_file_diffs(t, &key);
                }
                ConflictSaveOutcome::FileChanged => t.toasts.warning(conflict::FILE_CHANGED),
                ConflictSaveOutcome::Stale => {
                    t.toasts.warning(conflict::NOT_CONFLICTED);
                    refresh_all(t, &key);
                    load_conflict(t, tab_id);
                }
                ConflictSaveOutcome::NotStaged(detail) => {
                    log::warn!("[GIT] resolved file saved but not staged: {detail}");
                    t.toasts
                        .error(format!("Saved, but could not stage: {detail}"));
                    refresh_all(t, &key);
                    load_conflict(t, tab_id);
                }
                ConflictSaveOutcome::Failed(msg) => {
                    log::warn!("[GIT] resolve conflict failed: {msg}");
                    t.toasts.error(format!("Resolve failed: {msg}"));
                }
            }
        }
        JobResult::CommitDetail { tab_id, res } => {
            let mut first = false;
            if let Some(st) = tab_by_id(t, tab_id) {
                st.loading = false;
                match res {
                    Ok((msg, files)) => {
                        st.commit_message = msg;
                        first = !files.is_empty();
                        st.commit_files = files;
                    }
                    Err(e) => st.error = Some(e.to_string()),
                }
            }
            if first {
                load_commit_file(t, tab_id, 0);
            }
        }
        JobResult::CommitMessage { key, res } => {
            let ui = t.git.ui_mut(&key);
            ui.commit_ai_busy = false;
            match res {
                Ok(m) if !m.is_empty() => ui.commit_message = m,
                Ok(_) => t.toasts.info("AI returned an empty commit message"),
                Err(e) => t.toasts.error(format!("Commit message: {e}")),
            }
        }
        JobResult::Graph(job) => git_graph_jobs::apply(t, job, ctx),
        JobResult::PrDefaults { key, res } => {
            super::git_review_create::apply_defaults(t, &key, res)
        }
        JobResult::PrCreated { key, res } => {
            super::git_review_create::apply_created(t, &key, res);
            ctx.request_repaint();
        }
        JobResult::MrExtras { tab_id, res } => {
            let Some(st) = tab_by_id(t, tab_id) else {
                return;
            };
            st.extras_loading = false;
            st.ci_checked_at = Some(Instant::now());
            match res {
                Ok(x) => {
                    st.extras = Some(x);
                    st.extras_error = None;
                }
                Err(e) => {
                    log::warn!("[GIT] loading comments and CI failed: {e}");
                    st.extras_error = Some(e.to_string());
                }
            }
        }
        JobResult::LineComment { tab_id, res } => {
            let stale = res
                .as_ref()
                .err()
                .is_some_and(review::github::is_stale_head);
            if let Some(st) = tab_by_id(t, tab_id) {
                st.busy = None;
                if res.is_ok() {
                    st.line_comment.clear();
                    st.line_comment_preview = false;
                    st.comment_anchor = None;
                }
            }
            match res {
                Ok(()) => {
                    t.toasts.success("Comment posted");
                    with_tab_state(t, tab_id, |t, st| load_mr_extras(t, tab_id, st));
                }
                Err(_) if stale => {
                    // Head PR bergeser: muat ulang detail (dan head baru), lalu minta coba lagi.
                    t.toasts.error(review::github::STALE_HEAD);
                    with_tab_state(t, tab_id, |t, st| reload_merge_request(t, tab_id, st));
                }
                Err(e) => t.toasts.error(format!("Comment failed: {e}")),
            }
        }
        JobResult::Panicked => t
            .toasts
            .error("A background git task stopped unexpectedly. Check the log for details."),
    }
}

/// Teks Engram untuk operasi git penting yang berhasil; `None` untuk operasi
/// rutin (stage, fetch, checkout, …).
fn engram_git_note(t: &Tabular, key: &str, label: &str) -> Option<String> {
    let important = matches!(
        label,
        "Commit"
            | "Push"
            | "Merge"
            | "Rebase"
            | "Cherry pick"
            | "Revert"
            | "Push tag"
            | "Create branch"
    );
    if !important {
        return None;
    }
    let repo = t
        .git
        .path_of(key)
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| key.to_string());
    let ui = t.git.ui(key);
    let branch = ui
        .and_then(|u| u.status.as_ref())
        .and_then(|s| s.branch.clone())
        .map(|b| format!(" on branch {b}"))
        .unwrap_or_default();
    let mut text = format!("Git {} in repository {repo}{branch}", label.to_lowercase());
    if label == "Commit"
        && let Some(msg) = ui
            .map(|u| u.commit_message.trim())
            .filter(|m| !m.is_empty())
    {
        text.push_str(&format!(": \"{}\"", msg.lines().next().unwrap_or(msg)));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mr_state_with_files() -> GitTabState {
        let mr = review::types::sample_mr(Provider::GitLab, "group/sub/app", 12);
        let mut st = GitTabState::new(GitView::MergeRequest { mr });
        st.mr_files = [("src/a.rs", "+one"), ("src/b.rs", "+two"), ("c.md", "+TWO")]
            .into_iter()
            .map(|(name, patch)| ChangedFile {
                filename: name.into(),
                old_filename: None,
                status: review::FileStatus::Modified,
                additions: 1,
                deletions: 0,
                patch: Some(format!("@@ -1,1 +1,1 @@\n{patch}\n")),
            })
            .collect();
        st
    }

    #[test]
    fn search_selects_first_match() {
        let mut st = mr_state_with_files();
        select_mr_file(&mut st, 0);
        st.file_filter = "Two".into();
        update_mr_search(&mut st);
        assert_eq!(st.search_hits, vec![false, true, true]);
        assert_eq!(st.selected_file, Some(1));
        // Tanpa hasil, lalu dikosongkan: file terpilih tetap.
        st.file_filter = "nothing".into();
        update_mr_search(&mut st);
        st.file_filter.clear();
        update_mr_search(&mut st);
        assert_eq!(st.selected_file, Some(1));
        assert_eq!(st.search_hits, vec![true; 3]);
    }

    #[test]
    fn search_hits_recomputed_only_on_change() {
        let mut st = mr_state_with_files();
        st.file_filter = "two".into();
        update_mr_search(&mut st);
        // Pengguna memilih file lain; kueri yang sama tidak memindahkannya.
        select_mr_file(&mut st, 2);
        update_mr_search(&mut st);
        assert_eq!(st.selected_file, Some(2));
        // File dimuat ulang: dihitung lagi, pilihan yang masih cocok bertahan.
        st.search_key = None;
        st.mr_files.remove(0);
        st.selected_file = Some(1);
        update_mr_search(&mut st);
        assert_eq!(st.search_hits, vec![true, true]);
        assert_eq!(st.selected_file, Some(1));
    }

    #[test]
    fn tab_title_has_repo_and_number() {
        let mut mr = review::types::sample_mr(Provider::GitLab, "group/sub/app", 12);
        mr.title = "x".repeat(60);
        let t = mr_tab_title(&mr);
        assert!(
            t.ends_with(&format!("[app] !12 {}…", "x".repeat(40))),
            "{t}"
        );
    }

    #[test]
    fn panicking_op_job_still_reports_a_result() {
        let r = run_job_catching(|| panic!("boom"), Some(op_panicked("k", "Fetch")));
        assert!(matches!(
            r,
            JobResult::Op { ref key, ref label, res: Err(GitError::Command { .. }) }
                if key == "k" && label == "Fetch"
        ));
        assert!(matches!(
            run_job_catching(|| panic!("boom"), None),
            JobResult::Panicked
        ));

        // Lewat thread sungguhan: hasil pengganti tetap tiba di channel.
        let mut t = Tabular::new();
        let before = t.git.pending;
        t.git
            .spawn_or(|| panic!("boom"), Some(op_panicked("k", "Pull")));
        assert_eq!(t.git.pending, before + 1);
        let got = t
            .git
            .rx
            .recv_timeout(Duration::from_secs(10))
            .expect("hasil job");
        assert!(matches!(got, JobResult::Op { res: Err(_), .. }));
    }

    #[test]
    fn ci_due_rules() {
        let mr_view = GitView::MergeRequest {
            mr: crate::git::review::MergeRequest {
                id: 1,
                number: 1,
                title: String::new(),
                description: String::new(),
                author: String::new(),
                source_branch: String::new(),
                target_branch: String::new(),
                state: review::MrState::Open,
                url: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                provider: Provider::GitHub,
                repo_full_name: "o/r".into(),
                labels: Vec::new(),
                reviewers: Vec::new(),
                comment_count: 0,
                additions: 0,
                deletions: 0,
                changed_files_count: 0,
                is_draft: false,
                gitlab_project_id: None,
                head_sha: None,
            },
        };
        let with_ci = |state| {
            let mut st = GitTabState::new(mr_view.clone());
            st.extras = Some(review::MrExtras {
                ci: Some(review::CiStatus {
                    checks: vec![review::CiCheck {
                        name: "build".into(),
                        state,
                        url: None,
                    }],
                    url: None,
                }),
                ..Default::default()
            });
            st
        };
        let start = Instant::now();
        let mut st = with_ci(review::CiState::Success);
        st.ci_checked_at = Some(start);
        assert!(!ci_due(&st, start + Duration::from_secs(60)));

        let mut st = with_ci(review::CiState::Pending);
        st.ci_checked_at = Some(start);
        assert!(!ci_due(&st, start + Duration::from_secs(10)));
        assert!(ci_due(&st, start + Duration::from_secs(31)));

        st.extras_loading = true;
        assert!(!ci_due(&st, start + Duration::from_secs(31)));
    }

    fn ask_req(id: &str) -> AskRequest {
        AskRequest {
            id: id.into(),
            prompt: "Password for 'https://u@h': ".into(),
            kind: crate::git::askpass::PromptKind::Password,
        }
    }

    #[test]
    fn net_event_updates_repo_progress() {
        let mut t = Tabular::new();
        let ctx = egui::Context::default();
        let p = Progress {
            phase: "Receiving objects".into(),
            percent: Some(40),
            done: Some(4),
            total: Some(10),
        };
        apply(
            &mut t,
            JobResult::Net {
                key: Some("k".into()),
                event: NetEvent::Progress(p.clone()),
            },
            &ctx,
        );
        assert_eq!(t.git.ui("k").and_then(|u| u.progress.clone()), Some(p));
        apply(
            &mut t,
            JobResult::Net {
                key: Some("k".into()),
                event: NetEvent::Ask(ask_req("1")),
            },
            &ctx,
        );
        assert_eq!(
            t.git
                .ui("k")
                .and_then(|u| u.ask.as_ref())
                .map(|a| a.req.id.clone()),
            Some("1".into())
        );
        // Clone (tanpa repository) memakai state clone.
        apply(
            &mut t,
            JobResult::Net {
                key: None,
                event: NetEvent::Ask(ask_req("9")),
            },
            &ctx,
        );
        assert!(t.git.clone_ask.is_some());
    }

    #[test]
    fn cancel_network_ops_flags_running_ops_only() {
        let mut t = Tabular::new();
        assert_eq!(cancel_network_ops(&mut t), 0);
        {
            let ui = t.git.ui_mut("net");
            ui.busy = Some("Fetch".into());
            ui.net_op = true;
        }
        t.git.ui_mut("local").busy = Some("Commit".into());
        t.git.clone_busy = true;
        assert_eq!(cancel_network_ops(&mut t), 2);
        assert!(
            t.git
                .ui("net")
                .is_some_and(|u| u.cancel.load(Ordering::SeqCst))
        );
        assert!(
            !t.git
                .ui("local")
                .is_some_and(|u| u.cancel.load(Ordering::SeqCst))
        );
        assert!(t.git.clone_cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn answer_clears_pending_and_input() {
        let mut t = Tabular::new();
        let (tx, rx) = mpsc::channel();
        {
            let ui = t.git.ui_mut("k");
            ui.answer_tx = Some(tx);
            ui.ask = Some(PendingAsk {
                key: Some("k".into()),
                req: ask_req("3"),
                input: "typed".into(),
            });
        }
        answer_ask(&mut t, Some("k"), Some("typed".into()));
        assert!(t.git.ui("k").is_some_and(|u| u.ask.is_none()));
        let got = rx.try_recv().expect("jawaban");
        assert_eq!(got.id, "3");
        assert_eq!(got.value.as_deref(), Some("typed"));
        // Batal: nilai None dan tanda "sign-in dibatalkan".
        t.git.ui_mut("k").ask = Some(PendingAsk {
            key: Some("k".into()),
            req: ask_req("4"),
            input: String::new(),
        });
        answer_ask(&mut t, Some("k"), None);
        let got = rx.try_recv().expect("batal");
        assert_eq!((got.id.as_str(), got.value.is_none()), ("4", true));
        assert!(t.git.ui("k").is_some_and(|u| u.sign_in_cancelled));
        // Tanpa pertanyaan menunggu: tidak ada yang dikirim.
        answer_ask(&mut t, Some("k"), Some("x".into()));
        assert!(rx.try_recv().is_err());
    }

    fn repo(key: &str) -> RepoEntry {
        RepoEntry {
            key: key.into(),
            name: key.into(),
            path: Some(PathBuf::from(format!("/tmp/{key}"))),
            url: None,
            links: Vec::new(),
        }
    }

    #[test]
    fn file_history_tab_reused_per_path() {
        let mut t = Tabular::new();
        let repo = PathBuf::from("/no/such/repo");
        let count = |t: &Tabular| {
            t.query_tabs
                .iter()
                .filter(|tab| {
                    tab.git_state
                        .as_ref()
                        .is_some_and(|s| matches!(s.view, GitView::FileHistory { .. }))
                })
                .count()
        };
        open_file_history(&mut t, repo.clone(), "src/a.rs".into());
        open_file_history(&mut t, repo.clone(), "src/a.rs".into());
        assert_eq!(count(&t), 1);
        open_file_history(&mut t, repo, "src/b.rs".into());
        assert_eq!(count(&t), 2);
    }

    #[test]
    fn command_repo_key_uses_focused_git_tab() {
        let mut t = Tabular::new();
        t.git.repos = vec![repo("a"), repo("b")];
        t.query_tabs.clear();
        for key in ["a", "b"] {
            crate::editor::create_new_tab(&mut t, key.into(), String::new());
            let idx = t.active_tab_index;
            t.query_tabs[idx].git_state = Some(GitTabState::new(GitView::Graph {
                key: key.into(),
                repo: format!("/tmp/{key}").into(),
            }));
        }
        crate::editor::switch_to_tab(&mut t, 0);
        assert_eq!(command_repo_key(&t), Ok("a".to_string()));
        t.split = Some(crate::window_egui::split_view::SplitView {
            secondary_tab_id: t.query_tabs[1].id,
            focus: crate::window_egui::split_view::SplitPane::Secondary,
            ratio: 0.5,
        });
        assert_eq!(command_repo_key(&t), Ok("b".to_string()));
    }

    #[test]
    fn conflict_editor_counts_and_dirty() {
        use crate::git::conflict::{ConflictContent, ConflictDoc, Resolution};
        let doc = ConflictDoc::parse(
            "<<<<<<< a\nx\n=======\ny\n>>>>>>> b\nm\n<<<<<<< a\np\n=======\nq\n>>>>>>> b\n",
        )
        .expect("parse");
        let mut ed = ConflictEditor::new(
            ConflictContent::Text { doc, hash: 1 },
            Some(crate::git::status::ConflictKind::BothModified),
        );
        assert_eq!(ed.choices.len(), 2);
        assert_eq!(ed.drafts.len(), 2);
        assert_eq!(ed.resolved_count(), 0);
        assert!(!ed.is_dirty());
        ed.choices[0] = Resolution::Ours;
        assert_eq!(ed.resolved_count(), 1);
        assert!(ed.is_dirty());
    }

    fn dirty_conflict_state() -> GitTabState {
        use crate::git::conflict::{ConflictContent, ConflictDoc, Resolution};
        let doc = ConflictDoc::parse("<<<<<<< a\nx\n=======\ny\n>>>>>>> b\n").expect("parse");
        let mut st = GitTabState::new(GitView::Conflict {
            key: "k".into(),
            repo: std::env::temp_dir().join("tabular-no-such-repo"),
            path: "f.txt".into(),
        });
        let mut ed = ConflictEditor::new(ConflictContent::Text { doc, hash: 1 }, None);
        ed.choices[0] = Resolution::Ours;
        st.conflict = Some(ed);
        st
    }

    #[test]
    fn conflict_save_waits_for_busy_repo() {
        let mut t = Tabular::new();
        t.git.ui_mut("k").busy = Some("Abort".into());
        let mut st = dirty_conflict_state();
        if let Some(ed) = st.conflict.as_mut() {
            ed.whole = Some(WholeAction::Keep);
        }
        save_conflict_in(&mut t, 7, &mut st);
        let ed = st.conflict.as_ref().expect("editor");
        assert!(!ed.saving, "simpan tidak boleh jalan saat repo sibuk");
        assert_eq!(ed.whole, None);
        assert_eq!(t.git.ui("k").and_then(|u| u.busy.as_deref()), Some("Abort"));

        t.git.ui_mut("k").busy = None;
        let mut st = dirty_conflict_state();
        save_conflict_in(&mut t, 7, &mut st);
        assert!(st.conflict.as_ref().is_some_and(|e| e.saving));
        assert_eq!(
            t.git.ui("k").and_then(|u| u.busy.as_deref()),
            Some(CONFLICT_SAVE_LABEL)
        );
    }

    #[test]
    fn conflict_save_outcome_mapping() {
        use crate::git::conflict;
        assert_eq!(
            conflict_save_outcome(&Ok(())),
            ConflictSaveOutcome::Resolved
        );
        let cmd = |action: &str, detail: &str| -> Result<(), GitError> {
            Err(GitError::Command {
                action: action.into(),
                detail: detail.into(),
            })
        };
        assert_eq!(
            conflict_save_outcome(&cmd(conflict::STAGE_ACTION, "index.lock")),
            ConflictSaveOutcome::NotStaged("index.lock".into())
        );
        assert_eq!(
            conflict_save_outcome(&cmd("save", conflict::FILE_CHANGED)),
            ConflictSaveOutcome::FileChanged
        );
        assert_eq!(
            conflict_save_outcome(&cmd("resolve", conflict::NOT_CONFLICTED)),
            ConflictSaveOutcome::Stale
        );
        assert!(matches!(
            conflict_save_outcome(&cmd("checkout", "boom")),
            ConflictSaveOutcome::Failed(_)
        ));
    }

    #[test]
    fn next_conflict_path_skips_current() {
        let fc = |p: &str| FileChange {
            path: p.into(),
            orig_path: None,
            kind: crate::git::status::ChangeKind::Conflicted,
        };
        let st = RepoStatus {
            conflicted: vec![fc("b"), fc("a"), fc("c")],
            ..Default::default()
        };
        assert_eq!(next_conflict_path(&st, "b").as_deref(), Some("c"));
        assert_eq!(next_conflict_path(&st, "c").as_deref(), Some("a"));
        // Path yang sudah selesai (tidak ada lagi di status).
        assert_eq!(next_conflict_path(&st, "bb").as_deref(), Some("c"));
        let only = RepoStatus {
            conflicted: vec![fc("b")],
            ..Default::default()
        };
        assert_eq!(next_conflict_path(&only, "b"), None);
        assert_eq!(next_conflict_path(&RepoStatus::default(), "b"), None);
    }

    #[test]
    fn hunk_buttons_per_source() {
        assert_eq!(
            hunk_buttons(DiffSource::Worktree),
            &["Stage hunk", "Discard hunk"]
        );
        assert_eq!(hunk_buttons(DiffSource::Staged), &["Unstage hunk"]);
        assert!(hunk_buttons(DiffSource::Untracked).is_empty());
        assert!(hunk_buttons(DiffSource::Conflict).is_empty());
    }

    #[test]
    fn reload_file_diffs_targets_only_that_repo() {
        let mut t = Tabular::new();
        t.query_tabs.clear();
        // Folder yang tidak ada: job reload tidak pernah menyentuh repo nyata.
        let base =
            std::env::temp_dir().join(format!("tabular-reload-missing-{}", std::process::id()));
        for key in ["a", "b"] {
            let mut st = GitTabState::new(GitView::FileDiff {
                key: key.into(),
                repo: base.join(key),
                path: "f.txt".into(),
                orig: None,
                source: DiffSource::Worktree,
            });
            st.loading = false;
            open_tab(&mut t, None, key.into(), st);
        }
        reload_file_diffs(&mut t, "a");
        let loading: Vec<(String, bool)> = t
            .query_tabs
            .iter()
            .filter_map(|q| q.git_state.as_ref())
            .map(|s| match &s.view {
                GitView::FileDiff { key, .. } => (key.clone(), s.loading),
                _ => (String::new(), s.loading),
            })
            .collect();
        assert_eq!(
            loading,
            vec![("a".to_string(), true), ("b".to_string(), false)]
        );
    }

    #[test]
    fn type_change_diff_has_no_partial_controls() {
        let mut st = GitTabState::new(GitView::FileDiff {
            key: "a".into(),
            repo: std::env::temp_dir().join("tabular-typechange-missing"),
            path: "l".into(),
            orig: None,
            source: DiffSource::Worktree,
        });
        st.set_patch(
            "diff --git a/l b/l\ndeleted file mode 100644\nindex 1..0\n--- a/l\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\ndiff --git a/l b/l\nnew file mode 120000\nindex 0..2\n--- /dev/null\n+++ b/l\n@@ -0,0 +1 @@\n+target\n\\ No newline at end of file\n",
        );
        assert!(
            st.partial_block
                .is_some_and(|b| b.reason().contains("as a whole")),
            "{:?}",
            st.partial_block
        );
    }

    #[test]
    fn partial_command_needs_a_selection_in_the_focused_diff() {
        let mut t = Tabular::new();
        t.query_tabs.clear();
        crate::editor::create_new_tab(&mut t, "q".into(), String::new());
        assert_eq!(
            run_partial_command(&mut t, PartialOp::Stage),
            Err("Open a file diff in the Git tab first".to_string())
        );
        let mut st = GitTabState::new(GitView::FileDiff {
            key: "a".into(),
            repo: std::env::temp_dir().join("tabular-partial-cmd-missing"),
            path: "f.txt".into(),
            orig: None,
            source: DiffSource::Worktree,
        });
        st.set_patch("diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n-a\n+b\n");
        open_tab(&mut t, None, "f".into(), st);
        assert_eq!(
            run_partial_command(&mut t, PartialOp::Stage),
            Err("Select lines in the diff first".to_string())
        );
        let idx = t.active_tab_index;
        if let Some(s) = t.query_tabs[idx].git_state.as_mut() {
            s.selection.insert(LineSel { hunk: 0, line: 1 });
        }
        assert!(run_partial_command(&mut t, PartialOp::Unstage).is_err());
        // Discard tidak langsung jalan: dialog konfirmasi dulu.
        assert_eq!(run_partial_command(&mut t, PartialOp::Discard), Ok(()));
        assert!(matches!(
            t.git.confirm,
            Some((_, SidebarConfirm::DiscardLines { count: 1, .. }))
        ));
    }

    #[test]
    fn git_command_repo_needs_one_clear_target() {
        let mut t = Tabular::new();
        t.git.repos.clear();
        assert!(command_repo_key(&t).is_err());
        t.git.repos = vec![repo("a"), repo("b")];
        assert!(command_repo_key(&t).is_err());
        t.git.ui_mut("b").expanded = true;
        assert_eq!(command_repo_key(&t), Ok("b".to_string()));
        t.git.repos = vec![repo("only")];
        assert_eq!(command_repo_key(&t), Ok("only".to_string()));
    }

    /// Push/Commit dari palette tanpa status repo yang sudah dimuat tidak boleh
    /// diam saja atau melapor "Nothing to commit": beri tahu dan muat status.
    #[test]
    fn git_command_waits_for_repository_status() {
        let mut t = Tabular::new();
        t.git.repos = vec![repo("only")];
        t.git.repos_loaded = true;
        assert_eq!(command_target(&mut t, false), Ok("only".to_string()));
        let err = command_target(&mut t, true).unwrap_err();
        assert!(err.contains("still loading"), "{err}");
        assert!(t.git.ui("only").is_some_and(|u| u.status_loading));
        t.git.ui_mut("only").status = Some(Default::default());
        assert_eq!(command_target(&mut t, true), Ok("only".to_string()));
    }

    fn run_for_test() -> ReviewRun {
        let (_tx, rx) = mpsc::channel();
        ReviewRun {
            text: String::new(),
            rx: Some(rx),
            cancel: None,
            error: None,
            recommendation: None,
            backend_label: String::new(),
            status_line: String::new(),
            started: Instant::now(),
            md_cache: Default::default(),
            shown: Default::default(),
            worktree: None,
            stop: Arc::new(AtomicBool::new(false)),
            user: String::new(),
            rest: Default::default(),
            first_error: None,
            fallback_note: None,
        }
    }

    /// Backend yang selalu gagal dijalankan (binary tidak ada).
    fn broken_backend(label: &str) -> ReviewBackend {
        ReviewBackend {
            cfg: crate::ai_assistant::ChatBackend {
                target: ChatTarget::Cli(CliAgentKind::Custom),
                backend: crate::config::AiBackend::Cli,
                provider: Default::default(),
                api_key: String::new(),
                model: String::new(),
                base_url: String::new(),
                cli: crate::agent::harness::CliAgentConfig {
                    kind: CliAgentKind::Custom,
                    bin: "/nonexistent/tabular-test-agent".into(),
                    ..Default::default()
                },
                mcp_available: false,
                notes_enabled: false,
                notes_writable: false,
            },
            label: label.into(),
            system: String::new(),
            worktree: None,
        }
    }

    fn failing_run(events: Vec<AgentEvent>) -> ReviewRun {
        let (tx, rx) = mpsc::channel();
        for e in events {
            tx.send(e).expect("send");
        }
        let mut run = run_for_test();
        run.backend_label = "A".into();
        run.rx = Some(rx);
        run.rest.push_back(broken_backend("B"));
        run
    }

    #[test]
    fn fallback_only_before_first_text() {
        let mut run = failing_run(vec![AgentEvent::Error("quota\n{json}".into())]);
        poll_review(&mut run);
        assert_eq!(
            run.fallback_note.as_deref(),
            Some("A failed (quota). Trying B…")
        );
        assert!(run.rest.is_empty() && !run.is_running());
        // rantai habis: error backend pertama, bukan error B
        assert_eq!(run.error.as_deref(), Some("quota\n{json}"));

        let mut run = failing_run(vec![
            AgentEvent::TextDelta("## Summary".into()),
            AgentEvent::Error("cut".into()),
        ]);
        poll_review(&mut run);
        assert_eq!(run.rest.len(), 1, "B tidak dicoba");
        assert_eq!(run.error.as_deref(), Some("cut"));
        assert!(run.fallback_note.is_none());
    }

    #[test]
    fn cancel_does_not_fall_back() {
        let mut run = failing_run(vec![AgentEvent::Error("killed".into())]);
        stop_run(&mut run);
        poll_review(&mut run);
        assert!(run.rest.is_empty() && run.error.is_none() && run.fallback_note.is_none());
        assert_eq!(run.status_line, "Cancelled");
    }

    #[test]
    fn worktree_review_only_for_read_only_agents() {
        assert!(reads_code_read_only(ChatTarget::Cli(
            CliAgentKind::ClaudeCode
        )));
        assert!(reads_code_read_only(ChatTarget::Cli(
            CliAgentKind::GeminiCli
        )));
        assert!(!reads_code_read_only(ChatTarget::Cli(
            CliAgentKind::Antigravity
        )));
        assert!(!reads_code_read_only(ChatTarget::Cli(CliAgentKind::Custom)));
        assert!(!reads_code_read_only(ChatTarget::Api));
    }

    #[test]
    fn stop_run_signals_the_review_thread() {
        let mut run = run_for_test();
        stop_run(&mut run);
        assert!(run.stop.load(Ordering::SeqCst));
        assert!(run.rx.is_none());
    }

    #[test]
    fn forward_events_ends_on_done_and_on_stop() {
        let (inner_tx, inner_rx) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        let stop = AtomicBool::new(false);
        inner_tx
            .send(AgentEvent::TextDelta("a".into()))
            .expect("send");
        inner_tx
            .send(AgentEvent::Done {
                text: "a".into(),
                usage: None,
            })
            .expect("send");
        // inner_tx tetap hidup: loop harus berhenti karena Done, bukan karena putus
        assert!(!forward_events(&inner_rx, &tx, &stop));
        assert_eq!(rx.try_iter().count(), 2);

        let (_keep, idle_rx) = mpsc::channel::<AgentEvent>();
        stop.store(true, Ordering::SeqCst);
        assert!(
            forward_events(&idle_rx, &tx, &stop),
            "stop asks to cancel the agent"
        );
        drop(inner_tx);
    }

    #[test]
    fn review_waits_for_files_and_checks() {
        let mut st = GitTabState::new(GitView::Graph {
            key: "k".into(),
            repo: PathBuf::from("/r"),
        });
        assert_eq!(
            review_blocked(&st),
            Some("Wait until the changed files are loaded")
        );
        st.mr_files.push(ChangedFile {
            filename: "a.rs".into(),
            old_filename: None,
            status: review::FileStatus::Modified,
            additions: 1,
            deletions: 0,
            patch: None,
        });
        st.insights_loading = true;
        assert_eq!(
            review_blocked(&st),
            Some("Wait until Tabular's checks finish")
        );
        st.insights_loading = false;
        assert_eq!(review_blocked(&st), None);
        st.insights = Some(Arc::new(ReviewInsights::default()));
        st.clear_insights();
        assert!(st.insights.is_none() && st.insights_error.is_none());
    }
    use crate::config::{ChatTarget, CliAgentKind};
    use crate::git::repos::GitSettings;
    use crate::git::review::types::Provider;

    #[test]
    fn review_target_falls_back_when_disabled() {
        let enabled = [ChatTarget::Api, ChatTarget::Cli(CliAgentKind::ClaudeCode)];
        let claude = ChatTarget::Cli(CliAgentKind::ClaudeCode);
        assert_eq!(
            pick_review_target(Some(claude), &enabled, ChatTarget::Api),
            claude
        );
        assert_eq!(
            pick_review_target(
                Some(ChatTarget::Cli(CliAgentKind::GeminiCli)),
                &enabled,
                ChatTarget::Api
            ),
            ChatTarget::Api
        );
        assert_eq!(pick_review_target(None, &enabled, claude), claude);
    }

    #[test]
    fn settings_default_review_fields() {
        let s: GitSettings = serde_json::from_str("{}").expect("parse");
        assert_eq!(s.review_target, None);
        assert!(s.review_local_checks);
        assert!(s.review_worktree);
    }

    #[test]
    fn mr_repo_key_per_provider() {
        assert_eq!(
            mr_repo_key(Provider::GitHub, "Org/App", "gitlab.example.com"),
            "github.com/org/app"
        );
        assert_eq!(
            mr_repo_key(Provider::GitLab, "Grp/Sub/App", "gitlab.example.com"),
            "gitlab.example.com/grp/sub/app"
        );
        assert_eq!(
            mr_repo_key(Provider::GitLab, "grp/app", ""),
            "gitlab.com/grp/app"
        );
    }

    #[test]
    fn only_a_single_added_repo_is_expanded() {
        let one = vec!["a".to_string()];
        let many = vec!["a".to_string(), "b".to_string()];
        assert_eq!(repos_to_expand(&one), &one[..]);
        assert!(repos_to_expand(&many).is_empty());
    }

    #[test]
    fn resolve_roots_dedupes_and_reports_non_repos() {
        let base = std::env::temp_dir().join(format!("tabular-roots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let repo1 = base.join("repo1");
        ops::init(&repo1).unwrap();
        std::fs::create_dir_all(repo1.join("sub")).unwrap();
        let plain = base.join("plain");
        std::fs::create_dir_all(&plain).unwrap();

        let (roots, errors) = resolve_roots(&[repo1.clone(), repo1.join("sub"), plain.clone()]);

        assert_eq!(roots.len(), 1);
        assert!(same_dir(&roots[0], &repo1));
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, plain);
        assert!(errors[0].1.contains("not inside a git repository"));
    }
}
