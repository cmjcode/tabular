//! Import OpenAPI/Swagger/Insomnia/HAR/Postman, ekspor Postman/OpenAPI, dan
//! re-sync collection dari spec OpenAPI.
//!
//! Membaca file, mengambil URL, parsing, dan menyimpan berjalan di
//! `Tabular::spawn_then` (dengan `spawn_blocking` untuk I/O); hanya picker
//! `rfd` yang berjalan di thread UI, seperti import lama.

use crate::window_egui::style::WindowFit as _;
use std::path::PathBuf;

use eframe::egui;
use sha2::Digest;

use super::{Tabular, style, style::tokens};
use crate::http_collection::{HttpWorkspace, OpenApiSource, save_workspaces};
use crate::http_import::{ImportFormat, ImportResult, resync};

/// Format ekspor collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExportKind {
    PostmanV21,
    OpenApi3,
}

impl ExportKind {
    fn label(self) -> &'static str {
        match self {
            ExportKind::PostmanV21 => "Postman v2.1",
            ExportKind::OpenApi3 => "OpenAPI 3",
        }
    }

    fn file_suffix(self) -> &'static str {
        match self {
            ExportKind::PostmanV21 => "postman_collection.json",
            ExportKind::OpenApi3 => "openapi.json",
        }
    }
}

/// Dialog ekspor yang sedang terbuka.
pub(crate) struct ExportDialog {
    workspace_id: String,
    kind: ExportKind,
    include_credentials: bool,
}

/// Rencana re-sync yang menunggu konfirmasi.
pub(crate) struct PendingResync {
    workspace_id: String,
    plan: resync::ResyncPlan,
    source: OpenApiSource,
}

/// Picker file yang diminta (dibuka pada frame berikutnya di thread UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickKind {
    /// Semua format, dikenali otomatis (Tools > Import API Collection…).
    Any,
    OpenApi,
    Insomnia,
    Har,
}

impl PickKind {
    fn title(self) -> &'static str {
        match self {
            PickKind::Any => "Import API collection (OpenAPI, Swagger, Insomnia, HAR, Postman)",
            PickKind::OpenApi => "Import OpenAPI / Swagger spec",
            PickKind::Insomnia => "Import Insomnia export",
            PickKind::Har => "Import HAR file",
        }
    }

    fn filters(self) -> &'static [(&'static str, &'static [&'static str])] {
        match self {
            PickKind::Any => &[(
                "API collection (JSON, YAML, HAR)",
                &["json", "yaml", "yml", "har"],
            )],
            PickKind::OpenApi => &[("OpenAPI / Swagger", &["json", "yaml", "yml"])],
            PickKind::Insomnia => &[("Insomnia export", &["json", "yaml", "yml"])],
            PickKind::Har => &[("HAR", &["har", "json"])],
        }
    }
}

/// State UI import/ekspor (field `Tabular::http_import`).
#[derive(Default)]
pub(crate) struct ImportUi {
    /// Picker file yang menunggu dibuka.
    pub pick: Option<PickKind>,
    /// Teks field "Import OpenAPI from URL…" saat dialog terbuka.
    url_dialog: Option<String>,
    export_dialog: Option<ExportDialog>,
    pending_resync: Option<PendingResync>,
}

/// Hasil job import sebelum disimpan.
struct Imported {
    result: ImportResult,
    format: ImportFormat,
}

fn sha256_hex(text: &str) -> String {
    hex::encode(sha2::Sha256::digest(text.as_bytes()))
}

fn is_url(location: &str) -> bool {
    let l = location.trim().to_ascii_lowercase();
    l.starts_with("http://") || l.starts_with("https://")
}

/// Ambil teks spec dari URL (GET) atau file.
async fn read_location(location: String) -> Result<String, String> {
    if is_url(&location) {
        let spec = crate::http_send::RequestSpec {
            url: location.clone(),
            method: crate::models::structs::HttpMethod::GET,
            headers: vec![(
                "Accept".into(),
                "application/json, application/yaml, */*".into(),
            )],
            ..Default::default()
        };
        let ctx = tokio::task::spawn_blocking(crate::http_send::SendContext::from_disk)
            .await
            .map_err(|e| e.to_string())?;
        let resp = crate::http_send::send_with(&ctx, spec).await;
        if let Some(e) = resp.error {
            return Err(e);
        }
        if !(200..300).contains(&resp.status) {
            return Err(format!(
                "The server answered {} {}",
                resp.status, resp.status_text
            ));
        }
        if resp.truncated {
            return Err("The spec is too large to download".into());
        }
        Ok(resp.body)
    } else {
        tokio::task::spawn_blocking(move || read_capped(&location, MAX_IMPORT_FILE_BYTES))
            .await
            .map_err(|e| e.to_string())?
    }
}

/// Batas ukuran file yang di-import (spec, export, HAR).
const MAX_IMPORT_FILE_BYTES: u64 = 200 * 1024 * 1024;

/// Baca file teks, ditolak sebelum dibaca bila lebih dari `limit` byte.
fn read_capped(path: &str, limit: u64) -> Result<String, String> {
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Could not read {path}: {e}"))?
        .len();
    if len > limit {
        return Err(format!(
            "{path} is {} MB; files over {} MB are not imported",
            len / (1024 * 1024),
            limit / (1024 * 1024)
        ));
    }
    std::fs::read_to_string(path).map_err(|e| format!("Could not read {path}: {e}"))
}

/// Nama sumber untuk workspace tanpa judul (nama file atau host URL).
fn source_name(location: &str) -> String {
    if is_url(location) {
        url::Url::parse(location)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| location.to_string())
    } else {
        std::path::Path::new(location)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| location.to_string())
    }
}

async fn import_job(location: String) -> Result<Imported, String> {
    let text = read_location(location.clone()).await?;
    let name = source_name(&location);
    tokio::task::spawn_blocking(move || {
        let (format, mut result) = crate::http_import::import_any_detected(&text, &name)?;
        let source = matches!(format, ImportFormat::OpenApi3 | ImportFormat::Swagger2).then(|| {
            OpenApiSource {
                location,
                spec_hash: sha256_hex(&text),
                synced_at: chrono::Utc::now().timestamp(),
            }
        });
        if let Some(src) = &source {
            for ws in &mut result.workspaces {
                ws.openapi_source = Some(src.clone());
            }
            // Contoh respons dari spec untuk mock server.
            if let Ok(doc) = crate::http_import::parse_document(&text) {
                crate::openapi_examples::fill_examples(&doc, &mut result.workspaces);
            }
        }
        Ok(Imported { result, format })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Import file (format dikenali otomatis).
pub(crate) fn start_import_file(t: &mut Tabular, path: PathBuf) {
    start_import(t, path.to_string_lossy().to_string());
}

/// Import spec dari URL (GET di background).
pub(crate) fn start_import_url(t: &mut Tabular, url: String) {
    start_import(t, url.trim().to_string());
}

fn start_import(t: &mut Tabular, location: String) {
    let key = format!("http_import:{location}");
    let started = t.spawn_then_once(key, import_job(location), |t, res| match res {
        Ok(imported) => save_imported(t, imported),
        Err(e) => t.toasts.error(format!("Import failed: {e}")),
    });
    if !started {
        t.toasts.warning("This import is already running");
    }
}

/// Beri nama unik (" (2)", " (3)", …) terhadap `existing`; id bentrok diganti.
fn uniquify(existing: &[HttpWorkspace], imported: &mut [HttpWorkspace]) {
    let mut names: Vec<String> = existing.iter().map(|w| w.name.clone()).collect();
    let mut ids: Vec<String> = existing.iter().map(|w| w.id.clone()).collect();
    for ws in imported.iter_mut() {
        if names.contains(&ws.name) {
            let base = ws.name.clone();
            let mut n = 2;
            while names.contains(&format!("{base} ({n})")) {
                n += 1;
            }
            ws.name = format!("{base} ({n})");
        }
        if ids.contains(&ws.id) {
            ws.id = crate::http_collection::unique_id("ws");
        }
        names.push(ws.name.clone());
        ids.push(ws.id.clone());
    }
}

/// Tambahkan collection hasil import tanpa pernah mengganti yang sudah ada:
/// nama yang sama mendapat akhiran " (2)", " (3)", dst. Mengembalikan nama
/// akhir collection yang ditambahkan.
pub(crate) fn merge_imported(
    existing: &mut Vec<HttpWorkspace>,
    mut imported: Vec<HttpWorkspace>,
) -> Vec<String> {
    uniquify(existing, &mut imported);
    let names = imported.iter().map(|w| w.name.clone()).collect();
    existing.extend(imported);
    existing.sort_by(|a, b| a.name.cmp(&b.name));
    names
}

/// Simpan hasil import di background; baru masuk ke daftar bila tersimpan.
fn save_imported(t: &mut Tabular, imported: Imported) {
    let Imported { mut result, format } = imported;
    if result.workspaces.is_empty() {
        t.toasts.warning("The file has no collections to import");
        return;
    }
    uniquify(&t.yaak_workspaces, &mut result.workspaces);
    let workspaces = result.workspaces;
    t.spawn_then(
        async move {
            let saved = workspaces.clone();
            tokio::task::spawn_blocking(move || save_workspaces(&saved))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map(|()| workspaces)
        },
        move |t, res| match res {
            Ok(workspaces) => {
                let names = merge_imported(&mut t.yaak_workspaces, workspaces);
                t.toasts.success(format!(
                    "Imported {} requests from {} ({})",
                    result.total_requests,
                    format.label(),
                    names.join(", ")
                ));
                for w in result.warnings {
                    t.toasts.warning(w);
                }
                t.selected_menu = "APIs".to_string();
            }
            Err(e) => t
                .toasts
                .error(format!("Import failed: could not save the collection: {e}")),
        },
    );
}

/// Minta picker file; dibuka oleh [`render`] pada frame berikutnya.
pub(crate) fn request_pick(t: &mut Tabular, kind: PickKind) {
    t.http_import.pick = Some(kind);
}

fn run_pending_pick(t: &mut Tabular) {
    let Some(kind) = t.http_import.pick.take() else {
        return;
    };
    let mut dialog = crate::rfd::FileDialog::new().set_title(kind.title());
    for (name, ext) in kind.filters() {
        dialog = dialog.add_filter(*name, ext);
    }
    if let Some(path) = dialog.pick_file() {
        start_import_file(t, path);
    }
}

/// Buka dialog "Import OpenAPI from URL…".
pub(crate) fn open_url_dialog(t: &mut Tabular) {
    t.http_import.url_dialog = Some(String::new());
}

/// Buka dialog ekspor untuk collection.
pub(crate) fn open_export_dialog(t: &mut Tabular, workspace_id: String, kind: ExportKind) {
    t.http_import.export_dialog = Some(ExportDialog {
        workspace_id,
        kind,
        include_credentials: false,
    });
}

/// Ekspor collection: pilih file (thread UI), tulis di background.
pub(crate) fn export_collection(
    t: &mut Tabular,
    workspace_id: &str,
    kind: ExportKind,
    include_credentials: bool,
) {
    let Some(ws) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .cloned()
    else {
        t.toasts.error("Collection not found");
        return;
    };
    let file_name = format!("{} - {}", ws.name, kind.file_suffix()).replace(['/', '\\', ':'], "-");
    let Some(path) = crate::rfd::FileDialog::new()
        .set_title(format!("Export {} as {}", ws.name, kind.label()))
        .set_file_name(&file_name)
        .add_filter("JSON", &["json"])
        .save_file()
    else {
        return;
    };
    t.spawn_then(
        async move {
            tokio::task::spawn_blocking(move || {
                let doc = match kind {
                    ExportKind::PostmanV21 => crate::http_import::export_postman::to_postman_v21(
                        &ws,
                        crate::http_import::export_postman::ExportOptions {
                            include_credentials,
                        },
                    ),
                    ExportKind::OpenApi3 => crate::http_import::export_openapi::to_openapi3(&ws),
                };
                let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
                crate::directory::write_file_atomically(&path, text.as_bytes())
                    .map_err(|e| e.to_string())?;
                Ok::<_, String>(path)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r)
        },
        move |t, res| match res {
            Ok(path) => t.toasts.success(format!("Exported to {}", path.display())),
            Err(e) => t.toasts.error(format!("Export failed: {e}")),
        },
    );
}

/// Re-sync collection dari spec asalnya: baca/ambil di background, lalu
/// minta konfirmasi dengan ringkasan rencana.
pub(crate) fn start_resync(t: &mut Tabular, workspace_id: String) {
    let Some(existing) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == workspace_id)
        .cloned()
    else {
        t.toasts.error("Collection not found");
        return;
    };
    let Some(source) = existing.openapi_source.clone() else {
        t.toasts
            .error("This collection was not imported from an OpenAPI spec");
        return;
    };
    let key = format!("http_resync:{workspace_id}");
    let job = async move {
        let text = read_location(source.location.clone()).await?;
        let hash = sha256_hex(&text);
        if hash == source.spec_hash {
            return Ok(None);
        }
        let name = source_name(&source.location);
        tokio::task::spawn_blocking(move || {
            let (format, result) = crate::http_import::import_any_detected(&text, &name)?;
            // Spec tanpa operasi tidak boleh memindahkan semua request ke
            // "Removed from spec".
            if result.total_requests == 0 {
                return Err("The spec has no operations; the collection was not changed".into());
            }
            if !matches!(format, ImportFormat::OpenApi3 | ImportFormat::Swagger2) {
                return Err(format!(
                    "{} is no longer an OpenAPI or Swagger spec",
                    source.location
                ));
            }
            let mut fresh = result
                .workspaces
                .into_iter()
                .next()
                .ok_or_else(|| "The spec has no operations".to_string())?;
            // Request baru dari spec ikut membawa contoh respons; request
            // lama mempertahankan contoh miliknya (lihat `resync::merge_request`).
            if let Ok(doc) = crate::http_import::parse_document(&text) {
                crate::openapi_examples::fill_examples(&doc, std::slice::from_mut(&mut fresh));
            }
            let plan = resync::plan_resync(&existing, &fresh);
            Ok(Some(PendingResync {
                workspace_id: existing.id.clone(),
                plan,
                source: OpenApiSource {
                    location: source.location,
                    spec_hash: hash,
                    synced_at: chrono::Utc::now().timestamp(),
                },
            }))
        })
        .await
        .map_err(|e| e.to_string())?
    };
    let started = t.spawn_then_once(key, job, |t, res| match res {
        Ok(None) => t.toasts.success("Already up to date"),
        Ok(Some(p)) if p.plan.is_empty() => {
            // Spec berubah tanpa mengubah request: simpan hash baru saja.
            apply_resync(t, p);
        }
        Ok(Some(p)) => t.http_import.pending_resync = Some(p),
        Err(e) => t.toasts.error(format!("Re-sync failed: {e}")),
    });
    if !started {
        t.toasts.warning("Re-sync is already running");
    }
}

/// Terapkan rencana pada salinan, simpan, lalu ganti di memori bila berhasil.
fn apply_resync(t: &mut Tabular, pending: PendingResync) {
    let Some(mut ws) = t
        .yaak_workspaces
        .iter()
        .find(|w| w.id == pending.workspace_id)
        .cloned()
    else {
        t.toasts.error("Collection not found");
        return;
    };
    let summary = pending.plan.summary();
    resync::apply_resync(&mut ws, pending.plan);
    ws.openapi_source = Some(pending.source);
    t.spawn_then(
        async move {
            let saved = ws.clone();
            tokio::task::spawn_blocking(move || save_workspaces(std::slice::from_ref(&saved)))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r)
                .map(|()| ws)
        },
        move |t, res| match res {
            Ok(ws) => {
                if let Some(slot) = t.yaak_workspaces.iter_mut().find(|w| w.id == ws.id) {
                    *slot = ws;
                }
                t.toasts.success(format!("Collection updated: {summary}"));
            }
            Err(e) => t
                .toasts
                .error(format!("Re-sync failed: could not save: {e}")),
        },
    );
}

/// Render dialog import URL, ekspor, dan konfirmasi re-sync. Tiap frame.
pub(crate) fn render(t: &mut Tabular, ctx: &egui::Context) {
    run_pending_pick(t);
    render_url_dialog(t, ctx);
    render_export_dialog(t, ctx);
    render_resync_confirm(t, ctx);
}

fn render_url_dialog(t: &mut Tabular, ctx: &egui::Context) {
    let Some(mut url) = t.http_import.url_dialog.take() else {
        return;
    };
    let mut close = false;
    let mut submit = false;
    style::render_modal_backdrop(ctx, "http_import_url", true);
    egui::Window::new("Import OpenAPI from URL")
        .id(egui::Id::new("http_import_url_dialog"))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(440.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, "Import OpenAPI from URL", &mut close);
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label("Spec URL (JSON or YAML)");
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut url)
                        .hint_text("https://example.com/openapi.json")
                        .desired_width(f32::INFINITY),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    submit = true;
                }
                ui.add_space(tokens::SPACE_XS);
                ui.label(
                    egui::RichText::new("The spec is downloaded with your HTTP client settings.")
                        .small()
                        .weak(),
                );
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = is_url(&url);
                if ui
                    .add_enabled(ok, style::btn_primary_ctx(ctx, "Import"))
                    .clicked()
                {
                    submit = true;
                }
                if ui.add(style::btn_secondary("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if submit && is_url(&url) {
        start_import_url(t, url);
    } else if !close {
        t.http_import.url_dialog = Some(url);
    }
}

fn render_export_dialog(t: &mut Tabular, ctx: &egui::Context) {
    let Some(mut dlg) = t.http_import.export_dialog.take() else {
        return;
    };
    let mut close = false;
    let mut go = false;
    let title = format!("Export as {}", dlg.kind.label());
    style::render_modal_backdrop(ctx, "http_export", true);
    egui::Window::new(title.as_str())
        .id(egui::Id::new("http_export_dialog"))
        .title_bar(false)
        .frame(style::modal_window_frame(ctx))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(400.0)
        .show_fit(ctx, |ui| {
            style::render_modal_header(ui, title.as_str(), &mut close);
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                match dlg.kind {
                    ExportKind::PostmanV21 => {
                        ui.checkbox(
                            &mut dlg.include_credentials,
                            "Include credentials (tokens, passwords, keys)",
                        );
                        ui.label(
                            egui::RichText::new(
                                "Without it, auth values and headers, parameters, form fields and variables with secret names are left empty. Raw body text is exported as it is.",
                            )
                            .small()
                            .weak(),
                        );
                    }
                    ExportKind::OpenApi3 => {
                        ui.label(
                            "Paths, parameters, example bodies and auth schemes. Credentials are never written.",
                        );
                    }
                }
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(style::btn_primary_ctx(ctx, "Export…")).clicked() {
                    go = true;
                }
                if ui.add(style::btn_secondary("Cancel")).clicked() {
                    close = true;
                }
            });
        });
    if go {
        let include = dlg.kind == ExportKind::PostmanV21 && dlg.include_credentials;
        export_collection(t, &dlg.workspace_id, dlg.kind, include);
    } else if !close {
        t.http_import.export_dialog = Some(dlg);
    }
}

fn render_resync_confirm(t: &mut Tabular, ctx: &egui::Context) {
    let Some(pending) = t.http_import.pending_resync.take() else {
        return;
    };
    let body = format!(
        "{}. Your edits to names, auth, headers and bodies are kept; removed operations move to \"{}\".",
        pending.plan.summary(),
        resync::REMOVED_FOLDER
    );
    match style::confirm_dialog_with(
        ctx,
        "http_resync",
        &style::ConfirmSpec {
            title: "Update collection from the spec?",
            body: &body,
            action_label: "Update",
            tone: style::ConfirmTone::Neutral,
            irreversible: false,
        },
    ) {
        style::ConfirmChoice::Confirmed => apply_resync(t, pending),
        style::ConfirmChoice::Cancelled => {}
        style::ConfirmChoice::Pending => t.http_import.pending_resync = Some(pending),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(id: &str, name: &str) -> HttpWorkspace {
        HttpWorkspace {
            id: id.into(),
            name: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn merge_imported_never_replaces() {
        let mut existing = vec![ws("a", "Pets")];
        let names = merge_imported(&mut existing, vec![ws("a", "Pets"), ws("c", "Pets")]);
        assert_eq!(names, vec!["Pets (2)", "Pets (3)"]);
        let mut all: Vec<&str> = existing.iter().map(|w| w.name.as_str()).collect();
        all.sort();
        assert_eq!(all, vec!["Pets", "Pets (2)", "Pets (3)"]);
        // Id bentrok diganti, collection lama tetap utuh.
        assert_eq!(existing.iter().filter(|w| w.id == "a").count(), 1);
        assert_eq!(existing.iter().find(|w| w.id == "a").unwrap().name, "Pets");
    }

    #[test]
    fn locations_and_names() {
        assert!(is_url("HTTPS://x.io/spec.json"));
        assert!(!is_url("/tmp/spec.json"));
        assert_eq!(source_name("https://api.x.io/v3/openapi.json"), "api.x.io");
        assert_eq!(source_name("/tmp/petstore.yaml"), "petstore");
        assert_eq!(sha256_hex("a").len(), 64);
    }

    #[test]
    fn oversized_files_are_refused_before_reading() {
        let dir = std::env::temp_dir().join(format!("tabular_import_cap_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("big.json");
        std::fs::write(&path, vec![b' '; 2 * 1024 * 1024]).expect("write");
        let p = path.to_string_lossy().to_string();
        let e = read_capped(&p, 1024 * 1024).expect_err("too big");
        assert!(e.contains("over 1 MB"), "{e}");
        assert!(read_capped(&p, 4 * 1024 * 1024).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
