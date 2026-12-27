//! Job latar ekspor/impor berkas diagram (PNG, PDF; DBML dan SQL DDL menyusul). Dialog
//! berkas dibuka di thread UI; render, tulis dan baca berjalan di
//! `spawn_blocking`, hasilnya diterapkan ke tab lewat id tab (bukan index).

use std::path::{Path, PathBuf};

use super::Tabular;
use crate::diagram_view::{DiagramImageFormat, DiagramImportFormat, write_atomic};
use crate::models::structs::DiagramState;
use crate::rfd;

/// Opsi data dictionary dari koneksi tab: hanya nama koneksi dan nama
/// database, tidak pernah host, user, password atau field lain.
pub(crate) fn dictionary_options(
    conn: Option<&crate::models::structs::ConnectionConfig>,
    database: Option<String>,
) -> crate::data_dictionary::DictionaryOptions {
    crate::data_dictionary::DictionaryOptions {
        connection_name: conn
            .map(|c| c.name.trim().to_string())
            .filter(|n| !n.is_empty()),
        database: database.filter(|d| !d.trim().is_empty()),
    }
}

/// Bangun, render (format dari ekstensi) dan tulis data dictionary. Gambar
/// diagram ikut di HTML dan PDF; gagal render gambar tidak menggagalkan dokumen.
pub(crate) fn data_dictionary_job(
    state: &DiagramState,
    opts: &crate::data_dictionary::DictionaryOptions,
    path: &Path,
    today: chrono::NaiveDate,
) -> Result<(), String> {
    let doc = crate::data_dictionary::build(state, opts, today);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let mut svg = crate::diagram_svg::SvgOptions::from_state(state);
    let (png, rgb) = match ext.as_str() {
        "md" | "markdown" => (None, None),
        "pdf" => {
            svg.theme = crate::diagram_svg::SvgTheme::Light;
            (
                None,
                crate::diagram_export::diagram_rgb(state, &svg, 1.5).ok(),
            )
        }
        _ => (
            crate::diagram_export::diagram_png(state, &svg, 1.0)
                .ok()
                .map(|r| r.bytes),
            None,
        ),
    };
    let bytes = crate::data_dictionary::render_for_path(
        &path.to_string_lossy(),
        &doc,
        png.as_deref(),
        rgb.as_ref(),
    );
    write_atomic(path, &bytes).map_err(|e| format!("Could not write the file: {e}"))
}

/// Batas ukuran berkas impor (20 MB).
pub(crate) const MAX_IMPORT_BYTES: u64 = 20 * 1024 * 1024;

/// Nama berkas bawaan dari judul diagram.
fn default_name(state: &DiagramState, ext: &str) -> String {
    state
        .diagram_title
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| format!("{}.{ext}", t.replace(' ', "_")))
        .unwrap_or_else(|| format!("schema-diagram.{ext}"))
}

/// Render dan tulis gambar diagram. Isi job latar; dipanggil langsung di tes.
pub(crate) fn export_image_job(
    state: &DiagramState,
    format: DiagramImageFormat,
    path: &Path,
) -> Result<crate::diagram_export::Rendered, String> {
    let mut opts = crate::diagram_svg::SvgOptions::from_state(state);
    let rendered = match format {
        DiagramImageFormat::Png => crate::diagram_export::diagram_png(state, &opts, 2.0),
        DiagramImageFormat::Pdf => {
            // Cetak: latar terang.
            opts.theme = crate::diagram_svg::SvgTheme::Light;
            crate::diagram_export::diagram_pdf(state, &opts, 2.0)
        }
    }
    .map_err(|e| e.to_string())?;
    write_atomic(path, &rendered.bytes).map_err(|e| format!("Could not write the file: {e}"))?;
    Ok(rendered)
}

/// Salinan state untuk ekspor gambar: seluruh isi kanvas, termasuk tabel,
/// group dan edge milik database yang di-link (sama dengan ekspor SVG),
/// tanpa riwayat undo. `persistable` hanya untuk simpan dan data dictionary.
pub(crate) fn image_snapshot(state: &DiagramState) -> DiagramState {
    let mut snapshot = state.clone();
    snapshot.history.clear();
    snapshot
}

/// Baca berkas impor dengan batas ukuran, lalu parse menjadi model.
pub(crate) fn read_import_job(
    path: &Path,
    format: DiagramImportFormat,
    db: Option<&crate::models::enums::DatabaseType>,
) -> Result<crate::diagram_mermaid::ParsedEr, String> {
    let len = std::fs::metadata(path)
        .map_err(|e| format!("Could not read the file: {e}"))?
        .len();
    if len > MAX_IMPORT_BYTES {
        return Err("File is larger than 20 MB".to_string());
    }
    // Baca paling banyak batas + 1 byte: berkas yang membesar setelah
    // `metadata` tetap tertolak tanpa memuat seluruhnya ke memori.
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(
        &mut std::io::Read::take(
            std::fs::File::open(path).map_err(|e| format!("Could not read the file: {e}"))?,
            MAX_IMPORT_BYTES + 1,
        ),
        &mut bytes,
    )
    .map_err(|e| format!("Could not read the file: {e}"))?;
    if bytes.len() as u64 > MAX_IMPORT_BYTES {
        return Err("File is larger than 20 MB".to_string());
    }
    // Byte non-UTF-8 diganti; parser tidak pernah menerima input mentah.
    let text = String::from_utf8_lossy(&bytes);
    match format {
        DiagramImportFormat::Dbml => crate::diagram_dbml::parse_dbml(&text),
        DiagramImportFormat::Ddl => Ok(crate::diagram_ddl_import::parse_ddl(&text, db)),
    }
}

impl Tabular {
    /// Ekspor PNG/PDF: pilih path di sini, render dan tulis di latar.
    pub(crate) fn start_diagram_image_export(
        &mut self,
        state: &DiagramState,
        format: DiagramImageFormat,
    ) {
        let (label, ext, filter) = match format {
            DiagramImageFormat::Png => ("PNG", "png", "PNG image"),
            DiagramImageFormat::Pdf => ("PDF", "pdf", "PDF document"),
        };
        let Some(path) = rfd::FileDialog::new()
            .add_filter(filter, &[ext])
            .set_file_name(default_name(state, ext))
            .save_file()
        else {
            return;
        };
        // Salinan milik job: lengkap seperti kanvas/SVG (termasuk tabel link).
        let snapshot = image_snapshot(state);
        let key = format!("diagram-export:{}", path.display());
        let job_path = path.clone();
        let started = self.spawn_then_once(
            key,
            async move {
                tokio::task::spawn_blocking(move || export_image_job(&snapshot, format, &job_path))
                    .await
                    .unwrap_or_else(|e| Err(format!("Export stopped: {e}")))
            },
            move |t, result| match result {
                Ok(r) => {
                    let mut msg = format!("{label} exported to {}", path.display());
                    if r.scaled_down {
                        msg.push_str(" (scaled down to fit 8192 px)");
                    }
                    t.toasts.success(msg);
                }
                Err(e) => t.toasts.error(format!("{label} export failed: {e}")),
            },
        );
        if !started {
            self.toasts.info("This export is already running");
        }
    }

    /// Ekspor DBML: teks dibangun di sini (murah), penulisan berkas di latar.
    pub(crate) fn start_diagram_dbml_export(&mut self, state: &DiagramState) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("DBML", &["dbml"])
            .set_file_name(default_name(state, "dbml"))
            .save_file()
        else {
            return;
        };
        let text = crate::diagram_dbml::to_dbml(
            &crate::diagram_mermaid::ErModel::for_export(state),
            &state.table_comments,
        );
        let job_path = path.clone();
        let started = self.spawn_then_once(
            format!("diagram-export:{}", path.display()),
            async move {
                tokio::task::spawn_blocking(move || write_atomic(&job_path, text.as_bytes()))
                    .await
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| format!("Could not write the file: {e}")))
            },
            move |t, result| match result {
                Ok(()) => t
                    .toasts
                    .success(format!("DBML exported to {}", path.display())),
                Err(e) => t.toasts.error(format!("DBML export failed: {e}")),
            },
        );
        if !started {
            self.toasts.info("This export is already running");
        }
    }

    /// Data dictionary: pilih berkas di sini, bangun dan tulis di latar, lalu
    /// buka hasilnya di File Viewer.
    pub(crate) fn start_data_dictionary_export(
        &mut self,
        state: &DiagramState,
        conn_id: Option<i64>,
        db_name: Option<String>,
    ) {
        let cid = conn_id.or_else(|| state.nodes.iter().find_map(|n| n.connection_id));
        let conn = cid.and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)));
        let database = db_name
            .or_else(|| state.nodes.iter().find_map(|n| n.database_name.clone()))
            .or_else(|| conn.map(|c| c.database.clone()));
        let opts = dictionary_options(conn, database.clone());
        let stem = database
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .unwrap_or("schema");
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PDF document", &["pdf"])
            .add_filter("HTML page", &["html", "htm"])
            .add_filter("Markdown", &["md", "markdown"])
            .set_file_name(format!("{stem} data dictionary.pdf"))
            .save_file()
        else {
            return;
        };
        // Salinan milik job (tetap membawa `scoped_to` untuk label subset).
        let mut snapshot = crate::diagram_links::persistable(state);
        snapshot.history.clear();
        let today = chrono::Local::now().date_naive();
        let job_path = path.clone();
        let started = self.spawn_then_once(
            format!("data-dictionary:{}", path.display()),
            async move {
                tokio::task::spawn_blocking(move || {
                    data_dictionary_job(&snapshot, &opts, &job_path, today)
                })
                .await
                .unwrap_or_else(|e| Err(format!("Export stopped: {e}")))
            },
            move |t, result| match result {
                Ok(()) => {
                    t.toasts
                        .success(format!("Data dictionary saved to {}", path.display()));
                    super::file_viewer_ui::open_path(t, &path);
                }
                Err(e) => t
                    .toasts
                    .error(format!("Data dictionary export failed: {e}")),
            },
        );
        if !started {
            self.toasts.info("This export is already running");
        }
    }

    /// Impor DBML / SQL DDL: baca dan parse di latar, gabungkan ke tab `tab_id`.
    pub(crate) fn start_diagram_import(
        &mut self,
        format: DiagramImportFormat,
        tab_idx: usize,
        conn_id: Option<i64>,
    ) {
        let (label, filter, exts): (&str, &str, &[&str]) = match format {
            DiagramImportFormat::Dbml => ("DBML", "DBML", &["dbml", "txt"]),
            DiagramImportFormat::Ddl => ("SQL DDL", "SQL", &["sql", "ddl", "txt"]),
        };
        let Some(tab_id) = self.query_tabs.get(tab_idx).map(|t| t.id) else {
            return;
        };
        let Some(path) = rfd::FileDialog::new().add_filter(filter, exts).pick_file() else {
            return;
        };
        // Dialek DDL dari koneksi tab (belum ada `DiagramState::engine`).
        let db = conn_id
            .and_then(|cid| self.connections.iter().find(|c| c.id == Some(cid)))
            .map(|c| c.connection_type.clone());
        let job_path: PathBuf = path.clone();
        self.spawn_then_once(
            format!("diagram-import:{tab_id}"),
            async move {
                tokio::task::spawn_blocking(move || read_import_job(&job_path, format, db.as_ref()))
                    .await
                    .unwrap_or_else(|e| Err(format!("Import stopped: {e}")))
            },
            move |t, result| {
                let parsed = match result {
                    Ok(p) => p,
                    Err(e) => {
                        t.toasts.error(format!("{label} import failed: {e}"));
                        return;
                    }
                };
                for w in &parsed.warnings {
                    log::warn!("[DIAGRAM] {label} import {}: {w}", path.display());
                }
                let Some(state) = t
                    .query_tabs
                    .iter_mut()
                    .find(|tab| tab.id == tab_id)
                    .and_then(|tab| tab.diagram_state.as_mut())
                else {
                    t.toasts
                        .error(format!("{label} import failed: the diagram tab was closed"));
                    return;
                };
                let stats = crate::diagram_mermaid::merge_into_state(state, &parsed.model);
                state.save_requested = true;
                let mut msg = format!(
                    "{label} imported: {} new, {} updated tables, {} new relations",
                    stats.added_tables, stats.updated_tables, stats.added_relations
                );
                if !parsed.warnings.is_empty() {
                    msg.push_str(&format!(
                        " ({} statements or lines skipped, see log)",
                        parsed.warnings.len()
                    ));
                }
                t.toasts.success(msg);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::structs::DiagramNode;

    /// Folder sementara unik per tes; dihapus oleh `Drop`.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "tabular_diagram_files_{}_{name}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn two_tables() -> DiagramState {
        let node = |id: &str, x: f32| DiagramNode {
            id: id.into(),
            title: id.into(),
            pos: eframe::egui::pos2(x, 0.0),
            columns: vec!["id".into()],
            ..Default::default()
        };
        DiagramState {
            nodes: vec![node("a", 0.0), node("b", 300.0)],
            ..Default::default()
        }
    }

    #[test]
    fn export_job_writes_file() {
        let dir = TempDir::new("export");
        let path = dir.path().join("d.png");
        let r = export_image_job(&two_tables(), DiagramImageFormat::Png, &path).expect("export");
        let bytes = std::fs::read(&path).expect("file written");
        assert!(bytes.starts_with(b"\x89PNG"));
        assert_eq!(bytes.len(), r.bytes.len());
        let pdf = dir.path().join("d.pdf");
        export_image_job(&two_tables(), DiagramImageFormat::Pdf, &pdf).expect("pdf");
        assert!(
            std::fs::read(&pdf)
                .expect("pdf written")
                .starts_with(b"%PDF")
        );
    }

    #[test]
    fn image_export_keeps_linked_tables() {
        // Diagram yang hanya berisi tabel link tetap bisa diekspor.
        let state = DiagramState {
            nodes: vec![DiagramNode {
                id: crate::diagram_links::namespaced("lnk_0a0b0c0d", "users"),
                title: "users".into(),
                columns: vec!["id".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let snapshot = image_snapshot(&state);
        assert_eq!(snapshot.nodes.len(), 1);
        assert!(crate::diagram_links::is_linked_id(&snapshot.nodes[0].id));
        let dir = TempDir::new("linked");
        let path = dir.path().join("d.png");
        export_image_job(&snapshot, DiagramImageFormat::Png, &path).expect("linked-only export");
    }

    #[test]
    fn export_job_reports_write_failure() {
        let dir = TempDir::new("fail");
        // Penulisan atomik membuat folder induk; jadikan induknya file biasa
        // supaya penulisan benar-benar gagal.
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"x").expect("blocker");
        let path = blocker.join("d.png");
        assert!(export_image_job(&two_tables(), DiagramImageFormat::Png, &path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn dictionary_job_writes_markdown() {
        let dir = TempDir::new("dict");
        let path = dir.path().join("d.md");
        let opts = dictionary_options(None, Some("shop".into()));
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).expect("date");
        data_dictionary_job(&two_tables(), &opts, &path, today).expect("job");
        let text = std::fs::read_to_string(&path).expect("written");
        assert!(text.starts_with("# Data dictionary: shop"), "{text}");
        let html = dir.path().join("d.html");
        data_dictionary_job(&two_tables(), &opts, &html, today).expect("html");
        assert!(
            std::fs::read_to_string(&html)
                .expect("html written")
                .contains("data:image/png;base64,")
        );
        let pdf = dir.path().join("d.pdf");
        data_dictionary_job(&two_tables(), &opts, &pdf, today).expect("pdf");
        let bytes = std::fs::read(&pdf).expect("pdf written");
        assert!(bytes.starts_with(b"%PDF"));
        assert!(String::from_utf8_lossy(&bytes).contains("/Subtype /Image"));
    }

    #[test]
    fn dictionary_job_reports_write_failure() {
        let dir = TempDir::new("dict_fail");
        // Penulisan atomik membuat folder induk; jadikan induknya file biasa
        // supaya penulisan benar-benar gagal.
        let blocker = dir.path().join("not-a-dir");
        std::fs::write(&blocker, b"x").expect("blocker");
        let path = blocker.join("d.md");
        let opts = dictionary_options(None, None);
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).expect("date");
        assert!(data_dictionary_job(&two_tables(), &opts, &path, today).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn dictionary_options_never_include_secrets() {
        let conn = crate::models::structs::ConnectionConfig {
            name: "Shop DB".into(),
            host: "db.internal.example".into(),
            username: "admin_user".into(),
            password: "s3cr3t-pass".into(),
            database: "shop".into(),
            ..Default::default()
        };
        let opts = dictionary_options(Some(&conn), Some(conn.database.clone()));
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 18).expect("date");
        let doc = crate::data_dictionary::build(&two_tables(), &opts, today);
        let json = crate::data_dictionary::to_json(&doc);
        assert!(json.contains("Shop DB"));
        for secret in ["db.internal.example", "admin_user", "s3cr3t-pass"] {
            assert!(!json.contains(secret), "{secret} leaked");
            assert!(!serde_json::to_string(&opts).expect("json").contains(secret));
        }
    }

    #[test]
    fn import_refuses_files_over_20_mb() {
        let dir = TempDir::new("big");
        let path = dir.path().join("big.dbml");
        let f = std::fs::File::create(&path).expect("create");
        f.set_len(MAX_IMPORT_BYTES + 1).expect("set_len");
        let err = read_import_job(&path, DiagramImportFormat::Dbml, None).unwrap_err();
        assert_eq!(err, "File is larger than 20 MB");
    }

    #[test]
    fn import_reads_dbml_and_ddl() {
        let dir = TempDir::new("read");
        let dbml = dir.path().join("s.dbml");
        std::fs::write(&dbml, "Table users { id int [pk] }\n").expect("write");
        let p = read_import_job(&dbml, DiagramImportFormat::Dbml, None).expect("dbml");
        assert_eq!(p.model.entities.len(), 1);
        // Byte non-UTF-8 di akhir berkas tidak menggagalkan impor.
        let sql = dir.path().join("s.sql");
        std::fs::write(&sql, b"CREATE TABLE t (id INT);\n-- \xff\xfe\n").expect("write");
        let p = read_import_job(&sql, DiagramImportFormat::Ddl, None).expect("ddl");
        assert_eq!(p.model.entities.len(), 1, "{:?}", p.warnings);
    }
}
