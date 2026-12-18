//! Split view: dua tab berdampingan. Panel utama selalu `active_tab_index`
//! (editor SQL dan grid global tetap terikat ke sana); panel kanan memegang
//! satu tab "pane-capable" lewat **id**, bukan index.

use crate::models::structs::QueryTab;
use crate::window_egui::Tabular;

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
        || tab.integration_test_state.is_some()
        || tab.security_audit_state.is_some()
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

/// Tab dengan id ini sedang tampil (panel utama atau panel kanan).
pub(crate) fn is_tab_visible(t: &Tabular, tab_id: usize) -> bool {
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

    #[test]
    fn clamp_ratio_bounds() {
        assert_eq!(clamp_ratio(0.1), 0.25);
        assert_eq!(clamp_ratio(0.9), 0.75);
        assert_eq!(clamp_ratio(0.6), 0.6);
        assert_eq!(clamp_ratio(f32::NAN), 0.5);
        assert_eq!(clamp_ratio(f32::INFINITY), 0.5);
    }
}
