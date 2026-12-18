//! Editor konflik merge di tab Git (diisi di Task 5).

use eframe::egui;

use super::git_jobs::GitTabState;
use crate::window_egui::Tabular;

/// Render tab konflik.
pub fn render(_t: &mut Tabular, ui: &mut egui::Ui, _tab_id: usize, st: &mut GitTabState) {
    if st.loading {
        ui.spinner();
    }
}
