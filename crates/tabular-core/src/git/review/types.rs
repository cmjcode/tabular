//! Model data Merge Review (port `models/types.ts`).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    GitHub,
    GitLab,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::GitHub => "GitHub",
            Provider::GitLab => "GitLab",
        }
    }

    /// Prefix nomor: `#12` (GitHub) atau `!12` (GitLab).
    pub fn number_prefix(self) -> &'static str {
        match self {
            Provider::GitHub => "#",
            Provider::GitLab => "!",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MrState {
    Open,
    Merged,
    Closed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeRequest {
    pub id: u64,
    /// Nomor PR (GitHub) atau iid MR (GitLab) yang dipakai di URL API.
    pub number: u64,
    pub title: String,
    pub description: String,
    pub author: String,
    pub source_branch: String,
    pub target_branch: String,
    pub state: MrState,
    pub url: String,
    pub created_at: String,
    pub updated_at: String,
    pub provider: Provider,
    /// `owner/name`, GitLab bisa bersarang.
    pub repo_full_name: String,
    pub labels: Vec<String>,
    pub reviewers: Vec<String>,
    pub comment_count: u64,
    pub additions: u64,
    pub deletions: u64,
    pub changed_files_count: u64,
    pub is_draft: bool,
    pub gitlab_project_id: Option<u64>,
    /// SHA HEAD sumber saat daftar diambil (dipakai GitHub merge).
    pub head_sha: Option<String>,
}

impl MergeRequest {
    /// Kunci unik lintas provider.
    pub fn key(&self) -> String {
        format!(
            "{:?}:{}#{}",
            self.provider, self.repo_full_name, self.number
        )
    }

    pub fn display_number(&self) -> String {
        format!("{}{}", self.provider.number_prefix(), self.number)
    }
}

/// MR contoh untuk tes.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_mr(provider: Provider, repo: &str, number: u64) -> MergeRequest {
    let path = match provider {
        Provider::GitHub => format!("https://github.com/{repo}/pull/{number}"),
        Provider::GitLab => format!("https://gitlab.com/{repo}/-/merge_requests/{number}"),
    };
    MergeRequest {
        id: number,
        number,
        title: format!("Change {number}"),
        description: String::new(),
        author: "ann".into(),
        source_branch: "feat".into(),
        target_branch: "main".into(),
        state: MrState::Open,
        url: path,
        created_at: String::new(),
        updated_at: String::new(),
        provider,
        repo_full_name: repo.to_string(),
        labels: Vec::new(),
        reviewers: Vec::new(),
        comment_count: 0,
        additions: 0,
        deletions: 0,
        changed_files_count: 0,
        is_draft: false,
        gitlab_project_id: None,
        head_sha: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
    Copied,
}

impl FileStatus {
    pub fn letter(self) -> &'static str {
        match self {
            FileStatus::Added => "A",
            FileStatus::Modified => "M",
            FileStatus::Deleted => "D",
            FileStatus::Renamed => "R",
            FileStatus::Copied => "C",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FileStatus::Added => "added",
            FileStatus::Modified => "modified",
            FileStatus::Deleted => "deleted",
            FileStatus::Renamed => "renamed",
            FileStatus::Copied => "copied",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub filename: String,
    pub old_filename: Option<String>,
    pub status: FileStatus,
    pub additions: u64,
    pub deletions: u64,
    /// Patch unified; `None` untuk file biner atau diff terlalu besar.
    pub patch: Option<String>,
}

/// Rekomendasi akhir review AI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recommendation {
    Approve,
    ApproveWithSuggestions,
    RequestChanges,
}

impl Recommendation {
    pub fn label(self) -> &'static str {
        match self {
            Recommendation::Approve => "APPROVE",
            Recommendation::ApproveWithSuggestions => "APPROVE WITH SUGGESTIONS",
            Recommendation::RequestChanges => "REQUEST CHANGES",
        }
    }
}

/// Cara merge di server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MergeMethod {
    #[default]
    Merge,
    Squash,
    Rebase,
}

impl MergeMethod {
    pub const ALL: [MergeMethod; 3] =
        [MergeMethod::Merge, MergeMethod::Squash, MergeMethod::Rebase];

    pub fn label(self) -> &'static str {
        match self {
            MergeMethod::Merge => "Merge commit",
            MergeMethod::Squash => "Squash and merge",
            MergeMethod::Rebase => "Rebase and merge",
        }
    }
}

/// Keputusan review yang dikirim ke provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Approve,
    RequestChanges,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Approve => "Approve",
            Verdict::RequestChanges => "Request changes",
        }
    }
}

/// Permintaan membuat pull request (GitHub) atau merge request (GitLab).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRequest {
    pub title: String,
    pub body: String,
    pub source_branch: String,
    pub target_branch: String,
    pub draft: bool,
}

/// Sisi diff tempat komentar baris ditaruh: kiri = baris lama, kanan = baris baru.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSide {
    Left,
    Right,
}

/// Posisi komentar baris di diff sebuah file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineAnchor {
    pub path: String,
    pub old_path: Option<String>,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub side: DiffSide,
}

/// Komentar pada baris diff (GitHub review comment, catatan diskusi GitLab).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: String,
    /// Id diskusi GitLab; `None` di GitHub.
    pub thread_id: Option<String>,
    pub path: String,
    pub old_line: Option<u32>,
    pub new_line: Option<u32>,
    pub author: String,
    pub body: String,
    pub created_at: String,
    /// Id komentar induk (balasan GitHub).
    pub reply_to: Option<String>,
    /// Baris komentar sudah tidak ada di head terbaru.
    pub outdated: bool,
}

/// Status satu check CI. Urutan enum = prioritas ringkasan (gagal lebih dulu).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CiState {
    Failure,
    Cancelled,
    Running,
    Pending,
    Success,
    Skipped,
    Unknown,
}

impl CiState {
    pub fn label(self) -> &'static str {
        match self {
            CiState::Failure => "failing",
            CiState::Cancelled => "cancelled",
            CiState::Running => "running",
            CiState::Pending => "pending",
            CiState::Success => "passed",
            CiState::Skipped => "skipped",
            CiState::Unknown => "unknown",
        }
    }

    /// Masih berjalan atau menunggu: layak di-refresh otomatis.
    pub fn is_active(self) -> bool {
        matches!(self, CiState::Running | CiState::Pending)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiCheck {
    pub name: String,
    pub state: CiState,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CiStatus {
    pub checks: Vec<CiCheck>,
    /// Halaman pipeline/checks di provider.
    pub url: Option<String>,
}

impl CiStatus {
    /// Status terburuk dari semua check; `Unknown` bila tidak ada check.
    pub fn summary(&self) -> CiState {
        self.checks
            .iter()
            .map(|c| c.state)
            .min()
            .unwrap_or(CiState::Unknown)
    }

    /// Mis. "1 failing, 1 running, 1 passed" (urut prioritas, hanya yang ada).
    pub fn label(&self) -> String {
        if self.checks.is_empty() {
            return "No checks".to_string();
        }
        let mut counts: std::collections::BTreeMap<CiState, usize> = Default::default();
        for c in &self.checks {
            *counts.entry(c.state).or_default() += 1;
        }
        counts
            .iter()
            .map(|(s, n)| format!("{n} {}", s.label()))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// SHA yang dibutuhkan GitLab untuk posisi komentar di diff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRefs {
    pub base_sha: String,
    pub start_sha: String,
    pub head_sha: String,
}

/// Data tambahan tab MR: komentar baris, CI, dan referensi diff/head.
#[derive(Debug, Clone, Default)]
pub struct MrExtras {
    pub comments: Vec<ReviewComment>,
    pub ci: Option<CiStatus>,
    pub diff_refs: Option<DiffRefs>,
    pub head_sha: Option<String>,
}

/// Anchor untuk baris diff; None untuk header hunk.
pub fn comment_anchor(
    row: &crate::git::diff::DiffRow,
    side: DiffSide,
    path: &str,
    old_path: Option<&str>,
) -> Option<LineAnchor> {
    use crate::git::diff::RowKind;
    let base = |old_line, new_line, side| LineAnchor {
        path: path.to_string(),
        old_path: old_path.map(str::to_string),
        old_line,
        new_line,
        side,
    };
    match row.kind {
        RowKind::Hunk => None,
        RowKind::Context => Some(base(row.left_num, row.right_num, DiffSide::Right)),
        RowKind::Change => match side {
            DiffSide::Left if row.left.is_some() => Some(base(row.left_num, None, DiffSide::Left)),
            DiffSide::Right if row.right.is_some() => {
                Some(base(None, row.right_num, DiffSide::Right))
            }
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PATCH: &str = "@@ -1,3 +1,3 @@\n keep\n-old\n+new\n tail\n";

    #[test]
    fn comment_anchor_per_row_kind() {
        let rows = crate::git::diff::parse_patch(PATCH);
        let hunk = rows
            .iter()
            .find(|r| r.kind == crate::git::diff::RowKind::Hunk)
            .expect("hunk row");
        assert!(comment_anchor(hunk, DiffSide::Right, "a.rs", None).is_none());

        let ctx = rows
            .iter()
            .find(|r| r.kind == crate::git::diff::RowKind::Context)
            .expect("context row");
        let a = comment_anchor(ctx, DiffSide::Left, "a.rs", None).expect("context anchor");
        assert_eq!(
            (a.old_line, a.new_line, a.side),
            (Some(1), Some(1), DiffSide::Right)
        );

        let change = rows
            .iter()
            .find(|r| r.kind == crate::git::diff::RowKind::Change)
            .expect("change row");
        let left = comment_anchor(change, DiffSide::Left, "a.rs", Some("b.rs")).expect("left");
        assert_eq!(
            (left.old_line, left.new_line, left.side),
            (Some(2), None, DiffSide::Left)
        );
        assert_eq!(left.old_path.as_deref(), Some("b.rs"));
        let right = comment_anchor(change, DiffSide::Right, "a.rs", None).expect("right");
        assert_eq!(
            (right.old_line, right.new_line, right.side),
            (None, Some(2), DiffSide::Right)
        );
    }

    #[test]
    fn ci_summary_prefers_failure() {
        let check = |state| CiCheck {
            name: "job".into(),
            state,
            url: None,
        };
        let ci = CiStatus {
            checks: vec![
                check(CiState::Success),
                check(CiState::Failure),
                check(CiState::Running),
            ],
            url: None,
        };
        assert_eq!(ci.summary(), CiState::Failure);
        assert_eq!(ci.label(), "1 failing, 1 running, 1 passed");
        assert_eq!(CiStatus::default().summary(), CiState::Unknown);
    }
}
