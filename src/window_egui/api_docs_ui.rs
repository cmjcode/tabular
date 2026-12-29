//! Jendela "API Documentation": pilih project, collection dan environment,
//! lalu Preview (Markdown di File Viewer) atau Export (HTML/Markdown/PDF/JSON).
//!
//! Bahan dokumen di-snapshot dari `Tabular` sebelum job dimulai; job (memuat
//! business flow, menyusun dokumen, menulis berkas) tidak menyentuh `Tabular`.

use eframe::egui;

use super::preferences::{Tone, callout};
use crate::api_docs;
use crate::window_egui::{Tabular, style};

#[derive(Debug)]
pub struct ApiDocsUi {
    pub open: bool,
    pub project_id: Option<String>,
    pub workspace_id: Option<String>,
    pub env: Option<String>,
    pub include_flows: bool,
    pub include_examples: bool,
    pub(crate) last_output: Option<std::path::PathBuf>,
}

impl Default for ApiDocsUi {
    fn default() -> Self {
        Self {
            open: false,
            project_id: None,
            workspace_id: None,
            env: None,
            include_flows: true,
            include_examples: true,
            last_output: None,
        }
    }
}

pub(crate) use crate::api_docs::OwnedDocInputs;

/// Buka jendela. `workspace_id` dari menu konteks collection; tanpa itu,
/// collection project aktif dipilih.
pub fn open(t: &mut Tabular, workspace_id: Option<&str>) {
    let project = super::project_ui::active(t).cloned();
    let known = |id: &str| t.yaak_workspaces.iter().any(|w| w.id == id);
    let ws = match workspace_id {
        Some(id) if known(id) => Some(id.to_string()),
        _ => project
            .as_ref()
            .and_then(|p| p.http_workspace_id.clone())
            .filter(|id| known(id))
            .or_else(|| (t.yaak_workspaces.len() == 1).then(|| t.yaak_workspaces[0].id.clone())),
    };
    // Collection dari menu konteks: project pemiliknya bila ada.
    let project = match (&ws, workspace_id) {
        (Some(id), Some(_)) => t
            .projects
            .list
            .iter()
            .find(|p| p.http_workspace_id.as_deref() == Some(id.as_str()))
            .cloned()
            .or(project),
        _ => project,
    };
    let st = &mut t.api_docs;
    st.open = true;
    st.workspace_id = ws;
    st.project_id = project.as_ref().map(|p| p.id.clone());
    st.env = project.and_then(|p| p.active_env);
}

/// Salin bahan dokumen dari state aplikasi. `None` bila tidak ada project
/// maupun collection yang dipilih.
pub(crate) fn snapshot_inputs(t: &Tabular, ui: &ApiDocsUi) -> Option<OwnedDocInputs> {
    let project = ui
        .project_id
        .as_deref()
        .and_then(|id| t.projects.list.iter().find(|p| p.id == id));
    let workspace = ui
        .workspace_id
        .as_deref()
        .and_then(|id| t.yaak_workspaces.iter().find(|w| w.id == id))
        .cloned();
    if project.is_none() && workspace.is_none() {
        return None;
    }
    let env = project.and_then(|p| {
        let name = ui.env.as_deref()?;
        let mut env = p.environments.iter().find(|e| e.name == name)?.clone();
        // Nilai rahasia tidak pernah ikut (D1): kosongkan juga draft di memori.
        OwnedDocInputs::scrub_env(&mut env);
        Some(env)
    });
    let project_name = project
        .map(|p| p.name.clone())
        .or_else(|| workspace.as_ref().map(|w| w.name.clone()))
        .unwrap_or_default();
    Some(OwnedDocInputs {
        project_name,
        project_id: project.map(|p| p.id.clone()),
        workspace,
        env,
        include_flows: ui.include_flows,
        include_examples: ui.include_examples,
    })
}

/// Nama berkas aman dari teks bebas.
fn safe_file_name(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c => c,
        })
        .collect()
}

fn preview(t: &mut Tabular) {
    let Some(inputs) = snapshot_inputs(t, &t.api_docs) else {
        t.toasts
            .error("Choose a project or an API collection first");
        return;
    };
    let key = inputs
        .project_id
        .clone()
        .or_else(|| inputs.workspace.as_ref().map(|w| w.id.clone()))
        .unwrap_or_else(|| "api".to_string());
    let path = crate::config::get_data_dir()
        .join("api_docs")
        .join(format!("{}.md", safe_file_name(&key)));
    let started = t.spawn_then_once(
        "api_docs:preview".to_string(),
        async move {
            let job = move || -> Result<std::path::PathBuf, String> {
                let doc = inputs.build();
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                }
                std::fs::write(&path, api_docs::to_markdown(&doc)).map_err(|e| e.to_string())?;
                Ok(path)
            };
            tokio::task::spawn_blocking(job)
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        },
        |t: &mut Tabular, res: Result<std::path::PathBuf, String>| match res {
            Ok(path) => super::file_viewer_ui::open_path(t, &path),
            Err(e) => t
                .toasts
                .error(format!("Could not write the documentation preview: {e}")),
        },
    );
    if !started {
        t.toasts.info("The preview is still being prepared");
    }
}

#[cfg(not(target_os = "ios"))]
fn export(t: &mut Tabular) {
    let Some(inputs) = snapshot_inputs(t, &t.api_docs) else {
        t.toasts
            .error("Choose a project or an API collection first");
        return;
    };
    let date = chrono::Local::now().format("%Y-%m-%d");
    let name = safe_file_name(&format!("{} API - {date}.html", inputs.project_name.trim()));
    let Some(path) = crate::rfd::FileDialog::new()
        .set_title("Export API documentation")
        .set_file_name(&name)
        .add_filter("HTML", &["html"])
        .add_filter("Markdown", &["md"])
        .add_filter("PDF", &["pdf"])
        .add_filter("JSON", &["json"])
        .save_file()
    else {
        return;
    };
    let started = t.spawn_then_once(
        "api_docs:export".to_string(),
        async move {
            let job = move || -> Result<(std::path::PathBuf, usize), String> {
                let doc = inputs.build();
                let bytes = api_docs::render_for_path(&path.to_string_lossy(), &doc);
                std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
                Ok((path, doc.endpoint_count))
            };
            tokio::task::spawn_blocking(job)
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
        },
        |t: &mut Tabular, res: Result<(std::path::PathBuf, usize), String>| match res {
            Ok((path, n)) => {
                t.toasts
                    .success(format!("Wrote {} ({n} endpoints)", path.display()));
                t.api_docs.last_output = Some(path);
            }
            Err(e) => t
                .toasts
                .error(format!("Could not export the documentation: {e}")),
        },
    );
    if !started {
        t.toasts.info("An export is already running");
    }
}

#[cfg(target_os = "ios")]
fn export(t: &mut Tabular) {
    t.toasts
        .info("Exporting documentation is available in the desktop app");
}

/// Buka hasil ekspor terakhir: HTML di browser, format lain di File Viewer.
fn open_last(t: &mut Tabular) {
    let Some(path) = t.api_docs.last_output.clone() else {
        return;
    };
    if !path.is_file() {
        t.toasts
            .error(format!("The file no longer exists: {}", path.display()));
        return;
    }
    let is_html = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"));
    if is_html {
        if let Err(e) = crate::url_opener::open_url(&path.to_string_lossy()) {
            t.toasts.error(format!("Could not open the file: {e}"));
        }
    } else {
        super::file_viewer_ui::open_path(t, &path);
    }
}

enum Act {
    Preview,
    Export,
    OpenLast,
}

pub fn render(t: &mut Tabular, ctx: &egui::Context) {
    if !t.api_docs.open {
        return;
    }
    let mut open = true;
    let mut act = None;
    let busy_preview = t.ui_task_running("api_docs:preview");
    let busy_export = t.ui_task_running("api_docs:export");
    let projects: Vec<(String, String)> = t
        .projects
        .list
        .iter()
        .map(|p| (p.id.clone(), p.name.clone()))
        .collect();
    let workspaces: Vec<(String, String)> = t
        .yaak_workspaces
        .iter()
        .map(|w| (w.id.clone(), w.name.clone()))
        .collect();
    let envs: Vec<String> = t
        .api_docs
        .project_id
        .as_deref()
        .and_then(|id| t.projects.list.iter().find(|p| p.id == id))
        .map(|p| p.environments.iter().map(|e| e.name.clone()).collect())
        .unwrap_or_default();
    let project_ws: Vec<(String, Option<String>)> = t
        .projects
        .list
        .iter()
        .map(|p| (p.id.clone(), p.http_workspace_id.clone()))
        .collect();
    let st = &mut t.api_docs;
    egui::Window::new("API Documentation")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .id(egui::Id::new("api_docs_window"))
        .resizable(false)
        .collapsible(false)
        .default_width(420.0)
        .show(ctx, |ui| {
            let mut header_close = false;
            crate::window_egui::style::render_modal_header(
                ui,
                "API Documentation",
                &mut header_close,
            );
            if header_close {
                open = false;
            }

            egui::Grid::new("api_docs_grid")
                .num_columns(2)
                .spacing([style::tokens::SPACE_MD, style::tokens::SPACE_SM])
                .show(ui, |ui| {
                    ui.label("Project");
                    let current = st
                        .project_id
                        .as_deref()
                        .and_then(|id| projects.iter().find(|(pid, _)| pid == id))
                        .map(|(_, n)| n.clone())
                        .unwrap_or_else(|| "None".to_string());
                    let before = st.project_id.clone();
                    egui::ComboBox::from_id_salt("api_docs_project")
                        .selected_text(current)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut st.project_id, None, "None");
                            for (id, name) in &projects {
                                ui.selectable_value(&mut st.project_id, Some(id.clone()), name);
                            }
                        });
                    if st.project_id != before {
                        st.env = None;
                        // Project baru: pakai collection miliknya bila ada.
                        if let Some(Some(ws)) = project_ws
                            .iter()
                            .find(|(pid, _)| Some(pid) == st.project_id.as_ref())
                            .map(|(_, ws)| ws.clone())
                            && workspaces.iter().any(|(id, _)| *id == ws)
                        {
                            st.workspace_id = Some(ws);
                        }
                    }
                    ui.end_row();

                    ui.label("Collection");
                    let current = st
                        .workspace_id
                        .as_deref()
                        .and_then(|id| workspaces.iter().find(|(wid, _)| wid == id))
                        .map(|(_, n)| n.clone())
                        .unwrap_or_else(|| "None".to_string());
                    egui::ComboBox::from_id_salt("api_docs_workspace")
                        .selected_text(current)
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut st.workspace_id, None, "None");
                            for (id, name) in &workspaces {
                                ui.selectable_value(&mut st.workspace_id, Some(id.clone()), name);
                            }
                        });
                    ui.end_row();

                    ui.label("Environment");
                    let current = st.env.clone().unwrap_or_else(|| "None".to_string());
                    ui.add_enabled_ui(!envs.is_empty(), |ui| {
                        egui::ComboBox::from_id_salt("api_docs_env")
                            .selected_text(current)
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut st.env, None, "None");
                                for name in &envs {
                                    ui.selectable_value(&mut st.env, Some(name.clone()), name);
                                }
                            });
                    });
                    ui.end_row();
                });
            ui.add_space(style::tokens::SPACE_SM);
            ui.checkbox(&mut st.include_flows, "Include business flows");
            ui.checkbox(&mut st.include_examples, "Include saved example responses");
            ui.add_space(style::tokens::SPACE_SM);
            callout(ui, Tone::Info, |ui| {
                ui.label("Tokens, passwords, cookies and secret variables are never included.");
            });
            ui.add_space(style::tokens::SPACE_MD);
            let ready = st.project_id.is_some() || st.workspace_id.is_some();
            ui.horizontal(|ui| {
                let preview = egui::Button::new(format!(
                    "{} Preview",
                    egui_icons::icons::ICON_VISIBILITY.codepoint
                ));
                if ui
                    .add_enabled(ready && !busy_preview, preview)
                    .on_hover_text("Open the documentation as Markdown in a tab")
                    .clicked()
                {
                    act = Some(Act::Preview);
                }
                let export = egui::Button::new(format!(
                    "{} Export\u{2026}",
                    egui_icons::icons::ICON_DOWNLOAD.codepoint
                ));
                if ui
                    .add_enabled(ready && !busy_export, export)
                    .on_hover_text("Save as HTML, Markdown, PDF or JSON")
                    .clicked()
                {
                    act = Some(Act::Export);
                }
                if busy_preview || busy_export {
                    ui.spinner();
                }
                if let Some(path) = &st.last_output {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if ui
                        .button(format!(
                            "{} Open",
                            egui_icons::icons::ICON_DESCRIPTION.codepoint
                        ))
                        .on_hover_text(format!("Open {name}"))
                        .clicked()
                    {
                        act = Some(Act::OpenLast);
                    }
                }
            });
        });
    if !open {
        t.api_docs.open = false;
    }
    match act {
        Some(Act::Preview) => preview(t),
        Some(Act::Export) => export(t),
        Some(Act::OpenLast) => open_last(t),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_collection::HttpWorkspace;
    use crate::project::{EnvVar, Project, ProjectEnv};

    fn fixture() -> Tabular {
        let mut t = Tabular::new();
        t.projects.loaded = true;
        let mut p = Project::new("Shop");
        p.http_workspace_id = Some("ws-shop".into());
        p.environments = vec![ProjectEnv {
            name: "Staging".into(),
            variables: vec![EnvVar {
                key: "signing".into(),
                value: String::new(),
                secret: true,
                pending_secret: Some("draft-secret".into()),
            }],
            ..Default::default()
        }];
        p.active_env = Some("Staging".into());
        t.projects.ui.active_id = Some(p.id.clone());
        t.projects.list = vec![p];
        t.yaak_workspaces = vec![
            HttpWorkspace {
                id: "ws-other".into(),
                name: "Other".into(),
                ..Default::default()
            },
            HttpWorkspace {
                id: "ws-shop".into(),
                name: "Shop".into(),
                ..Default::default()
            },
        ];
        t
    }

    #[test]
    fn open_prefers_project_workspace() {
        let mut t = fixture();
        open(&mut t, None);
        assert!(t.api_docs.open);
        assert_eq!(t.api_docs.workspace_id.as_deref(), Some("ws-shop"));
        assert_eq!(t.api_docs.env.as_deref(), Some("Staging"));
        open(&mut t, Some("ws-other"));
        assert_eq!(t.api_docs.workspace_id.as_deref(), Some("ws-other"));
        open(&mut t, Some("missing"));
        assert_eq!(t.api_docs.workspace_id.as_deref(), Some("ws-shop"));
    }

    #[test]
    fn inputs_are_snapshotted() {
        let mut t = fixture();
        open(&mut t, None);
        let ui = std::mem::take(&mut t.api_docs);
        let snap = snapshot_inputs(&t, &ui);
        let snap = snap.as_ref();
        assert_eq!(snap.map(|s| s.project_name.as_str()), Some("Shop"));
        assert!(snap.and_then(|s| s.workspace.as_ref()).is_some());
        let env = snap.and_then(|s| s.env.as_ref());
        assert!(
            env.is_some_and(|e| e.variables.iter().all(|v| v.pending_secret.is_none())),
            "secret drafts never leave the app state"
        );
        t.yaak_workspaces.clear();
        t.projects.list[0].name = "Renamed".into();
        assert_eq!(snap.map(|s| s.project_name.as_str()), Some("Shop"));
        assert!(snap.and_then(|s| s.workspace.as_ref()).is_some());
        assert!(snapshot_inputs(&t, &ApiDocsUi::default()).is_none());
    }
}
