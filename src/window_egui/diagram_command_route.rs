//! Rute perintah `"Diagram: …"` dari menu bar / command palette ke tab
//! diagram yang sedang difokuskan (panel utama atau panel kanan split view).
//! Perintahnya diantrekan di `DiagramState::pending_commands` dan dijalankan
//! `render_diagram` pada frame berikutnya.

use super::Tabular;

/// Index tab diagram tujuan: tab yang difokuskan bila berisi diagram, selain
/// itu tab diagram pertama yang sedang tampil.
fn target_tab(t: &Tabular) -> Option<usize> {
    let focused = super::split_view::focused_tab_index(t);
    let has_diagram = |i: usize| {
        t.query_tabs
            .get(i)
            .is_some_and(|q| q.diagram_state.is_some())
    };
    if has_diagram(focused) {
        return Some(focused);
    }
    (0..t.query_tabs.len())
        .find(|&i| has_diagram(i) && super::split_view::is_tab_visible(t, t.query_tabs[i].id))
}

/// Jalankan perintah diagram dari palette. True bila kuncinya dikenali
/// (termasuk saat tidak ada diagram yang terbuka: pengguna diberi tahu).
pub(crate) fn run(t: &mut Tabular, key: &str) -> bool {
    let Some(cmd) = crate::diagram_commands::from_palette_key(key) else {
        return false;
    };
    let Some(idx) = target_tab(t) else {
        t.toasts
            .info("Open a database diagram first (Project > Database Diagram)");
        return true;
    };
    if let Some(state) = t.query_tabs[idx].diagram_state.as_mut() {
        state.pending_commands.push(cmd);
    }
    if let Some(ctx) = &t.egui_ctx {
        ctx.request_repaint();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagram_commands::DiagramCommand;
    use crate::models::structs::DiagramState;

    #[test]
    fn diagram_command_targets_diagram_tab() {
        let mut t = Tabular::new();
        crate::editor::create_new_tab(&mut t, "Diagram".into(), String::new());
        let idx = t.active_tab_index;
        t.query_tabs[idx].diagram_state = Some(DiagramState::default());
        assert!(run(&mut t, "Diagram: Redo"));
        let state = t.query_tabs[idx].diagram_state.as_ref().expect("diagram");
        assert_eq!(state.pending_commands, vec![DiagramCommand::Redo]);
    }

    #[test]
    fn diagram_command_without_diagram_tab_is_handled() {
        let mut t = Tabular::new();
        for q in &mut t.query_tabs {
            q.diagram_state = None;
        }
        assert!(run(&mut t, "Diagram: Undo"));
        assert!(t.query_tabs.iter().all(|q| q.diagram_state.is_none()));
    }

    #[test]
    fn unknown_diagram_key_is_not_handled() {
        let mut t = Tabular::new();
        assert!(!run(&mut t, "Diagram: Fly to the Moon"));
    }
}
