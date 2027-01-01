//! Split view: dua tab berdampingan. Panel utama selalu `active_tab_index`
//! (editor SQL dan grid global tetap terikat ke sana); panel kanan memegang
//! satu tab "pane-capable" lewat **id**, bukan index.

use eframe::egui;

use crate::ui_models::QueryTab;
use crate::window_egui::Tabular;
use crate::window_egui::style;

/// Panel yang sedang fokus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitPane {
    Primary,
    Secondary,
}

/// Keadaan split: tab panel kanan (id), fokus, dan rasio lebar panel utama.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SplitView {
    pub secondary_tab_id: usize,
    pub focus: SplitPane,
    pub ratio: f32,
}

pub(crate) const DEFAULT_RATIO: f32 = 0.5;

/// Batasi rasio ke 0.25..=0.75; NaN/inf jadi rasio bawaan.
pub(crate) fn clamp_ratio(r: f32) -> f32 {
    if r.is_finite() {
        r.clamp(0.25, 0.75)
    } else {
        DEFAULT_RATIO
    }
}

/// Tab yang seluruh state-nya ada di `QueryTab`, jadi aman dirender di panel kanan.
pub(crate) fn pane_capable(tab: &QueryTab) -> bool {
    // Tab browse tabel/Redis/DBA/User manager memakai state global atau
    // aksinya diproses terhadap tab aktif, jadi tidak boleh di panel kanan.
    if tab.is_table_browse_mode
        || tab.redis_browser_state.is_some()
        || tab.dba_monitor_state.is_some()
        || tab.user_manager_state.is_some()
    {
        return false;
    }
    if let Some(fv) = &tab.file_viewer_state {
        // File tabel menulis ke grid global (apply_table_to_grid).
        return fv.kind != crate::file_viewer::FileKind::Table;
    }
    tab.http_client_state.is_some()
        || tab.diagram_state.is_some()
        || tab.git_state.is_some()
        || tab.compare_state.is_some()
        || tab.schema_compare_state.is_some()
        || tab.integration_test_state.is_some()
        || tab.security_audit_state.is_some()
        || tab.migrations_state.is_some()
        || tab.mock_server_state.is_some()
}

/// Index tab panel kanan, atau None bila id hilang, sama dengan tab aktif, atau bukan pane-capable.
pub(crate) fn resolve_secondary(
    tabs: &[QueryTab],
    active: usize,
    split: &SplitView,
) -> Option<usize> {
    let idx = tabs.iter().position(|q| q.id == split.secondary_tab_id)?;
    (idx != active && pane_capable(&tabs[idx])).then_some(idx)
}

/// Hasil pemilihan target "Split Right".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SplitPick {
    pub secondary_id: usize,
    pub switch_primary_to: Option<usize>,
}

pub(crate) fn pick_split_target(
    tabs: &[QueryTab],
    active: usize,
    previous_tab_id: Option<usize>,
) -> Result<SplitPick, &'static str> {
    let prev_idx = previous_tab_id
        .and_then(|id| tabs.iter().position(|q| q.id == id))
        .filter(|&i| i != active);
    let active_tab = tabs.get(active);
    // 1. Tab aktif pane-capable dan ada tab sebelumnya: tab aktif pindah ke kanan.
    if let (Some(a), Some(p)) = (active_tab, prev_idx)
        && pane_capable(a)
    {
        return Ok(SplitPick {
            secondary_id: a.id,
            switch_primary_to: Some(p),
        });
    }
    // 2. Tab sebelumnya pane-capable.
    if let Some(p) = prev_idx
        && pane_capable(&tabs[p])
    {
        return Ok(SplitPick {
            secondary_id: tabs[p].id,
            switch_primary_to: None,
        });
    }
    // 3. Tab pane-capable pertama selain tab aktif.
    tabs.iter()
        .enumerate()
        .find(|(i, q)| *i != active && pane_capable(q))
        .map(|(_, q)| SplitPick {
            secondary_id: q.id,
            switch_primary_to: None,
        })
        .ok_or(
            "Open an HTTP request, diagram, Git, test, audit or file tab to show beside this one",
        )
}

/// Index tab yang menerima perintah tab (tutup, simpan, kirim): tab panel
/// kanan bila fokus di sana dan masih valid, selain itu tab aktif.
pub(crate) fn focused_tab_index(t: &Tabular) -> usize {
    match &t.split {
        Some(s) if s.focus == SplitPane::Secondary => {
            resolve_secondary(&t.query_tabs, t.active_tab_index, s).unwrap_or(t.active_tab_index)
        }
        _ => t.active_tab_index,
    }
}

/// Tab dengan id ini sedang tampil (panel utama, panel kanan, atau jendela sendiri).
pub(crate) fn is_tab_visible(t: &Tabular, tab_id: usize) -> bool {
    if super::tab_windows::is_detached(t, tab_id) {
        return true;
    }
    if t.query_tabs
        .get(t.active_tab_index)
        .is_some_and(|q| q.id == tab_id)
    {
        return true;
    }
    t.split.as_ref().is_some_and(|s| {
        s.secondary_tab_id == tab_id
            && resolve_secondary(&t.query_tabs, t.active_tab_index, s).is_some()
    })
}

/// Dipanggil paling awal di `switch_to_tab`: tab panel kanan tidak boleh
/// menjadi tab aktif sambil tetap di panel kanan. Bila target adalah tab panel
/// kanan, panel ditukar (tab aktif pane-capable) atau split diakhiri.
pub(crate) fn before_switch(t: &mut Tabular, target_idx: usize) {
    let Some(split) = t.split.as_ref() else {
        return;
    };
    let is_secondary = t
        .query_tabs
        .get(target_idx)
        .is_some_and(|q| q.id == split.secondary_tab_id);
    if !is_secondary || target_idx == t.active_tab_index {
        return;
    }
    match t.query_tabs.get(t.active_tab_index) {
        Some(active) if pane_capable(active) => {
            let active_id = active.id;
            if let Some(s) = t.split.as_mut() {
                s.secondary_tab_id = active_id;
                s.focus = SplitPane::Primary;
            }
        }
        _ => t.split = None,
    }
}

/// Index tab panel kanan yang valid saat ini (untuk dilewati `cycle_tab`).
pub(crate) fn secondary_index(t: &Tabular) -> Option<usize> {
    t.split
        .as_ref()
        .and_then(|s| resolve_secondary(&t.query_tabs, t.active_tab_index, s))
}

/// Tab diagram yang dialognya (ditandai `flag`) harus tampil: tab panel yang
/// fokus dulu, lalu tab lain yang terlihat.
pub(crate) fn dialog_tab(
    t: &Tabular,
    flag: impl Fn(&crate::models::structs::DiagramState) -> bool,
) -> Option<usize> {
    let focused = focused_tab_index(t);
    let mut order = vec![focused, t.active_tab_index];
    if let Some(i) = secondary_index(t) {
        order.push(i);
    }
    order.into_iter().find(|&i| {
        t.query_tabs
            .get(i)
            .and_then(|q| q.diagram_state.as_ref())
            .is_some_and(&flag)
    })
}

/// Buang split yang tidak valid lagi; rasio dijaga dalam batas.
pub(crate) fn prune(t: &mut Tabular) {
    let valid = t
        .split
        .as_ref()
        .is_some_and(|s| resolve_secondary(&t.query_tabs, t.active_tab_index, s).is_some());
    if !valid {
        t.split = None;
    } else if let Some(s) = t.split.as_mut() {
        s.ratio = clamp_ratio(s.ratio);
    }
}

/// Pisahkan event keyboard (Key, Text, Copy, Cut, Paste) dari event lain;
/// urutan dipertahankan. Kembali: (ditahan, diteruskan).
pub(crate) fn split_keyboard_events(
    events: Vec<egui::Event>,
) -> (Vec<egui::Event>, Vec<egui::Event>) {
    events.into_iter().partition(|e| {
        matches!(
            e,
            egui::Event::Key { .. }
                | egui::Event::Text(_)
                | egui::Event::Copy
                | egui::Event::Cut
                | egui::Event::Paste(_)
        )
    })
}

/// Builder Ui panel; id eksplisit per panel agar id widget tidak ikut urutan render.
pub(crate) fn pane_builder(parent: egui::Id, pane: SplitPane, rect: egui::Rect) -> egui::UiBuilder {
    let salt = match pane {
        SplitPane::Primary => "split_primary",
        SplitPane::Secondary => "split_secondary_pane",
    };
    egui::UiBuilder::new().id(parent.with(salt)).max_rect(rect)
}

/// Grid hasil (panel utama) menerima shortcut keyboardnya hanya bila panel utama fokus.
pub(crate) fn grid_has_keys(t: &Tabular) -> bool {
    t.split
        .as_ref()
        .is_none_or(|s| s.focus == SplitPane::Primary || secondary_index(t).is_none())
}

/// Pindahkan fokus panel. Ke panel kanan: tanda "tabel baru diklik" dihapus
/// agar panah dan Cmd+C tidak lagi menyasar grid di panel utama.
pub(crate) fn set_focus(t: &mut Tabular, pane: SplitPane) {
    if let Some(s) = t.split.as_mut() {
        s.focus = pane;
        if pane == SplitPane::Secondary {
            t.table_recently_clicked = false;
        }
    }
}

/// Lebar yang dipakai panel kanan + pemisah, dihitung dari state frame ini.
pub(crate) fn main_pane_inset(t: &Tabular, full_width: f32) -> f32 {
    match (&t.split, secondary_index(t)) {
        (Some(split), Some(_)) => full_width - main_pane_width(full_width, split.ratio),
        _ => 0.0,
    }
}

fn main_pane_width(full_width: f32, ratio: f32) -> f32 {
    ((full_width - DIVIDER_W) * ratio).max(0.0)
}

const DIVIDER_W: f32 = 6.0;

/// Tinggi header panel kanan; tombolnya harus bisa ditekan jari.
fn header_height(ctx: &egui::Context) -> f32 {
    style::icon_button_size(ctx).y
}

/// Dipanggil dari render_central_panel setelah tab bar; menggambar body utama dan (bila ada) panel kanan.
pub(crate) fn render_body(t: &mut Tabular, ui: &mut egui::Ui) {
    prune(t);
    let (Some(split), Some(sec_idx)) = (t.split.clone(), secondary_index(t)) else {
        t.split_inset = 0.0;
        render_primary(t, ui);
        return;
    };
    let full = ui.available_rect_before_wrap();
    let left_w = main_pane_width(full.width(), split.ratio);
    let left = egui::Rect::from_min_size(full.min, egui::vec2(left_w, full.height()));
    let divider = egui::Rect::from_min_size(
        egui::pos2(left.right(), full.top()),
        egui::vec2(DIVIDER_W, full.height()),
    );
    let right = egui::Rect::from_min_max(egui::pos2(divider.right(), full.top()), full.max);
    t.split_inset = full.right() - divider.left();

    // Klik di dalam panel memindahkan fokus ke panel itu.
    let press = ui.ctx().input(|i| {
        i.pointer
            .any_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    if let Some(p) = press {
        if left.contains(p) {
            set_focus(t, SplitPane::Primary);
        } else if right.contains(p) {
            set_focus(t, SplitPane::Secondary);
        }
    }
    render_divider(t, ui, full, divider);

    let focus = t.split.as_ref().map_or(SplitPane::Primary, |s| s.focus);
    let order = match focus {
        SplitPane::Primary => [SplitPane::Primary, SplitPane::Secondary],
        SplitPane::Secondary => [SplitPane::Secondary, SplitPane::Primary],
    };
    let secondary_id = t.query_tabs[sec_idx].id;
    for pane in order {
        // Panel yang tidak fokus tidak menerima keyboard (mis. Cmd+Enter).
        let held = (pane != focus).then(|| {
            ui.ctx().input_mut(|i| {
                let (held, kept) = split_keyboard_events(std::mem::take(&mut i.events));
                i.events = kept;
                held
            })
        });
        let rect = if pane == SplitPane::Primary {
            left
        } else {
            right
        };
        let mut child = ui.new_child(pane_builder(ui.id(), pane, rect));
        child.set_clip_rect(rect.intersect(ui.clip_rect()));
        match pane {
            SplitPane::Primary => render_primary(t, &mut child),
            SplitPane::Secondary => {
                // Index bisa bergeser selama render panel utama.
                if let Some(idx) = t.query_tabs.iter().position(|q| q.id == secondary_id) {
                    render_secondary_pane(t, &mut child, idx);
                }
            }
        }
        if let Some(held) = held {
            ui.ctx().input_mut(|i| {
                let rest = std::mem::take(&mut i.events);
                i.events = held;
                i.events.extend(rest);
            });
        }
        if pane == focus {
            ui.painter().hline(
                rect.x_range(),
                rect.top() + 1.0,
                egui::Stroke::new(2.0, style::theme_accent(ui.ctx())),
            );
        }
    }
    ui.advance_cursor_after_rect(full);
}

/// Panel utama: isi tab aktif, atau penanda bila tab itu ada di jendela sendiri.
fn render_primary(t: &mut Tabular, ui: &mut egui::Ui) {
    if !super::tab_windows::render_placeholder(t, ui) {
        let tool_tab = t.query_tabs.get(t.active_tab_index).is_some_and(|tab| {
            tab.dba_monitor_state.is_some()
                || tab.user_manager_state.is_some()
                || tab.git_state.is_some()
                || tab.compare_state.is_some()
                || tab.schema_compare_state.is_some()
                || tab.integration_test_state.is_some()
                || tab.security_audit_state.is_some()
                || tab.project_home_state.is_some()
                || tab.migrations_state.is_some()
                || tab.mock_server_state.is_some()
                || tab.env_matrix_state.is_some()
                || tab.redis_pubsub_state.is_some()
                || tab.redis_browser_state.is_some()
        });
        if tool_tab {
            super::device_profile::wide_body(ui, |ui| t.render_tab_body(ui));
        } else {
            t.render_tab_body(ui);
        }
    }
}

/// Garis pemisah yang bisa diseret; klik ganda mengembalikan rasio bawaan.
fn render_divider(t: &mut Tabular, ui: &mut egui::Ui, full: egui::Rect, divider: egui::Rect) {
    let grab = super::device_profile::grab_width(ui.ctx(), DIVIDER_W);
    let resp = ui.interact(
        divider.expand2(egui::vec2((grab - DIVIDER_W) / 2.0, 0.0)),
        ui.id().with("split_divider"),
        egui::Sense::click_and_drag(),
    );
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if let Some(s) = t.split.as_mut() {
        if resp.double_clicked() {
            s.ratio = DEFAULT_RATIO;
        } else if resp.dragged()
            && let Some(p) = resp.interact_pointer_pos()
        {
            let usable = (full.width() - DIVIDER_W).max(1.0);
            s.ratio = clamp_ratio((p.x - full.left()) / usable);
        }
    }
    let color = if resp.hovered() || resp.dragged() {
        style::theme_accent(ui.ctx())
    } else {
        style::nav_border(ui.ctx())
    };
    ui.painter().vline(
        divider.center().x,
        divider.y_range(),
        egui::Stroke::new(1.0, color),
    );
}

/// Panel kanan: header (judul, tukar panel, tutup split) lalu renderer jenis tab.
fn render_secondary_pane(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let tab_id = t.query_tabs[idx].id;
    let title = t.query_tabs[idx].title.clone();
    let can_swap = t
        .query_tabs
        .get(t.active_tab_index)
        .is_some_and(pane_capable);
    let header = egui::Rect::from_min_size(
        ui.max_rect().min,
        egui::vec2(ui.max_rect().width(), header_height(ui.ctx())),
    );
    let mut swap = false;
    let mut close = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(header), |ui| {
        ui.horizontal_centered(|ui| {
            ui.add_space(style::tokens::SPACE_MD);
            ui.label(
                egui::RichText::new(&title)
                    .size(style::tokens::TEXT_SMALL)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(style::tokens::SPACE_XS);
                if style::ai_icon_button(ui, egui_icons::icons::ICON_CLOSE.codepoint, "Close split")
                    .clicked()
                {
                    close = true;
                }
                ui.add_enabled_ui(can_swap, |ui| {
                    if style::ai_icon_button(
                        ui,
                        egui_icons::icons::ICON_SWAP_HORIZ.codepoint,
                        "Swap panes",
                    )
                    .clicked()
                    {
                        swap = true;
                    }
                });
            });
        });
    });
    ui.painter().hline(
        header.x_range(),
        header.bottom(),
        egui::Stroke::new(1.0, style::nav_border(ui.ctx())),
    );
    let body = egui::Rect::from_min_max(
        egui::pos2(header.left(), header.bottom() + 1.0),
        ui.max_rect().max,
    );
    let mut body_ui = ui.new_child(egui::UiBuilder::new().max_rect(body));
    body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
    body_ui.push_id(("split_secondary", tab_id), |ui| {
        render_pane_body(t, ui, idx)
    });
    if close {
        t.split = None;
    } else if swap {
        swap_panes(t);
    }
}

/// Isi tab pane-capable `idx` (panel kanan split dan jendela tab sendiri).
pub(crate) fn render_pane_body(t: &mut Tabular, ui: &mut egui::Ui, idx: usize) {
    let tab = &t.query_tabs[idx];
    if tab.http_client_state.is_some() {
        t.render_http_tab(ui, idx);
    } else if tab.diagram_state.is_some() {
        t.render_diagram_tab(ui, idx);
    } else if tab.git_state.is_some() {
        crate::window_egui::git_view::render_git_tab(t, ui, idx);
    } else if tab.compare_state.is_some() {
        crate::window_egui::multi_compare_ui::render_tab(t, ui, idx);
    } else if tab.schema_compare_state.is_some() {
        crate::window_egui::schema_compare_ui::render_tab(t, ui, idx);
    } else if tab.integration_test_state.is_some() {
        crate::window_egui::integration_test_ui::render_tab(t, ui, idx);
    } else if tab.security_audit_state.is_some() {
        crate::window_egui::security_audit_ui::render_tab(t, ui, idx);
    } else if tab.migrations_state.is_some() {
        crate::window_egui::migrations_ui::render_tab(t, ui, idx);
    } else if tab.mock_server_state.is_some() {
        crate::window_egui::mock_server_ui::render_tab(t, ui, idx);
    } else if tab.file_viewer_state.is_some() {
        crate::window_egui::file_viewer_ui::render_tab(t, ui, idx);
    }
}

/// Perintah "View: Split Right": pilih tab untuk panel kanan. Bila sudah
/// split, tab panel kanan diganti.
pub(crate) fn split_right(t: &mut Tabular) {
    let ratio = t.split.as_ref().map_or(DEFAULT_RATIO, |s| s.ratio);
    let current = t.split.as_ref().map(|s| s.secondary_tab_id);
    // Tab panel kanan sekarang tidak dipilih lagi sebagai target.
    let tabs: Vec<QueryTab> = t
        .query_tabs
        .iter()
        .filter(|q| Some(q.id) != current)
        .cloned()
        .collect();
    let active_id = t.query_tabs.get(t.active_tab_index).map(|q| q.id);
    let active = tabs
        .iter()
        .position(|q| Some(q.id) == active_id)
        .unwrap_or(0);
    match pick_split_target(&tabs, active, t.previous_tab_id) {
        Ok(pick) => {
            if let Some(i) = pick.switch_primary_to {
                let target = tabs[i].id;
                t.split = None;
                if let Some(idx) = t.query_tabs.iter().position(|q| q.id == target) {
                    crate::editor::switch_to_tab(t, idx);
                }
            }
            super::tab_windows::bring_back(t, pick.secondary_id);
            t.split = Some(SplitView {
                secondary_tab_id: pick.secondary_id,
                focus: SplitPane::Secondary,
                ratio,
            });
        }
        Err(msg) => t.toasts.error(msg),
    }
}

/// Menu tab "Open to the Side": tab `tab_id` tampil di panel kanan.
pub(crate) fn open_to_side(t: &mut Tabular, tab_id: usize) {
    super::tab_windows::bring_back(t, tab_id);
    let ratio = t.split.as_ref().map_or(DEFAULT_RATIO, |s| s.ratio);
    t.split = Some(SplitView {
        secondary_tab_id: tab_id,
        focus: SplitPane::Secondary,
        ratio,
    });
    prune(t);
}

/// Perintah "View: Close Split": tab panel kanan tetap terbuka.
pub(crate) fn close_split(t: &mut Tabular) {
    if t.split.take().is_none() {
        t.toasts.info("There is no split view to close");
    }
}

/// Perintah "View: Focus Other Pane".
pub(crate) fn focus_other_pane(t: &mut Tabular) {
    prune(t);
    match t.split.as_ref().map(|s| s.focus) {
        Some(SplitPane::Primary) => set_focus(t, SplitPane::Secondary),
        Some(SplitPane::Secondary) => set_focus(t, SplitPane::Primary),
        None => t.toasts.error("There is no split view to focus"),
    }
}

/// Tukar isi panel: tab aktif (harus pane-capable) pindah ke kanan dan tab
/// kanan menjadi tab aktif. False bila tidak bisa.
pub(crate) fn swap_panes(t: &mut Tabular) -> bool {
    let Some(sec) = secondary_index(t) else {
        return false;
    };
    if !t
        .query_tabs
        .get(t.active_tab_index)
        .is_some_and(pane_capable)
    {
        return false;
    }
    // `switch_to_tab` ke tab kanan menukar panel lewat `before_switch`.
    crate::editor::switch_to_tab(t, sec);
    true
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::editor::create_new_tab;
    use crate::window_egui::file_viewer_ui::FileViewerTabState;
    use crate::window_egui::git_jobs::{GitTabState, GitView};

    #[derive(Clone, Copy)]
    pub(crate) enum Kind {
        Sql,
        Http,
        Diagram,
        Git,
        Compare,
        Tests,
        Audit,
        Code,
        TableFile,
        Browse,
        Redis,
    }

    /// Tambah tab berjenis `kind`, kembalikan index-nya.
    pub(crate) fn add(t: &mut Tabular, kind: Kind) -> usize {
        create_new_tab(t, "t".into(), String::new());
        let idx = t.active_tab_index;
        let tab = &mut t.query_tabs[idx];
        match kind {
            Kind::Sql => {}
            Kind::Http => tab.http_client_state = Some(Default::default()),
            Kind::Diagram => tab.diagram_state = Some(Default::default()),
            Kind::Git => {
                tab.git_state = Some(GitTabState::new(GitView::Graph {
                    key: "k".into(),
                    repo: "/tmp/r".into(),
                }))
            }
            Kind::Compare => tab.compare_state = Some(Default::default()),
            Kind::Tests => tab.integration_test_state = Some(Default::default()),
            Kind::Audit => {
                tab.security_audit_state = Some(
                    crate::window_egui::security_audit_ui::SecurityAuditTabState {
                        project_id: "p".into(),
                    },
                )
            }
            Kind::Code => {
                tab.file_viewer_state = Some(FileViewerTabState::new(
                    "/tmp/a.rs".into(),
                    crate::file_viewer::FileKind::Code(crate::file_viewer::CodeLang::Rust),
                    1,
                ))
            }
            Kind::TableFile => {
                tab.file_viewer_state = Some(FileViewerTabState::new(
                    "/tmp/a.csv".into(),
                    crate::file_viewer::FileKind::Table,
                    1,
                ))
            }
            Kind::Browse => tab.is_table_browse_mode = true,
            Kind::Redis => tab.redis_browser_state = Some(Default::default()),
        }
        idx
    }

    pub(crate) fn fresh() -> Tabular {
        let mut t = Tabular::new();
        t.query_tabs.clear();
        t.active_tab_index = 0;
        t
    }

    #[test]
    fn pane_capable_kinds() {
        let mut t = fresh();
        let cases = [
            (Kind::Sql, false),
            (Kind::Http, true),
            (Kind::Diagram, true),
            (Kind::Git, true),
            (Kind::Compare, true),
            (Kind::Tests, true),
            (Kind::Audit, true),
            (Kind::Code, true),
            (Kind::TableFile, false),
            (Kind::Browse, false),
            (Kind::Redis, false),
        ];
        for (i, (kind, want)) in cases.iter().enumerate() {
            let idx = add(&mut t, *kind);
            assert_eq!(pane_capable(&t.query_tabs[idx]), *want, "case {i}");
        }
    }

    #[test]
    fn resolve_secondary_rejects_missing_active_and_incapable() {
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let http = add(&mut t, Kind::Http);
        let split = |id| SplitView {
            secondary_tab_id: id,
            focus: SplitPane::Primary,
            ratio: 0.5,
        };
        let ids: Vec<usize> = t.query_tabs.iter().map(|q| q.id).collect();
        assert_eq!(
            resolve_secondary(&t.query_tabs, sql, &split(ids[http])),
            Some(http)
        );
        assert_eq!(
            resolve_secondary(&t.query_tabs, http, &split(ids[http])),
            None
        );
        assert_eq!(
            resolve_secondary(&t.query_tabs, http, &split(ids[sql])),
            None
        );
        assert_eq!(resolve_secondary(&t.query_tabs, sql, &split(9999)), None);
    }

    #[test]
    fn pick_prefers_moving_active_capable_tab_right() {
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let http = add(&mut t, Kind::Http);
        let prev = Some(t.query_tabs[sql].id);
        let pick = pick_split_target(&t.query_tabs, http, prev).unwrap();
        assert_eq!(pick.secondary_id, t.query_tabs[http].id);
        assert_eq!(pick.switch_primary_to, Some(sql));
    }

    #[test]
    fn pick_falls_back_to_previous_then_first_capable() {
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let diagram = add(&mut t, Kind::Diagram);
        let http = add(&mut t, Kind::Http);
        let sql2 = add(&mut t, Kind::Sql);
        // Aturan 2: tab aktif SQL, tab sebelumnya HTTP.
        let pick = pick_split_target(&t.query_tabs, sql2, Some(t.query_tabs[http].id)).unwrap();
        assert_eq!(
            pick,
            SplitPick {
                secondary_id: t.query_tabs[http].id,
                switch_primary_to: None
            }
        );
        // Aturan 3: tab sebelumnya SQL → tab pane-capable pertama.
        let pick = pick_split_target(&t.query_tabs, sql2, Some(t.query_tabs[sql].id)).unwrap();
        assert_eq!(
            pick,
            SplitPick {
                secondary_id: t.query_tabs[diagram].id,
                switch_primary_to: None
            }
        );
    }

    #[test]
    fn pick_errors_without_capable_tab() {
        let mut t = fresh();
        let a = add(&mut t, Kind::Sql);
        add(&mut t, Kind::Browse);
        assert!(pick_split_target(&t.query_tabs, a, None).is_err());
    }

    /// Id widget di panel tidak boleh berubah saat urutan render panel berubah,
    /// kalau tidak klik pertama ke panel lain hilang.
    #[test]
    fn pane_widget_ids_do_not_depend_on_render_order() {
        fn button_id(order: [SplitPane; 2]) -> egui::Id {
            let ctx = egui::Context::default();
            let mut id = None;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| {
                let rect = ui.max_rect();
                for pane in order {
                    let mut child = ui.new_child(pane_builder(ui.id(), pane, rect));
                    let r = child.button("x");
                    if pane == SplitPane::Secondary {
                        id = Some(r.id);
                    }
                }
            });
            out.textures_delta.clear();
            id.expect("tombol dirender")
        }
        assert_eq!(
            button_id([SplitPane::Primary, SplitPane::Secondary]),
            button_id([SplitPane::Secondary, SplitPane::Primary])
        );
    }

    #[test]
    fn held_events_are_only_keyboard_events() {
        use eframe::egui::{Event, Key, Modifiers, pos2};
        let input = vec![
            Event::Key {
                key: Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::COMMAND,
            },
            Event::PointerMoved(pos2(1.0, 2.0)),
            Event::Text("a".into()),
            Event::Copy,
            Event::Paste("x".into()),
            Event::Zoom(1.1),
        ];
        let (held, kept) = split_keyboard_events(input);
        assert!(matches!(
            held[0],
            Event::Key {
                key: Key::Enter,
                ..
            }
        ));
        assert!(matches!(&held[1], Event::Text(t) if t == "a"));
        assert!(matches!(held[2], Event::Copy));
        assert!(matches!(&held[3], Event::Paste(x) if x == "x"));
        assert_eq!(held.len(), 4);
        assert!(matches!(kept[0], Event::PointerMoved(_)));
        assert!(matches!(kept[1], Event::Zoom(_)));
        assert_eq!(kept.len(), 2);
    }

    /// Shortcut grid (panah, Cmd+C, Esc, Refresh) hanya untuk panel utama.
    #[test]
    fn grid_keys_follow_pane_focus() {
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let http = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, sql);
        assert!(grid_has_keys(&t));
        t.split = Some(SplitView {
            secondary_tab_id: t.query_tabs[http].id,
            focus: SplitPane::Primary,
            ratio: 0.5,
        });
        assert!(grid_has_keys(&t));
        t.table_recently_clicked = true;
        set_focus(&mut t, SplitPane::Secondary);
        assert!(!grid_has_keys(&t));
        assert!(
            !t.table_recently_clicked,
            "klik tabel lama tidak berlaku di panel kanan"
        );
        set_focus(&mut t, SplitPane::Primary);
        assert!(grid_has_keys(&t));
        focus_other_pane(&mut t);
        assert_eq!(
            t.split.as_ref().map(|s| s.focus),
            Some(SplitPane::Secondary)
        );
    }

    /// Kartu konteks DB dan panel History harus berhenti di tepi panel utama.
    #[test]
    fn main_pane_inset_follows_split() {
        let mut t = fresh();
        let sql = add(&mut t, Kind::Sql);
        let http = add(&mut t, Kind::Http);
        crate::editor::switch_to_tab(&mut t, sql);
        assert_eq!(main_pane_inset(&t, 1006.0), 0.0);
        t.split = Some(SplitView {
            secondary_tab_id: t.query_tabs[http].id,
            focus: SplitPane::Primary,
            ratio: 0.5,
        });
        assert_eq!(main_pane_inset(&t, 1006.0), 506.0);
    }

    #[test]
    fn split_inset_is_zero_without_split() {
        let mut t = fresh();
        add(&mut t, Kind::Http);
        t.split_inset = 123.0;
        let ctx = eframe::egui::Context::default();
        ctx.add_font(egui_icons::font_insert());
        ctx.add_font(egui_icons::font_insert_mdi());
        let mut out = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
            render_body(&mut t, ui);
        });
        out.textures_delta.clear();
        assert_eq!(t.split_inset, 0.0);
    }

    #[test]
    fn clamp_ratio_bounds() {
        assert_eq!(clamp_ratio(0.1), 0.25);
        assert_eq!(clamp_ratio(0.9), 0.75);
        assert_eq!(clamp_ratio(0.6), 0.6);
        assert_eq!(clamp_ratio(f32::NAN), 0.5);
        assert_eq!(clamp_ratio(f32::INFINITY), 0.5);
    }
}
