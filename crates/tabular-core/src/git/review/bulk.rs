//! Aksi massal Merge Review: menentukan MR sasaran dari pilihan di daftar,
//! lalu merge atau tutup satu per satu (port `utils/selection.ts` dan
//! `runBulkAction` dari ekstensi GitMerge Review).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use super::types::MergeRequest;
use crate::git::GitError;

/// Alasan MR draft dilewati pada Merge massal (tanpa memanggil provider).
pub const DRAFT_NOT_MERGED: &str = "Draft requests cannot be merged";

/// Elemen yang dikenai perintah menu:
/// - `clicked` termasuk dalam `selection` → seluruh `selection`
/// - `clicked` di luar `selection` → hanya `clicked`
/// - tanpa `clicked` (menu header, palette) → seluruh `selection`
pub fn resolve_selection(clicked: Option<&str>, selection: &[String]) -> Vec<String> {
    match clicked {
        Some(c) if !selection.iter().any(|s| s == c) => vec![c.to_string()],
        _ => selection.to_vec(),
    }
}

/// Gabungkan kelompok MR dan buang duplikat menurut [`MergeRequest::key`];
/// kemunculan pertama menang.
pub fn unique_mrs(groups: &[Vec<MergeRequest>]) -> Vec<MergeRequest> {
    let mut seen = HashSet::new();
    groups
        .iter()
        .flatten()
        .filter(|mr| seen.insert(mr.key()))
        .cloned()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BulkKind {
    Merge,
    Close,
}

impl BulkKind {
    /// Kata kerja di dialog konfirmasi dan tombolnya.
    pub fn confirm_verb(self) -> &'static str {
        match self {
            BulkKind::Merge => "Merge",
            BulkKind::Close => "Close/Reject",
        }
    }

    pub fn progress_label(self) -> &'static str {
        match self {
            BulkKind::Merge => "Merging",
            BulkKind::Close => "Closing",
        }
    }

    pub fn past_label(self) -> &'static str {
        match self {
            BulkKind::Merge => "Merged",
            BulkKind::Close => "Closed",
        }
    }
}

/// Kejadian selama aksi massal, dikirim ke UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkEvent {
    /// Mulai mengerjakan MR ke-`index` (dari 0).
    Started {
        index: usize,
        title: String,
    },
    Done(BulkOutcome),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkOutcome {
    pub total: usize,
    /// Kunci MR yang berhasil.
    pub succeeded: Vec<String>,
    /// (judul, pesan error).
    pub failures: Vec<(String, String)>,
    pub cancelled: bool,
}

/// Jalankan aksi berurutan. `cancel` dicek sebelum tiap MR; MR yang sedang
/// diproses tidak dipotong. Kegagalan satu MR tidak menghentikan yang lain.
/// `act` disuntikkan supaya bisa diuji tanpa jaringan.
pub fn run_bulk(
    mrs: &[MergeRequest],
    kind: BulkKind,
    cancel: &AtomicBool,
    mut act: impl FnMut(&MergeRequest, BulkKind) -> Result<(), GitError>,
    mut on_start: impl FnMut(usize, &MergeRequest),
) -> BulkOutcome {
    let mut out = BulkOutcome {
        total: mrs.len(),
        ..Default::default()
    };
    for (index, mr) in mrs.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            out.cancelled = true;
            break;
        }
        on_start(index, mr);
        let res = if kind == BulkKind::Merge && mr.is_draft {
            Err(DRAFT_NOT_MERGED.to_string())
        } else {
            act(mr, kind).map_err(|e| e.to_string())
        };
        match res {
            Ok(()) => out.succeeded.push(mr.key()),
            Err(e) => out.failures.push((mr.title.clone(), e)),
        }
    }
    out
}

/// Judul pertanyaan konfirmasi.
pub fn confirm_question(kind: BulkKind, mrs: &[MergeRequest]) -> String {
    match mrs {
        [one] => format!("{} \"{}\"?", kind.confirm_verb(), one.title),
        many => format!("{} {} merge requests?", kind.confirm_verb(), many.len()),
    }
}

/// Satu baris per MR: `owner/repo !12 - judul`, paling banyak `max` baris lalu
/// `… and N more`.
pub fn confirm_lines(mrs: &[MergeRequest], max: usize) -> Vec<String> {
    let mut lines: Vec<String> = mrs
        .iter()
        .take(max)
        .map(|mr| {
            format!(
                "{} {} - {}",
                mr.repo_full_name,
                mr.display_number(),
                mr.title
            )
        })
        .collect();
    if mrs.len() > max {
        lines.push(format!("… and {} more", mrs.len() - max));
    }
    lines
}

/// Ringkasan untuk toast; `Err` bila ada kegagalan.
pub fn summary(kind: BulkKind, out: &BulkOutcome) -> Result<String, String> {
    let head = format!(
        "{} {}/{}",
        kind.past_label(),
        out.succeeded.len(),
        out.total
    );
    if out.failures.is_empty() {
        let tail = if out.cancelled { " (cancelled)" } else { "" };
        return Ok(format!("{head} merge requests{tail}."));
    }
    let detail = out
        .failures
        .iter()
        .map(|(title, e)| format!("{title}: {e}"))
        .collect::<Vec<_>>()
        .join("; ");
    Err(format!("{head} - {} failed. {detail}", out.failures.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::types::{Provider, sample_mr};

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    fn fail() -> GitError {
        GitError::Parse("boom".into())
    }

    #[test]
    fn resolve_uses_selection_when_clicked_inside() {
        assert_eq!(
            resolve_selection(Some("b"), &s(&["a", "b", "c"])),
            s(&["a", "b", "c"])
        );
    }

    #[test]
    fn resolve_uses_clicked_when_outside() {
        assert_eq!(resolve_selection(Some("z"), &s(&["a", "b"])), s(&["z"]));
    }

    #[test]
    fn resolve_uses_selection_without_click() {
        assert_eq!(resolve_selection(None, &s(&["a", "b"])), s(&["a", "b"]));
        assert!(resolve_selection(None, &[]).is_empty());
    }

    #[test]
    fn unique_keeps_first() {
        let a = sample_mr(Provider::GitHub, "o/r", 1);
        let b = sample_mr(Provider::GitHub, "o/r", 2);
        let c = sample_mr(Provider::GitLab, "o/r", 1);
        let mut dup = a.clone();
        dup.title = "later copy".into();
        let got = unique_mrs(&[
            vec![a.clone(), b.clone()],
            vec![b.clone(), c.clone()],
            vec![dup],
        ]);
        assert_eq!(got, vec![a, b, c]);
    }

    #[test]
    fn bulk_continues_after_failure() {
        let mrs: Vec<_> = (1..=3)
            .map(|n| sample_mr(Provider::GitHub, "o/r", n))
            .collect();
        let mut started = Vec::new();
        let out = run_bulk(
            &mrs,
            BulkKind::Merge,
            &AtomicBool::new(false),
            |mr, _| if mr.number == 2 { Err(fail()) } else { Ok(()) },
            |i, _| started.push(i),
        );
        assert_eq!(started, vec![0, 1, 2]);
        assert_eq!(out.succeeded, vec![mrs[0].key(), mrs[2].key()]);
        assert_eq!(out.failures.len(), 1);
        assert!(!out.cancelled);
    }

    #[test]
    fn bulk_stops_between_items_on_cancel() {
        let mrs: Vec<_> = (1..=3)
            .map(|n| sample_mr(Provider::GitHub, "o/r", n))
            .collect();
        let cancel = AtomicBool::new(false);
        let out = run_bulk(
            &mrs,
            BulkKind::Close,
            &cancel,
            |_, _| {
                cancel.store(true, Ordering::SeqCst);
                Ok(())
            },
            |_, _| {},
        );
        assert_eq!(out.succeeded.len(), 1);
        assert!(out.cancelled);
    }

    #[test]
    fn bulk_skips_draft_on_merge_but_closes_it() {
        let mut mr = sample_mr(Provider::GitLab, "o/r", 1);
        mr.is_draft = true;
        let mut calls = 0;
        let mut run = |kind| {
            run_bulk(
                std::slice::from_ref(&mr),
                kind,
                &AtomicBool::new(false),
                |_, _| {
                    calls += 1;
                    Ok(())
                },
                |_, _| {},
            )
        };
        let merged = run(BulkKind::Merge);
        assert_eq!(merged.failures[0].1, DRAFT_NOT_MERGED);
        let closed = run(BulkKind::Close);
        assert_eq!(closed.succeeded.len(), 1);
        assert_eq!(calls, 1);
    }

    #[test]
    fn summaries() {
        let mut out = BulkOutcome {
            total: 3,
            succeeded: s(&["a", "b", "c"]),
            ..Default::default()
        };
        assert_eq!(
            summary(BulkKind::Merge, &out),
            Ok("Merged 3/3 merge requests.".into())
        );
        out.succeeded.pop();
        out.failures.push(("Fix x".into(), "conflict".into()));
        assert_eq!(
            summary(BulkKind::Close, &out),
            Err("Closed 2/3 - 1 failed. Fix x: conflict".into())
        );
    }

    #[test]
    fn confirm_text_per_provider_and_limit() {
        let gh = sample_mr(Provider::GitHub, "o/r", 1);
        let gl = sample_mr(Provider::GitLab, "g/s/r", 2);
        assert_eq!(
            confirm_question(BulkKind::Merge, std::slice::from_ref(&gh)),
            format!("Merge \"{}\"?", gh.title)
        );
        let both = [gh, gl];
        assert_eq!(
            confirm_question(BulkKind::Close, &both),
            "Close/Reject 2 merge requests?"
        );
        let lines = confirm_lines(&both, 12);
        assert!(lines[0].starts_with("o/r #1 - "));
        assert!(lines[1].starts_with("g/s/r !2 - "));
        assert_eq!(confirm_lines(&both, 1)[1], "… and 1 more");
    }
}
