//! Aksi massal di daftar Review: pilihan baris, konfirmasi, dan job yang
//! merge atau menutup MR satu per satu. Logika murninya di
//! [`crate::git::review::bulk`].

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use eframe::egui;

use super::git_jobs::{self, GitView, SidebarConfirm};
use crate::git::review::bulk::{self, BulkEvent, BulkKind, BulkOutcome};
use crate::git::review::{self, MergeMethod, MergeRequest, MrState};
use crate::window_egui::{Tabular, style};

/// Event yang diterapkan per frame, supaya UI tidak tersendat.
const MAX_EVENTS: usize = 64;
/// Baris MR di dialog konfirmasi sebelum diringkas.
const MAX_CONFIRM_LINES: usize = 12;

/// Pilihan di daftar Review dan aksi massal yang berjalan.
#[derive(Default)]
pub struct BulkState {
    /// Daftar pemilik pilihan: kunci repository, atau [`MINE`]. Pilihan di
    /// satu daftar tidak pernah tercampur dengan daftar lain.
    pub scope: String,
    pub selected: Vec<MergeRequest>,
    /// Titik awal shift-klik (kunci MR).
    pub anchor: Option<String>,
    pub run: Option<BulkRun>,
}

/// `BulkState::scope` untuk daftar "Assigned to me".
pub const MINE: &str = "*mine";

pub struct BulkRun {
    pub kind: BulkKind,
    pub total: usize,
    pub index: usize,
    /// Judul MR yang sedang diproses.
    pub current: String,
    rx: mpsc::Receiver<BulkEvent>,
    cancel: Arc<AtomicBool>,
}

impl BulkState {
    /// MR terpilih di daftar `scope`.
    pub fn is_selected(&self, scope: &str, key: &str) -> bool {
        self.scope == scope && self.selected.iter().any(|m| m.key() == key)
    }

    /// Buang pilihan yang tidak lagi tampil di daftar `scope` (sudah di-merge,
    /// tersaring, atau hilang setelah refresh) dan segarkan datanya.
    pub fn prune(&mut self, scope: &str, visible: &[MergeRequest]) {
        if self.scope == scope && !self.selected.is_empty() {
            let keys: BTreeSet<String> = self.selected.iter().map(MergeRequest::key).collect();
            self.selected = pick(visible, &keys);
        }
    }

    /// Terapkan klik pada baris `clicked`. `shown` = MR yang tampil, berurutan.
    pub fn click(
        &mut self,
        scope: &str,
        shown: &[MergeRequest],
        clicked: &str,
        modifiers: egui::Modifiers,
    ) {
        if self.scope != scope {
            self.scope = scope.to_string();
            self.selected.clear();
            self.anchor = None;
        }
        let order: Vec<String> = shown.iter().map(MergeRequest::key).collect();
        let mut sel = self.selected.iter().map(MergeRequest::key).collect();
        apply_mr_click(&mut sel, &mut self.anchor, &order, clicked, modifiers);
        self.selected = pick(shown, &sel);
    }

    /// Sasaran menu konteks baris `clicked` di daftar `scope`.
    pub fn targets(&self, scope: &str, clicked: &MergeRequest) -> Vec<MergeRequest> {
        let key = clicked.key();
        if self.scope != scope {
            return vec![clicked.clone()];
        }
        let sel: Vec<String> = self.selected.iter().map(MergeRequest::key).collect();
        if bulk::resolve_selection(Some(&key), &sel).len() == 1 {
            return vec![clicked.clone()];
        }
        self.selected.clone()
    }
}

fn pick(list: &[MergeRequest], keys: &BTreeSet<String>) -> Vec<MergeRequest> {
    list.iter()
        .filter(|m| keys.contains(&m.key()))
        .cloned()
        .collect()
}

/// Klik biasa = pilih satu; Cmd/Ctrl = tambah atau lepas; Shift = rentang dari
/// `anchor` menurut urutan tampil.
pub(crate) fn apply_mr_click(
    sel: &mut BTreeSet<String>,
    anchor: &mut Option<String>,
    order: &[String],
    clicked: &str,
    modifiers: egui::Modifiers,
) {
    if modifiers.shift {
        let pos = |k: &str| order.iter().position(|o| o == k);
        if let Some((a, b)) = anchor.as_deref().and_then(pos).zip(pos(clicked)) {
            *sel = order[a.min(b)..=a.max(b)].iter().cloned().collect();
            return;
        }
    }
    if modifiers.command {
        if !sel.remove(clicked) {
            sel.insert(clicked.to_string());
        }
    } else {
        *sel = BTreeSet::from([clicked.to_string()]);
    }
    *anchor = Some(clicked.to_string());
}

/// Minta konfirmasi untuk `kind` pada `mrs`; hanya MR yang masih terbuka.
pub fn ask(t: &mut Tabular, kind: BulkKind, mrs: Vec<MergeRequest>) {
    if t.git.bulk.run.is_some() {
        t.toasts
            .warning("Another merge or close is still running. Wait for it to finish.");
        return;
    }
    let open: Vec<MergeRequest> = bulk::unique_mrs(&[mrs])
        .into_iter()
        .filter(|m| m.state == MrState::Open)
        .collect();
    if open.is_empty() {
        t.toasts.info("No merge requests selected.");
        return;
    }
    t.git.confirm = Some((String::new(), SidebarConfirm::BulkMr { kind, mrs: open }));
}

/// Perintah menu dan palette: sasaran = pilihan saat ini.
pub fn ask_selected(t: &mut Tabular, kind: BulkKind) {
    let mrs = t.git.bulk.selected.clone();
    ask(t, kind, mrs);
}

/// Judul dan isi dialog konfirmasi.
pub fn confirm_text(kind: BulkKind, mrs: &[MergeRequest]) -> (String, String) {
    (
        bulk::confirm_question(kind, mrs),
        bulk::confirm_lines(mrs, MAX_CONFIRM_LINES).join("\n"),
    )
}

/// Jalankan aksi setelah dikonfirmasi.
pub fn start(t: &mut Tabular, kind: BulkKind, mrs: Vec<MergeRequest>) {
    if t.git.bulk.run.is_some() || mrs.is_empty() {
        return;
    }
    let access = t.git.provider_access();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    t.git.bulk.run = Some(BulkRun {
        kind,
        total: mrs.len(),
        index: 0,
        current: mrs[0].title.clone(),
        rx,
        cancel: cancel.clone(),
    });
    log::info!("[GIT] bulk {kind:?} of {} merge request(s)", mrs.len());
    std::thread::spawn(move || {
        let out = bulk::run_bulk(
            &mrs,
            kind,
            &cancel,
            |mr, kind| match kind {
                // Selalu merge commit tanpa pesan khusus, seperti ekstensi.
                BulkKind::Merge => review::merge(&access, mr, MergeMethod::Merge, ""),
                BulkKind::Close => review::close(&access, mr),
            },
            |index, mr| {
                let _ = tx.send(BulkEvent::Started {
                    index,
                    title: mr.title.clone(),
                });
            },
        );
        let _ = tx.send(BulkEvent::Done(out));
    });
}

/// Terapkan event aksi massal; dipanggil sekali per frame.
pub(crate) fn poll(t: &mut Tabular) {
    let Some(run) = &mut t.git.bulk.run else {
        return;
    };
    let kind = run.kind;
    let mut done = None;
    for _ in 0..MAX_EVENTS {
        match run.rx.try_recv() {
            Ok(BulkEvent::Started { index, title }) => {
                run.index = index;
                run.current = title;
            }
            Ok(BulkEvent::Done(out)) => {
                done = Some(Ok(out));
                break;
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                done = Some(Err(()));
                break;
            }
        }
    }
    let Some(done) = done else {
        return;
    };
    t.git.bulk.run = None;
    match done {
        Ok(out) => finish(t, kind, &out),
        // Thread berhenti karena panic: sebagian MR mungkin sudah diproses.
        Err(()) => t.toasts.error(
            "The bulk action stopped unexpectedly. Check the list to see which requests were processed.",
        ),
    }
    git_jobs::reload_mr_lists(t);
}

fn finish(t: &mut Tabular, kind: BulkKind, out: &BulkOutcome) {
    for (title, e) in &out.failures {
        log::warn!("[GIT] bulk {kind:?} failed for \"{title}\": {e}");
    }
    let state = match kind {
        BulkKind::Merge => MrState::Merged,
        BulkKind::Close => MrState::Closed,
    };
    for st in t.query_tabs.iter_mut().filter_map(|q| q.git_state.as_mut()) {
        if let GitView::MergeRequest { mr } = &mut st.view {
            mark_done(mr, state, out);
        }
    }
    match bulk::summary(kind, out) {
        Ok(m) => t.toasts.success(m),
        Err(m) => t.toasts.error(m),
    }
}

/// Samakan state MR di tab terbuka dengan hasil aksi massal.
fn mark_done(mr: &mut MergeRequest, state: MrState, out: &BulkOutcome) {
    if out.succeeded.contains(&mr.key()) {
        mr.state = state;
    }
}

/// Baris progres di atas daftar selama aksi massal berjalan.
pub(crate) fn progress_row(t: &Tabular, ui: &mut egui::Ui) {
    let Some(run) = &t.git.bulk.run else {
        return;
    };
    let cancelling = run.cancel.load(Ordering::SeqCst);
    ui.horizontal(|ui| {
        ui.spinner();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(!cancelling, egui::Button::new("Cancel").small())
                .on_hover_text("Finishes the current request, then stops")
                .clicked()
            {
                run.cancel.store(true, Ordering::SeqCst);
            }
            let text = if cancelling {
                "Stopping after the current request…".to_string()
            } else {
                format!(
                    "{} {}/{}: {}",
                    run.kind.progress_label(),
                    run.index + 1,
                    run.total,
                    run.current
                )
            };
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(text).size(style::tokens::TEXT_CAPTION))
                        .truncate(),
                );
            });
        });
    });
}

/// Item menu Merge/Close untuk `targets`. Mengembalikan aksi yang dipilih.
pub(crate) fn menu_items(
    ui: &mut egui::Ui,
    targets: usize,
    idle: bool,
    what: &str,
) -> Option<BulkKind> {
    let mut chosen = None;
    for kind in [BulkKind::Merge, BulkKind::Close] {
        let label = match targets {
            _ if !what.is_empty() => format!("{} {what}…", kind.confirm_verb()),
            0 | 1 => format!("{}…", kind.confirm_verb()),
            n => format!("{} {n} Merge Requests…", kind.confirm_verb()),
        };
        if ui
            .add_enabled(idle && targets > 0, egui::Button::new(label))
            .clicked()
        {
            chosen = Some(kind);
            ui.close();
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::review::types::{Provider, sample_mr};

    const PLAIN: egui::Modifiers = egui::Modifiers::NONE;
    const SHIFT: egui::Modifiers = egui::Modifiers::SHIFT;
    const CMD: egui::Modifiers = egui::Modifiers::COMMAND;

    fn list(n: u64) -> Vec<MergeRequest> {
        (1..=n)
            .map(|i| sample_mr(Provider::GitHub, "o/r", i))
            .collect()
    }

    fn numbers(b: &BulkState) -> Vec<u64> {
        b.selected.iter().map(|m| m.number).collect()
    }

    #[test]
    fn mr_click_plain_selects_one() {
        let l = list(3);
        let mut b = BulkState::default();
        b.click("r", &l, &l[0].key(), PLAIN);
        b.click("r", &l, &l[2].key(), PLAIN);
        assert_eq!(numbers(&b), vec![3]);
    }

    #[test]
    fn mr_click_toggle() {
        let l = list(3);
        let mut b = BulkState::default();
        b.click("r", &l, &l[0].key(), CMD);
        b.click("r", &l, &l[2].key(), CMD);
        assert_eq!(numbers(&b), vec![1, 3]);
        b.click("r", &l, &l[0].key(), CMD);
        assert_eq!(numbers(&b), vec![3]);
    }

    #[test]
    fn mr_click_range_follows_display_order() {
        let mut l = list(4);
        l.swap(1, 3); // urutan tampil 1, 4, 3, 2
        let mut b = BulkState::default();
        b.click("r", &l, &l[2].key(), PLAIN);
        b.click("r", &l, &l[1].key(), SHIFT);
        assert_eq!(numbers(&b), vec![4, 3]);
        // Anchor tetap: rentang berikutnya dihitung dari titik yang sama.
        b.click("r", &l, &l[3].key(), SHIFT);
        assert_eq!(numbers(&b), vec![3, 2]);
    }

    #[test]
    fn selection_pruned_after_reload() {
        let l = list(3);
        let mut b = BulkState::default();
        b.click("r", &l, &l[0].key(), PLAIN);
        b.click("r", &l, &l[1].key(), CMD);
        b.prune("other", &[]);
        assert_eq!(numbers(&b), vec![1, 2]);
        b.prune("r", &l[1..]);
        assert_eq!(numbers(&b), vec![2]);
    }

    #[test]
    fn selection_belongs_to_one_list() {
        let l = list(2);
        let mut b = BulkState::default();
        b.click("r", &l, &l[0].key(), PLAIN);
        b.click(MINE, &l, &l[1].key(), CMD);
        assert_eq!(numbers(&b), vec![2]);
        assert!(!b.is_selected("r", &l[1].key()));
    }

    #[test]
    fn context_menu_targets() {
        let l = list(3);
        let mut b = BulkState::default();
        b.click("r", &l, &l[0].key(), PLAIN);
        b.click("r", &l, &l[1].key(), CMD);
        assert_eq!(b.targets("r", &l[1]).len(), 2);
        assert_eq!(b.targets("r", &l[2]), vec![l[2].clone()]);
        assert_eq!(b.targets(MINE, &l[1]), vec![l[1].clone()]);
    }

    #[test]
    fn bulk_done_updates_open_tab_state() {
        let l = list(2);
        let out = BulkOutcome {
            total: 2,
            succeeded: vec![l[0].key()],
            ..Default::default()
        };
        let (mut a, mut b) = (l[0].clone(), l[1].clone());
        mark_done(&mut a, MrState::Merged, &out);
        mark_done(&mut b, MrState::Merged, &out);
        assert_eq!((a.state, b.state), (MrState::Merged, MrState::Open));
    }
}
