//! Tab Welcome dan pembuka panduan yang dibundel (Help > What's New, User Guide).

use crate::in_app_docs::{self, Guide};

use super::Tabular;

/// Tulis panduan ke folder help (di latar) lalu buka di File Viewer.
pub(crate) fn open_guide(t: &mut Tabular, guide: &'static Guide) {
    t.spawn_then_once(
        format!("guide:{}", guide.file),
        async move {
            tokio::task::spawn_blocking(move || {
                in_app_docs::materialize(&in_app_docs::help_dir(), guide)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r)
        },
        move |t: &mut Tabular, res: Result<std::path::PathBuf, String>| match res {
            Ok(path) => super::file_viewer_ui::open_path(t, &path),
            Err(e) => t
                .toasts
                .error(format!("Could not open {}: {e}", guide.title)),
        },
    );
}
