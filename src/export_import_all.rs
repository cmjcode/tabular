use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use log::{error, info, warn};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use crate::models::structs::{ConnectionConfig, HistoryItem};
use crate::window_egui::Tabular;

// ─── Error Types ─────────────────────────────────────────────────────────────

#[derive(Error, Debug)]
pub enum ExportImportError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("Invalid archive: {0}")]
    InvalidArchive(String),
    #[error("Zip slip path traversal detected: {0}")]
    ZipSlip(String),
    #[error("No active database pool available: {0}")]
    NoDatabasePool(String),
}

// ─── Manifest & Metadata Models ──────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportAllManifest {
    pub version: String,
    pub app: String,
    pub exported_at: String,
    pub counts: ExportCounts,
    pub includes: ExportIncludes,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExportCounts {
    pub connections: usize,
    pub connection_folders: usize,
    pub queries: usize,
    pub http_workspaces: usize,
    pub history_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExportIncludes {
    pub connections: bool,
    pub queries: bool,
    pub http_api: bool,
    pub history: bool,
    /// `true` bila arsip memuat password/kunci koneksi dalam bentuk plaintext.
    /// Arsip lama (sebelum field ini ada) selalu memuatnya, tetapi dibaca
    /// sebagai `false`; importer tidak bergantung pada nilai ini.
    #[serde(default)]
    pub secrets: bool,
}

// ─── Options & Strategies ───────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConflictStrategy {
    #[default]
    MergeKeepExisting,
    MergeOverwrite,
    CleanRestore,
}

impl ConflictStrategy {
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::MergeKeepExisting => "Merge (Keep Existing)",
            Self::MergeOverwrite => "Merge (Overwrite Existing)",
            Self::CleanRestore => "Clean Restore (Replace All)",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            Self::MergeKeepExisting => {
                "Adds new data from archive without modifying items that already exist."
            }
            Self::MergeOverwrite => {
                "Updates existing data with archive versions and adds new data."
            }
            Self::CleanRestore => {
                "Wipes existing connections, queries, HTTP APIs, and history before restoring."
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportAllOptions {
    pub include_connections: bool,
    pub include_queries: bool,
    pub include_http_api: bool,
    pub include_history: bool,
    /// Sertakan password, kunci SSH/TLS dan passphrase koneksi di arsip.
    /// Arsip ZIP TIDAK terenkripsi, jadi defaultnya `false`: rahasia dikosongkan
    /// dan user mengisinya lagi setelah import.
    pub include_secrets: bool,
}

impl Default for ExportAllOptions {
    fn default() -> Self {
        Self {
            include_connections: true,
            include_queries: true,
            include_http_api: true,
            include_history: true,
            include_secrets: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImportAllOptions {
    pub include_connections: bool,
    pub include_queries: bool,
    pub include_http_api: bool,
    pub include_history: bool,
    pub conflict_strategy: ConflictStrategy,
}

impl Default for ImportAllOptions {
    fn default() -> Self {
        Self {
            include_connections: true,
            include_queries: true,
            include_http_api: true,
            include_history: true,
            conflict_strategy: ConflictStrategy::default(),
        }
    }
}

// ─── Summary Reports ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct ExportSummary {
    pub connections_count: usize,
    pub folders_count: usize,
    pub queries_count: usize,
    pub http_workspaces_count: usize,
    pub history_count: usize,
    pub zip_file_size: u64,
    pub archive_path: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct ImportSummary {
    pub connections_restored: usize,
    pub folders_restored: usize,
    pub queries_restored: usize,
    pub http_workspaces_restored: usize,
    pub history_restored: usize,
    /// Kegagalan yang tidak menghentikan restore (mis. satu koneksi gagal
    /// disimpan). Ditampilkan di dialog agar restore tidak tampak sukses penuh.
    pub errors: Vec<String>,
}

// ─── File Helper Functions ──────────────────────────────────────────────────

fn add_directory_recursive<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    base_dir: &Path,
    current_dir: &Path,
    prefix_in_zip: &str,
    options: SimpleFileOptions,
) -> Result<usize, ExportImportError> {
    let mut count = 0;
    if !current_dir.exists() {
        return Ok(0);
    }
    for entry in std::fs::read_dir(current_dir)? {
        let entry = entry?;
        let path = entry.path();

        // Skip symlinks to prevent infinite recursion
        if let Ok(ft) = entry.file_type() {
            if ft.is_symlink() {
                continue;
            }
        }

        // Skip macOS metadata and temporary hidden files
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            if name == ".DS_Store" || name.starts_with("._") {
                continue;
            }
        }

        let rel_path = path
            .strip_prefix(base_dir)
            .map_err(|e| ExportImportError::InvalidArchive(e.to_string()))?;
        let zip_rel = rel_path.to_string_lossy().replace('\\', "/");
        let zip_path = format!("{}/{}", prefix_in_zip, zip_rel);

        if path.is_dir() {
            let zip_dir = if zip_path.ends_with('/') {
                zip_path
            } else {
                format!("{}/", zip_path)
            };
            let _ = zip.add_directory(&zip_dir, options);
            count += add_directory_recursive(zip, base_dir, &path, prefix_in_zip, options)?;
        } else if path.is_file() {
            zip.start_file(&zip_path, options)?;
            let content = std::fs::read(&path)?;
            zip.write_all(&content)?;
            count += 1;
        }
    }
    Ok(count)
}

fn clear_directory_contents(dir: &Path) -> std::io::Result<()> {
    if dir.exists() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let p = entry.path();
            if p.is_dir() {
                let _ = std::fs::remove_dir_all(&p);
            } else {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    Ok(())
}

// ─── Core Export / Import Implementation ─────────────────────────────────────

/// Kunci `plugin_options` yang nilainya dianggap rahasia (token, API key, dst.).
fn is_secret_option_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "private_key",
        "privatekey",
        "passphrase",
        "credential",
        "access_key",
        "accesskey",
    ]
    .iter()
    .any(|needle| key.contains(needle))
}

/// Salinan koneksi tanpa rahasia, untuk ditulis ke arsip yang tidak
/// terenkripsi: password, password/kunci SSH, kunci klien TLS beserta
/// passphrase-nya, dan opsi plugin yang berupa token/API key dikosongkan.
/// Field non-rahasia (host, user, sertifikat CA, dst.) tetap utuh.
pub(crate) fn redact_connection_secrets(connection: &ConnectionConfig) -> ConnectionConfig {
    let mut redacted = connection.clone();
    redacted.password.clear();
    redacted.ssh_password.clear();
    redacted.ssh_private_key.clear();
    redacted.ssl_client_key.clear();
    redacted.ssl_key_passphrase.clear();
    for (key, value) in redacted.plugin_options.iter_mut() {
        if is_secret_option_key(key) {
            value.clear();
        }
    }
    redacted
}

/// Isi field rahasia yang kosong di `connection` (arsip tanpa rahasia) dengan
/// nilai milik koneksi `existing` yang bernama sama, bila ada.
fn fill_missing_secrets(
    mut connection: ConnectionConfig,
    existing: Option<&ConnectionConfig>,
) -> ConnectionConfig {
    let Some(existing) = existing else {
        return connection;
    };
    for (target, source) in [
        (&mut connection.password, &existing.password),
        (&mut connection.ssh_password, &existing.ssh_password),
        (&mut connection.ssh_private_key, &existing.ssh_private_key),
        (&mut connection.ssl_client_key, &existing.ssl_client_key),
        (
            &mut connection.ssl_key_passphrase,
            &existing.ssl_key_passphrase,
        ),
    ] {
        if target.is_empty() {
            target.clone_from(source);
        }
    }
    connection
}

/// Simpan rahasia hasil import ke secret store, HANYA untuk field yang
/// memang ada di arsip. Field kosong (arsip tanpa rahasia) dilewati supaya
/// rahasia yang sudah tersimpan untuk koneksi itu tidak terhapus.
fn externalize_imported_secrets(
    rt: &tokio::runtime::Runtime,
    pool: &std::sync::Arc<sqlx::SqlitePool>,
    connection_id: i64,
    connection: &ConnectionConfig,
) {
    for (field, sql, value) in [
        (
            "password",
            "UPDATE connections SET password = ? WHERE id = ?",
            &connection.password,
        ),
        (
            "ssh_private_key",
            "UPDATE connections SET ssh_private_key = ? WHERE id = ?",
            &connection.ssh_private_key,
        ),
        (
            "ssh_password",
            "UPDATE connections SET ssh_password = ? WHERE id = ?",
            &connection.ssh_password,
        ),
    ] {
        if value.is_empty() {
            continue;
        }
        let stored = crate::secrets::store_or_keep(
            &crate::secrets::connection_secret_name(connection_id, field),
            value,
        );
        if &stored == value {
            continue;
        }
        let result = rt.block_on(async {
            sqlx::query(sql)
                .bind(stored)
                .bind(connection_id)
                .execute(pool.as_ref())
                .await
        });
        if let Err(e) = result {
            error!(
                "[RESTORE] Failed to store {} for connection {}: {}",
                field, connection_id, e
            );
        }
    }
}

/// Core headless export function that does not block on tokio runtime or mutate Tabular.
/// Fully thread-safe and safe to execute in a background thread.
pub fn export_all_data_payload(
    target_path: &Path,
    options: &ExportAllOptions,
    connections: &[ConnectionConfig],
    connection_folders: &[String],
    yaak_workspaces: &[crate::http_collection::HttpWorkspace],
    history_items: &[HistoryItem],
) -> Result<ExportSummary, ExportImportError> {
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let file = File::create(target_path)?;
    let mut zip = ZipWriter::new(file);
    let file_opts =
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut counts = ExportCounts::default();

    // 1. Export Connections and Connection Folders
    if options.include_connections {
        let conns_json = if options.include_secrets {
            serde_json::to_string_pretty(connections)?
        } else {
            let redacted: Vec<ConnectionConfig> =
                connections.iter().map(redact_connection_secrets).collect();
            serde_json::to_string_pretty(&redacted)?
        };
        zip.start_file("connections/connections.json", file_opts)?;
        zip.write_all(conns_json.as_bytes())?;
        counts.connections = connections.len();

        let folders_json = serde_json::to_string_pretty(connection_folders)?;
        zip.start_file("connections/folders.json", file_opts)?;
        zip.write_all(folders_json.as_bytes())?;
        counts.connection_folders = connection_folders.len();
    }

    // 2. Export Saved Queries
    if options.include_queries {
        let query_dir = crate::directory::get_query_dir();
        if query_dir.exists() {
            let count =
                add_directory_recursive(&mut zip, &query_dir, &query_dir, "queries", file_opts)?;
            counts.queries = count;
        }
    }

    // 3. Export HTTP API Collections & Workspaces
    if options.include_http_api {
        let http_dir = crate::directory::get_app_data_dir().join("http_collections");
        let mut exported_ids = std::collections::HashSet::new();

        if http_dir.exists() {
            let count = add_directory_recursive(
                &mut zip,
                &http_dir,
                &http_dir,
                "http_collections",
                file_opts,
            )?;
            counts.http_workspaces = count;
            if let Ok(entries) = std::fs::read_dir(&http_dir) {
                for e in entries.flatten() {
                    if let Some(stem) = e.path().file_stem().and_then(|s| s.to_str()) {
                        exported_ids.insert(stem.to_string());
                    }
                }
            }
        }

        // Also ensure in-memory workspaces that haven't hit disk are written
        for ws in yaak_workspaces {
            if !exported_ids.contains(&ws.id) {
                let zip_path = format!("http_collections/{}.json", ws.id);
                zip.start_file(&zip_path, file_opts)?;
                let json = serde_json::to_string_pretty(ws)?;
                zip.write_all(json.as_bytes())?;
                counts.http_workspaces += 1;
            }
        }
    }

    // 4. Export Query History (directly from in-memory history, zero deadlock risk)
    if options.include_history {
        let hist_json = serde_json::to_string_pretty(history_items)?;
        zip.start_file("history/history.json", file_opts)?;
        zip.write_all(hist_json.as_bytes())?;
        counts.history_items = history_items.len();
    }

    // 5. Write manifest.json
    let manifest = ExportAllManifest {
        version: "1.0".to_string(),
        app: "Tabular".to_string(),
        exported_at: chrono::Utc::now().to_rfc3339(),
        counts: counts.clone(),
        includes: ExportIncludes {
            connections: options.include_connections,
            queries: options.include_queries,
            http_api: options.include_http_api,
            history: options.include_history,
            secrets: options.include_connections && options.include_secrets,
        },
    };
    let manifest_json = serde_json::to_string_pretty(&manifest)?;
    zip.start_file("manifest.json", file_opts)?;
    zip.write_all(manifest_json.as_bytes())?;

    zip.finish()?;

    let file_size = std::fs::metadata(target_path).map(|m| m.len()).unwrap_or(0);

    info!(
        "📦 Export All Data completed: {} connections, {} folders, {} queries, {} HTTP workspaces, {} history items ({:.2} KB)",
        counts.connections,
        counts.connection_folders,
        counts.queries,
        counts.http_workspaces,
        counts.history_items,
        file_size as f64 / 1024.0
    );

    Ok(ExportSummary {
        connections_count: counts.connections,
        folders_count: counts.connection_folders,
        queries_count: counts.queries,
        http_workspaces_count: counts.http_workspaces,
        history_count: counts.history_items,
        zip_file_size: file_size,
        archive_path: target_path.to_path_buf(),
    })
}

/// Export all specified application data into a ZIP archive file at `target_path`.
pub fn export_all_data(
    tabular: &mut Tabular,
    target_path: &Path,
    options: &ExportAllOptions,
) -> Result<ExportSummary, ExportImportError> {
    export_all_data_payload(
        target_path,
        options,
        &tabular.connections,
        &tabular.connection_folders,
        &tabular.yaak_workspaces,
        &tabular.history_items,
    )
}

/// Inspect an archive without restoring it. Returns manifest metadata and item counts.
pub fn inspect_archive(archive_path: &Path) -> Result<ExportAllManifest, ExportImportError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)?;

    // Zip slip validation on inspection
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        if entry.enclosed_name().is_none() {
            return Err(ExportImportError::ZipSlip(entry.name()?.to_string()));
        }
    }

    // Check if manifest.json is present
    if let Ok(mut manifest_file) = archive.by_name("manifest.json") {
        let mut content = String::new();
        manifest_file.read_to_string(&mut content)?;
        if let Ok(manifest) = serde_json::from_str::<ExportAllManifest>(&content) {
            return Ok(manifest);
        }
    }

    // Synthesize manifest if manifest.json was missing or unparseable
    let mut counts = ExportCounts::default();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name()?.to_string();
        if name.starts_with("connections/connections.json") {
            // Count connections from JSON content
            let mut c = Vec::new();
            let mut reader = entry;
            let _ = reader.read_to_end(&mut c);
            if let Ok(conns) = serde_json::from_slice::<Vec<ConnectionConfig>>(&c) {
                counts.connections = conns.len();
            }
        } else if name.starts_with("connections/folders.json") {
            let mut c = Vec::new();
            let mut reader = entry;
            let _ = reader.read_to_end(&mut c);
            if let Ok(folders) = serde_json::from_slice::<Vec<String>>(&c) {
                counts.connection_folders = folders.len();
            }
        } else if name.starts_with("queries/") && name.ends_with(".sql") {
            counts.queries += 1;
        } else if name.starts_with("http_collections/") && name.ends_with(".json") {
            counts.http_workspaces += 1;
        } else if name.starts_with("history/history.json") {
            let mut c = Vec::new();
            let mut reader = entry;
            let _ = reader.read_to_end(&mut c);
            if let Ok(items) = serde_json::from_slice::<Vec<HistoryItem>>(&c) {
                counts.history_items = items.len();
            }
        }
    }

    Ok(ExportAllManifest {
        version: "1.0".to_string(),
        app: "Tabular".to_string(),
        exported_at: String::new(),
        counts: counts.clone(),
        includes: ExportIncludes {
            connections: counts.connections > 0 || counts.connection_folders > 0,
            queries: counts.queries > 0,
            http_api: counts.http_workspaces > 0,
            history: counts.history_items > 0,
            secrets: false,
        },
    })
}

/// Import and restore application data from a ZIP archive file at `archive_path`.
pub fn import_all_data(
    tabular: &mut Tabular,
    archive_path: &Path,
    options: &ImportAllOptions,
) -> Result<ImportSummary, ExportImportError> {
    log::debug!("[RESTORE] ========================================================");
    log::debug!(
        "[RESTORE] Starting import_all_data from: {}",
        archive_path.display()
    );
    log::debug!(
        "[RESTORE] Options: include_connections={}, include_queries={}, include_http_api={}, include_history={}, strategy={:?}",
        options.include_connections,
        options.include_queries,
        options.include_http_api,
        options.include_history,
        options.conflict_strategy
    );
    info!(
        "[RESTORE] Starting import_all_data from: {} (strategy={:?})",
        archive_path.display(),
        options.conflict_strategy
    );

    let file = match File::open(archive_path) {
        Ok(f) => f,
        Err(e) => {
            log::debug!(
                "[RESTORE] ❌ Failed to open archive file '{}': {}",
                archive_path.display(),
                e
            );
            error!(
                "[RESTORE] Failed to open archive file '{}': {}",
                archive_path.display(),
                e
            );
            return Err(ExportImportError::Io(e));
        }
    };

    let mut archive = match ZipArchive::new(file) {
        Ok(a) => {
            log::debug!(
                "[RESTORE] ZIP archive opened successfully. Total entries: {}",
                a.len()
            );
            a
        }
        Err(e) => {
            log::debug!(
                "[RESTORE] ❌ Failed to parse ZIP archive '{}': {}",
                archive_path.display(),
                e
            );
            error!(
                "[RESTORE] Failed to parse ZIP archive '{}': {}",
                archive_path.display(),
                e
            );
            return Err(ExportImportError::Zip(e));
        }
    };

    // Zip slip verification
    log::debug!("[RESTORE] Verifying archive entries against zip slip path traversal...");
    for i in 0..archive.len() {
        let entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(e) => {
                log::debug!(
                    "[RESTORE] ❌ Failed to read entry index {} from ZIP: {}",
                    i,
                    e
                );
                return Err(ExportImportError::Zip(e));
            }
        };
        if entry.enclosed_name().is_none() {
            let name = entry.name()?.to_string();
            log::debug!(
                "[RESTORE] ❌ Potential zip slip detected on entry: '{}'",
                name
            );
            error!("[RESTORE] Potential zip slip detected on entry: '{}'", name);
            return Err(ExportImportError::ZipSlip(name));
        }
    }
    log::debug!("[RESTORE] ✅ Zip slip verification passed for all entries.");

    let mut summary = ImportSummary::default();
    let mut old_id_to_new_id: HashMap<i64, i64> = HashMap::new();
    let mut name_to_new_id: HashMap<String, i64> = HashMap::new();

    let rt = tabular.get_runtime();
    let pool_opt = if options.include_connections || options.include_history {
        log::debug!("[RESTORE] Database pool required. Requesting pool via ensure_db_pool()...");
        match tabular.ensure_db_pool() {
            Ok(pool) => {
                log::debug!("[RESTORE] ✅ Database pool successfully acquired.");
                info!("[RESTORE] Database pool successfully acquired.");
                Some(pool)
            }
            Err(e) => {
                log::debug!("[RESTORE] ❌ Failed to acquire database pool: {}", e);
                error!("[RESTORE] Failed to acquire database pool: {}", e);
                return Err(ExportImportError::NoDatabasePool(e));
            }
        }
    } else {
        log::debug!("[RESTORE] Database pool not required (connections and history not selected).");
        None
    };

    // ── 1. Restore Connections & Folders ──
    if options.include_connections {
        let pool = pool_opt.as_ref().ok_or_else(|| {
            ExportImportError::NoDatabasePool(
                "Database pool missing for connections restore".to_string(),
            )
        })?;

        log::debug!("[RESTORE] ── Step 1: Restoring Connections & Folders ──");
        let mut preserved_secrets: HashMap<String, ConnectionConfig> = HashMap::new();
        if options.conflict_strategy == ConflictStrategy::CleanRestore {
            log::debug!("[RESTORE] CleanRestore: Clearing existing connection and cache tables...");
            rt.block_on(async {
                let delete_queries = [
                    "DELETE FROM connection_folders",
                    "DELETE FROM database_cache",
                    "DELETE FROM table_cache",
                    "DELETE FROM column_cache",
                    "DELETE FROM row_cache",
                    "DELETE FROM index_cache",
                    "DELETE FROM partition_cache",
                    "DELETE FROM foreign_key_cache",
                    "DELETE FROM connection_sync_cache",
                    "DELETE FROM connections",
                ];
                for q in delete_queries {
                    if let Err(e) = sqlx::query(q).execute(pool.as_ref()).await {
                        log::debug!("[RESTORE] ⚠️ Warning: Failed to execute '{}': {}", q, e);
                        warn!("[RESTORE] Failed to execute '{}': {}", q, e);
                        summary
                            .errors
                            .push(format!("Failed to execute '{}': {}", q, e));
                    }
                }
            });
            // Arsip tanpa rahasia: simpan rahasia koneksi yang ada (di memori
            // sudah berupa nilai asli) supaya koneksi bernama sama tidak
            // kehilangan password setelah tabelnya dikosongkan.
            for existing in &tabular.connections {
                preserved_secrets.insert(existing.name.clone(), existing.clone());
            }
            tabular.connection_folders.clear();
            tabular.connections.clear();
            tabular.connection_pools.clear();
            // Id koneksi berubah: memo FK lama tidak berlaku lagi.
            crate::cache_data::invalidate_foreign_key_memo_all();
            log::debug!("[RESTORE] CleanRestore: Completed clearing tables and in-memory caches.");
        }

        // Restore Folders
        match archive.by_name("connections/folders.json") {
            Ok(mut entry) => {
                let mut content = Vec::new();
                if let Err(e) = entry.read_to_end(&mut content) {
                    log::debug!(
                        "[RESTORE] ⚠️ Failed reading 'connections/folders.json': {}",
                        e
                    );
                } else {
                    match serde_json::from_slice::<Vec<String>>(&content) {
                        Ok(folders) => {
                            log::debug!("[RESTORE] Restoring {} folders...", folders.len());
                            for folder in folders {
                                let folder_clone = folder.clone();
                                let pool_clone = pool.clone();
                                let ok = rt.block_on(async {
                                    sqlx::query("INSERT OR IGNORE INTO connection_folders (path) VALUES (?)")
                                        .bind(&folder_clone)
                                        .execute(pool_clone.as_ref())
                                        .await
                                })
                                .is_ok();

                                if ok && !tabular.connection_folders.contains(&folder) {
                                    tabular.connection_folders.push(folder);
                                }
                                summary.folders_restored += 1;
                            }
                            log::debug!(
                                "[RESTORE] Restored {} folders successfully.",
                                summary.folders_restored
                            );
                        }
                        Err(e) => {
                            log::debug!(
                                "[RESTORE] ❌ Failed to parse 'connections/folders.json': {}",
                                e
                            );
                            error!(
                                "[RESTORE] Failed to parse 'connections/folders.json': {}",
                                e
                            );
                            summary
                                .errors
                                .push(format!("Failed to parse 'connections/folders.json': {}", e));
                        }
                    }
                }
            }
            Err(_) => {
                log::debug!("[RESTORE] Note: 'connections/folders.json' not found in archive.");
            }
        }

        // Restore Connections
        match archive.by_name("connections/connections.json") {
            Ok(mut entry) => {
                let mut content = Vec::new();
                if let Err(e) = entry.read_to_end(&mut content) {
                    log::debug!(
                        "[RESTORE] ❌ Failed reading 'connections/connections.json': {}",
                        e
                    );
                    error!(
                        "[RESTORE] Failed reading 'connections/connections.json': {}",
                        e
                    );
                    summary.errors.push(format!(
                        "Failed reading 'connections/connections.json': {}",
                        e
                    ));
                } else {
                    match serde_json::from_slice::<Vec<ConnectionConfig>>(&content) {
                        Ok(conns) => {
                            log::debug!(
                                "[RESTORE] Parsed {} connections from 'connections/connections.json'",
                                conns.len()
                            );
                            for conn in conns {
                                let preserved = preserved_secrets.get(&conn.name);
                                let conn = fill_missing_secrets(conn, preserved);
                                let old_id = conn.id;
                                let conn_name = conn.name.clone();

                                // Check if connection with this name already exists in database
                                let pool_clone = pool.clone();
                                let check_name = conn_name.clone();
                                let existing_id: Option<i64> = rt.block_on(async {
                                    sqlx::query_scalar::<_, i64>(
                                        "SELECT id FROM connections WHERE name = ?",
                                    )
                                    .bind(&check_name)
                                    .fetch_optional(pool_clone.as_ref())
                                    .await
                                    .unwrap_or(None)
                                });

                                match (options.conflict_strategy, existing_id) {
                                    (ConflictStrategy::MergeKeepExisting, Some(eid)) => {
                                        log::debug!(
                                            "[RESTORE] Connection '{}' already exists (id={}). Keeping existing.",
                                            conn_name,
                                            eid
                                        );
                                        if let Some(oid) = old_id {
                                            old_id_to_new_id.insert(oid, eid);
                                        }
                                        name_to_new_id.insert(conn_name, eid);
                                    }
                                    (ConflictStrategy::MergeOverwrite, Some(eid)) => {
                                        log::debug!(
                                            "[RESTORE] Connection '{}' exists (id={}). Overwriting...",
                                            conn_name,
                                            eid
                                        );
                                        let pool_clone = pool.clone();
                                        let conn_clone = conn.clone();
                                        let update_res = rt.block_on(async {
                                            sqlx::query(
                                                // Rahasia yang kosong di arsip (export tanpa rahasia) tidak menimpa nilai yang sudah tersimpan.
                                                "UPDATE connections SET host = ?, port = ?, username = ?, password = CASE WHEN ? = '' THEN password ELSE ? END, database_name = ?, connection_type = ?, folder = ?, ssh_enabled = ?, ssh_host = ?, ssh_port = ?, ssh_username = ?, ssh_auth_method = ?, ssh_private_key = CASE WHEN ? = '' THEN ssh_private_key ELSE ? END, ssh_password = CASE WHEN ? = '' THEN ssh_password ELSE ? END, ssh_accept_unknown_host_keys = ?, custom_views = ?, replication_master_id = ?, ssh_jump_host = ?, ssl_enabled = ?, ssl_ca_cert = ?, ssl_client_cert = ?, ssl_client_key = CASE WHEN ? = '' THEN ssl_client_key ELSE ? END, ssl_key_passphrase = CASE WHEN ? = '' THEN ssl_key_passphrase ELSE ? END, ssl_verify_server = ? WHERE id = ?"
                                            )
                                            .bind(conn_clone.host)
                                            .bind(conn_clone.port)
                                            .bind(conn_clone.username)
                                            .bind(&conn_clone.password)
                                            .bind(&conn_clone.password)
                                            .bind(conn_clone.database)
                                            .bind(conn_clone.connection_type.as_db_str().into_owned())
                                            .bind(conn_clone.folder)
                                            .bind(if conn_clone.ssh_enabled { 1 } else { 0 })
                                            .bind(conn_clone.ssh_host)
                                            .bind(conn_clone.ssh_port)
                                            .bind(conn_clone.ssh_username)
                                            .bind(conn_clone.ssh_auth_method.as_db_value())
                                            .bind(&conn_clone.ssh_private_key)
                                            .bind(&conn_clone.ssh_private_key)
                                            .bind(&conn_clone.ssh_password)
                                            .bind(&conn_clone.ssh_password)
                                            .bind(if conn_clone.ssh_accept_unknown_host_keys { 1 } else { 0 })
                                            .bind(serde_json::to_string(&conn_clone.custom_views).unwrap_or_else(|_| "[]".to_string()))
                                            .bind(conn_clone.replication_master_id)
                                            .bind(conn_clone.ssh_jump_host)
                                            .bind(if conn_clone.ssl_enabled { 1 } else { 0 })
                                            .bind(conn_clone.ssl_ca_cert)
                                            .bind(conn_clone.ssl_client_cert)
                                            .bind(&conn_clone.ssl_client_key)
                                            .bind(&conn_clone.ssl_client_key)
                                            .bind(&conn_clone.ssl_key_passphrase)
                                            .bind(&conn_clone.ssl_key_passphrase)
                                            .bind(if conn_clone.ssl_verify_server { 1 } else { 0 })
                                            .bind(eid)
                                            .execute(pool_clone.as_ref())
                                            .await
                                        });

                                        match update_res {
                                            Ok(_) => {
                                                externalize_imported_secrets(&rt, pool, eid, &conn);

                                                if let Some(oid) = old_id {
                                                    old_id_to_new_id.insert(oid, eid);
                                                }
                                                name_to_new_id.insert(conn_name, eid);
                                                summary.connections_restored += 1;
                                                log::debug!(
                                                    "[RESTORE] ✅ Connection '{}' updated (id={}).",
                                                    conn.name,
                                                    eid
                                                );
                                            }
                                            Err(e) => {
                                                log::debug!(
                                                    "[RESTORE] ❌ Failed to update connection '{}' (id={}): {}",
                                                    conn_name,
                                                    eid,
                                                    e
                                                );
                                                error!(
                                                    "[RESTORE] Failed to update connection '{}' (id={}): {}",
                                                    conn_name, eid, e
                                                );
                                                summary.errors.push(format!(
                                                    "Failed to update connection '{}' (id={}): {}",
                                                    conn_name, eid, e
                                                ));
                                            }
                                        }
                                    }
                                    _ => {
                                        // Insert as a new connection
                                        let pool_clone = pool.clone();
                                        let conn_clone = conn.clone();
                                        let insert_result = rt.block_on(async {
                                            sqlx::query(
                                                "INSERT INTO connections (name, host, port, username, password, database_name, connection_type, folder, ssh_enabled, ssh_host, ssh_port, ssh_username, ssh_auth_method, ssh_private_key, ssh_password, ssh_accept_unknown_host_keys, custom_views, replication_master_id, ssh_jump_host, ssl_enabled, ssl_ca_cert, ssl_client_cert, ssl_client_key, ssl_key_passphrase, ssl_verify_server) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"
                                            )
                                            .bind(&conn_clone.name)
                                            .bind(conn_clone.host)
                                            .bind(conn_clone.port)
                                            .bind(conn_clone.username)
                                            .bind(&conn_clone.password)
                                            .bind(conn_clone.database)
                                            .bind(conn_clone.connection_type.as_db_str().into_owned())
                                            .bind(conn_clone.folder)
                                            .bind(if conn_clone.ssh_enabled { 1 } else { 0 })
                                            .bind(conn_clone.ssh_host)
                                            .bind(conn_clone.ssh_port)
                                            .bind(conn_clone.ssh_username)
                                            .bind(conn_clone.ssh_auth_method.as_db_value())
                                            .bind(&conn_clone.ssh_private_key)
                                            .bind(&conn_clone.ssh_password)
                                            .bind(if conn_clone.ssh_accept_unknown_host_keys { 1 } else { 0 })
                                            .bind(serde_json::to_string(&conn_clone.custom_views).unwrap_or_else(|_| "[]".to_string()))
                                            .bind(conn_clone.replication_master_id)
                                            .bind(conn_clone.ssh_jump_host)
                                            .bind(if conn_clone.ssl_enabled { 1 } else { 0 })
                                            .bind(conn_clone.ssl_ca_cert)
                                            .bind(conn_clone.ssl_client_cert)
                                            .bind(conn_clone.ssl_client_key)
                                            .bind(conn_clone.ssl_key_passphrase)
                                            .bind(if conn_clone.ssl_verify_server { 1 } else { 0 })
                                            .execute(pool_clone.as_ref())
                                            .await
                                        });

                                        match insert_result {
                                            Ok(res) => {
                                                let new_id = res.last_insert_rowid();
                                                crate::sidebar_database::externalize_connection_secrets(
                                                    &rt,
                                                    pool,
                                                    new_id,
                                                    &conn.password,
                                                    &conn.ssh_private_key,
                                                    &conn.ssh_password,
                                                );

                                                if let Some(oid) = old_id {
                                                    old_id_to_new_id.insert(oid, new_id);
                                                }
                                                name_to_new_id.insert(conn_name.clone(), new_id);
                                                summary.connections_restored += 1;
                                                log::debug!(
                                                    "[RESTORE] ✅ Connection '{}' inserted with new id={}.",
                                                    conn_name,
                                                    new_id
                                                );
                                            }
                                            Err(e) => {
                                                log::debug!(
                                                    "[RESTORE] ❌ Failed to insert connection '{}': {}",
                                                    conn_name,
                                                    e
                                                );
                                                error!(
                                                    "[RESTORE] Failed to insert connection '{}': {}",
                                                    conn_name, e
                                                );
                                                summary.errors.push(format!(
                                                    "Failed to insert connection '{}': {}",
                                                    conn_name, e
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                            log::debug!(
                                "[RESTORE] Step 1 finished. Restored {} connections.",
                                summary.connections_restored
                            );
                        }
                        Err(e) => {
                            log::debug!(
                                "[RESTORE] ❌ Failed to parse 'connections/connections.json': {}",
                                e
                            );
                            error!(
                                "[RESTORE] Failed to parse 'connections/connections.json': {}",
                                e
                            );
                            summary.errors.push(format!(
                                "Failed to parse 'connections/connections.json': {}",
                                e
                            ));
                        }
                    }
                }
            }
            Err(_) => {
                log::debug!("[RESTORE] Note: 'connections/connections.json' not found in archive.");
            }
        }
    }

    // ── 2. Restore Saved Queries ──
    if options.include_queries {
        let query_dir = crate::directory::get_query_dir();
        log::debug!(
            "[RESTORE] ── Step 2: Restoring Saved Queries to '{}' ──",
            query_dir.display()
        );
        if let Err(e) = std::fs::create_dir_all(&query_dir) {
            log::debug!(
                "[RESTORE] ❌ Failed to create queries directory '{}': {}",
                query_dir.display(),
                e
            );
            error!(
                "[RESTORE] Failed to create queries directory '{}': {}",
                query_dir.display(),
                e
            );
            return Err(ExportImportError::Io(e));
        }

        if options.conflict_strategy == ConflictStrategy::CleanRestore {
            log::debug!(
                "[RESTORE] CleanRestore: Clearing existing contents of '{}'...",
                query_dir.display()
            );
            let _ = clear_directory_contents(&query_dir);
        }

        for i in 0..archive.len() {
            let mut entry = match archive.by_index(i) {
                Ok(e) => e,
                Err(e) => {
                    log::debug!(
                        "[RESTORE] ❌ Failed to read query entry at index {}: {}",
                        i,
                        e
                    );
                    return Err(ExportImportError::Zip(e));
                }
            };
            let name = entry.name()?.to_string();

            if let Some(rel) = name.strip_prefix("queries/") {
                if rel.is_empty() {
                    continue;
                }
                let target = query_dir.join(rel);

                // Zip slip defense
                if !target.starts_with(&query_dir) {
                    log::debug!("[RESTORE] ❌ Zip slip detected for query path: {}", name);
                    return Err(ExportImportError::ZipSlip(name));
                }

                if entry.is_dir() || name.ends_with('/') {
                    let _ = std::fs::create_dir_all(&target);
                } else {
                    if options.conflict_strategy == ConflictStrategy::MergeKeepExisting
                        && target.exists()
                    {
                        log::debug!(
                            "[RESTORE] Query '{}' exists. Skipping (MergeKeepExisting).",
                            rel
                        );
                        continue;
                    }
                    if let Some(parent) = target.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match File::create(&target) {
                        Ok(mut out) => {
                            if let Err(e) = std::io::copy(&mut entry, &mut out) {
                                log::debug!(
                                    "[RESTORE] ❌ Failed writing query file '{}': {}",
                                    target.display(),
                                    e
                                );
                                return Err(ExportImportError::Io(e));
                            }
                            summary.queries_restored += 1;
                        }
                        Err(e) => {
                            log::debug!(
                                "[RESTORE] ❌ Failed creating query file '{}': {}",
                                target.display(),
                                e
                            );
                            return Err(ExportImportError::Io(e));
                        }
                    }
                }
            }
        }
        log::debug!(
            "[RESTORE] Step 2 finished. Restored {} query files.",
            summary.queries_restored
        );
    }

    // ── 3. Restore HTTP API Collections ──
    if options.include_http_api {
        let http_dir = crate::directory::get_app_data_dir().join("http_collections");
        log::debug!(
            "[RESTORE] ── Step 3: Restoring HTTP API Collections to '{}' ──",
            http_dir.display()
        );
        if let Err(e) = std::fs::create_dir_all(&http_dir) {
            log::debug!(
                "[RESTORE] ❌ Failed creating http_collections directory '{}': {}",
                http_dir.display(),
                e
            );
            error!(
                "[RESTORE] Failed creating http_collections directory '{}': {}",
                http_dir.display(),
                e
            );
            return Err(ExportImportError::Io(e));
        }

        if options.conflict_strategy == ConflictStrategy::CleanRestore {
            log::debug!("[RESTORE] CleanRestore: Clearing existing http_collections directory...");
            let _ = clear_directory_contents(&http_dir);
        }

        for i in 0..archive.len() {
            let mut entry = match archive.by_index(i) {
                Ok(e) => e,
                Err(e) => {
                    log::debug!(
                        "[RESTORE] ❌ Failed reading http entry at index {}: {}",
                        i,
                        e
                    );
                    return Err(ExportImportError::Zip(e));
                }
            };
            let name = entry.name()?.to_string();

            if let Some(rel) = name.strip_prefix("http_collections/") {
                if rel.is_empty() {
                    continue;
                }
                let target = http_dir.join(rel);

                // Zip slip defense
                if !target.starts_with(&http_dir) {
                    log::debug!(
                        "[RESTORE] ❌ Zip slip detected for http_collections path: {}",
                        name
                    );
                    return Err(ExportImportError::ZipSlip(name));
                }

                if entry.is_dir() || name.ends_with('/') {
                    let _ = std::fs::create_dir_all(&target);
                } else {
                    if options.conflict_strategy == ConflictStrategy::MergeKeepExisting
                        && target.exists()
                    {
                        log::debug!(
                            "[RESTORE] HTTP collection '{}' exists. Skipping (MergeKeepExisting).",
                            rel
                        );
                        continue;
                    }
                    if let Some(parent) = target.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    match File::create(&target) {
                        Ok(mut out) => {
                            if let Err(e) = std::io::copy(&mut entry, &mut out) {
                                log::debug!(
                                    "[RESTORE] ❌ Failed writing HTTP collection '{}': {}",
                                    target.display(),
                                    e
                                );
                                return Err(ExportImportError::Io(e));
                            }
                            summary.http_workspaces_restored += 1;
                        }
                        Err(e) => {
                            log::debug!(
                                "[RESTORE] ❌ Failed creating HTTP collection file '{}': {}",
                                target.display(),
                                e
                            );
                            return Err(ExportImportError::Io(e));
                        }
                    }
                }
            }
        }
        log::debug!(
            "[RESTORE] Step 3 finished. Restored {} HTTP collection files.",
            summary.http_workspaces_restored
        );
    }

    // ── 4. Restore History ──
    if options.include_history {
        let pool = pool_opt.as_ref().ok_or_else(|| {
            ExportImportError::NoDatabasePool(
                "Database pool missing for history restore".to_string(),
            )
        })?;

        log::debug!("[RESTORE] ── Step 4: Restoring Query History ──");
        if options.conflict_strategy == ConflictStrategy::CleanRestore {
            log::debug!("[RESTORE] CleanRestore: Clearing query_history table...");
            let res = rt.block_on(async {
                sqlx::query("DELETE FROM query_history")
                    .execute(pool.as_ref())
                    .await
            });
            if let Err(e) = res {
                log::debug!("[RESTORE] ⚠️ Warning: Failed to clear query_history: {}", e);
            }
            tabular.history_items.clear();
        }

        match archive.by_name("history/history.json") {
            Ok(mut entry) => {
                let mut content = Vec::new();
                if let Err(e) = entry.read_to_end(&mut content) {
                    log::debug!("[RESTORE] ❌ Failed reading 'history/history.json': {}", e);
                } else {
                    match serde_json::from_slice::<Vec<HistoryItem>>(&content) {
                        Ok(items) => {
                            log::debug!(
                                "[RESTORE] Parsed {} history items from archive.",
                                items.len()
                            );
                            // Fallback connection if needed to satisfy foreign keys
                            let default_conn_id: Option<i64> = rt.block_on(async {
                                sqlx::query_scalar::<_, i64>("SELECT id FROM connections LIMIT 1")
                                    .fetch_optional(pool.as_ref())
                                    .await
                                    .unwrap_or(None)
                            });
                            log::debug!(
                                "[RESTORE] Fallback connection ID for history: {:?}",
                                default_conn_id
                            );

                            for item in items {
                                let target_conn_id = old_id_to_new_id
                                    .get(&item.connection_id)
                                    .copied()
                                    .or_else(|| name_to_new_id.get(&item.connection_name).copied())
                                    .or_else(|| {
                                        let pool_clone = pool.clone();
                                        let cname = item.connection_name.clone();
                                        rt.block_on(async {
                                            sqlx::query_scalar::<_, i64>(
                                                "SELECT id FROM connections WHERE name = ?",
                                            )
                                            .bind(&cname)
                                            .fetch_optional(pool_clone.as_ref())
                                            .await
                                            .unwrap_or(None)
                                        })
                                    })
                                    .or_else(|| {
                                        let pool_clone = pool.clone();
                                        let cid = item.connection_id;
                                        rt.block_on(async {
                                            sqlx::query_scalar::<_, i64>(
                                                "SELECT id FROM connections WHERE id = ?",
                                            )
                                            .bind(cid)
                                            .fetch_optional(pool_clone.as_ref())
                                            .await
                                            .unwrap_or(None)
                                        })
                                    })
                                    .or(default_conn_id);

                                if let Some(resolved_conn_id) = target_conn_id {
                                    let pool_clone = pool.clone();
                                    let qtext = item.query.clone();
                                    let cname = item.connection_name.clone();
                                    let exec_at = item.executed_at.clone();

                                    let res = rt.block_on(async {
                                        sqlx::query(
                                            "INSERT INTO query_history (query_text, connection_id, connection_name, executed_at) VALUES (?, ?, ?, ?)"
                                        )
                                        .bind(&qtext)
                                        .bind(resolved_conn_id)
                                        .bind(&cname)
                                        .bind(&exec_at)
                                        .execute(pool_clone.as_ref())
                                        .await
                                    });

                                    match res {
                                        Ok(_) => summary.history_restored += 1,
                                        Err(e) => {
                                            log::debug!(
                                                "[RESTORE] ⚠️ Warning: Failed to insert history item: {}",
                                                e
                                            );
                                        }
                                    }
                                }
                            }
                            log::debug!(
                                "[RESTORE] Step 4 finished. Restored {} history items.",
                                summary.history_restored
                            );
                        }
                        Err(e) => {
                            log::debug!(
                                "[RESTORE] ❌ Failed to parse 'history/history.json': {}",
                                e
                            );
                            error!("[RESTORE] Failed to parse 'history/history.json': {}", e);
                            summary
                                .errors
                                .push(format!("Failed to parse 'history/history.json': {}", e));
                        }
                    }
                }
            }
            Err(_) => {
                log::debug!("[RESTORE] Note: 'history/history.json' not found in archive.");
            }
        }
    }

    // ── 5. Reload Application State ──
    log::debug!("[RESTORE] ── Step 5: Reloading Application State from DB & Disk ──");
    crate::sidebar_database::load_connections(tabular);
    crate::sidebar_database::load_connection_folders(tabular);
    crate::sidebar_query::load_queries_from_directory(tabular);
    tabular.yaak_workspaces = crate::http_collection::load_workspaces();
    crate::sidebar_history::load_query_history(tabular);
    tabular.needs_refresh = true;

    log::debug!("[RESTORE] ========================================================");
    log::debug!(
        "[RESTORE] ✅ RESTORE COMPLETED SUCCESSFULLY:\n          • Connections: {}\n          • Folders: {}\n          • Queries: {}\n          • HTTP Workspaces: {}\n          • History: {}",
        summary.connections_restored,
        summary.folders_restored,
        summary.queries_restored,
        summary.http_workspaces_restored,
        summary.history_restored
    );
    log::debug!("[RESTORE] ========================================================");

    info!(
        "📥 Import All Data restored: {} connections, {} folders, {} queries, {} HTTP workspaces, {} history items",
        summary.connections_restored,
        summary.folders_restored,
        summary.queries_restored,
        summary.http_workspaces_restored,
        summary.history_restored
    );

    Ok(summary)
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use zip::ZipArchive;
    use zip::write::SimpleFileOptions;

    fn secret_conn(name: &str) -> ConnectionConfig {
        let mut plugin_options = std::collections::BTreeMap::new();
        plugin_options.insert("api_token".to_string(), "tok-123".to_string());
        plugin_options.insert("region".to_string(), "ap-southeast-3".to_string());
        ConnectionConfig {
            id: Some(7),
            name: name.to_string(),
            host: "db.internal".to_string(),
            port: "5432".to_string(),
            username: "app".to_string(),
            password: "hunter2-db".to_string(),
            database: "prod".to_string(),
            connection_type: crate::models::enums::DatabaseType::PostgreSQL,
            folder: None,
            ssh_enabled: true,
            ssh_host: "bastion".to_string(),
            ssh_port: "22".to_string(),
            ssh_username: "ops".to_string(),
            ssh_auth_method: crate::models::enums::SshAuthMethod::Key,
            ssh_private_key: "-----BEGIN OPENSSH PRIVATE KEY-----".to_string(),
            ssh_password: "hunter2-ssh".to_string(),
            ssh_accept_unknown_host_keys: false,
            ssh_jump_host: String::new(),
            ssl_enabled: true,
            ssl_ca_cert: "/etc/ssl/ca.pem".to_string(),
            ssl_client_cert: "/etc/ssl/client.pem".to_string(),
            ssl_client_key: "-----BEGIN PRIVATE KEY-----".to_string(),
            ssl_key_passphrase: "hunter2-tls".to_string(),
            ssl_verify_server: true,
            custom_views: Vec::new(),
            replication_master_id: None,
            plugin_options,
            ssh_profile_id: None,
            credential_profile_id: None,
            password_command: String::new(),
            tunnel_command: String::new(),
        }
    }

    const SECRET_MARKERS: &[&str] = &[
        "hunter2-db",
        "hunter2-ssh",
        "hunter2-tls",
        "BEGIN OPENSSH PRIVATE KEY",
        "BEGIN PRIVATE KEY",
        "tok-123",
    ];

    fn read_archive_connections(path: &Path) -> String {
        let mut archive = ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut entry = archive.by_name("connections/connections.json").unwrap();
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        content
    }

    #[test]
    fn redaction_clears_secrets_and_keeps_everything_else() {
        let original = secret_conn("Prod");
        let redacted = redact_connection_secrets(&original);
        assert!(redacted.password.is_empty());
        assert!(redacted.ssh_password.is_empty());
        assert!(redacted.ssh_private_key.is_empty());
        assert!(redacted.ssl_client_key.is_empty());
        assert!(redacted.ssl_key_passphrase.is_empty());
        assert_eq!(
            redacted.plugin_options.get("api_token").map(String::as_str),
            Some("")
        );
        assert_eq!(
            redacted.plugin_options.get("region").map(String::as_str),
            Some("ap-southeast-3")
        );
        // Bukan rahasia: tetap utuh supaya koneksi bisa dipakai lagi setelah
        // user mengisi password.
        assert_eq!(redacted.host, original.host);
        assert_eq!(redacted.username, original.username);
        assert_eq!(redacted.ssh_host, original.ssh_host);
        assert_eq!(redacted.ssl_ca_cert, original.ssl_ca_cert);
        assert_eq!(redacted.ssl_client_cert, original.ssl_client_cert);
        // Aslinya tidak berubah.
        assert_eq!(original.password, "hunter2-db");
    }

    #[test]
    fn export_strips_secrets_by_default() {
        let dir = std::env::temp_dir().join(format!(
            "tabular_export_secrets_default_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("export.zip");
        let options = ExportAllOptions {
            include_queries: false,
            include_http_api: false,
            include_history: false,
            ..Default::default()
        };
        assert!(!options.include_secrets, "secrets must be opt-in");
        export_all_data_payload(&zip_path, &options, &[secret_conn("Prod")], &[], &[], &[])
            .unwrap();

        let json = read_archive_connections(&zip_path);
        for marker in SECRET_MARKERS {
            assert!(!json.contains(marker), "archive leaks secret: {marker}");
        }
        assert!(json.contains("db.internal"));
        assert!(!inspect_archive(&zip_path).unwrap().includes.secrets);

        // Arsip tanpa rahasia tetap bisa di-parse oleh importer.
        let parsed: Vec<ConnectionConfig> = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Prod");
        assert!(parsed[0].password.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_includes_secrets_only_when_requested() {
        let dir = std::env::temp_dir().join(format!(
            "tabular_export_secrets_optin_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zip_path = dir.join("export.zip");
        let options = ExportAllOptions {
            include_queries: false,
            include_http_api: false,
            include_history: false,
            include_secrets: true,
            ..Default::default()
        };
        export_all_data_payload(&zip_path, &options, &[secret_conn("Prod")], &[], &[], &[])
            .unwrap();
        let json = read_archive_connections(&zip_path);
        assert!(json.contains("hunter2-db"));
        assert!(inspect_archive(&zip_path).unwrap().includes.secrets);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_tolerates_connections_without_secret_fields() {
        // Arsip dari versi yang sama sekali tidak menulis field rahasia TLS.
        let json = r#"[{"id":1,"name":"Old","host":"h","port":"1","username":"u","password":"","database":"d","connection_type":"PostgreSQL","folder":null,"ssh_enabled":false,"ssh_host":"","ssh_port":"22","ssh_username":"","ssh_auth_method":"Key","ssh_private_key":"","ssh_password":"","ssh_accept_unknown_host_keys":false}]"#;
        let parsed: Vec<ConnectionConfig> = serde_json::from_str(json).unwrap();
        assert!(parsed[0].ssl_client_key.is_empty());
        assert!(parsed[0].ssl_key_passphrase.is_empty());
    }

    #[test]
    fn missing_secrets_are_filled_from_the_existing_connection() {
        let existing = secret_conn("Prod");
        let imported = redact_connection_secrets(&existing);
        let merged = fill_missing_secrets(imported.clone(), Some(&existing));
        assert_eq!(merged.password, "hunter2-db");
        assert_eq!(merged.ssh_password, "hunter2-ssh");
        assert_eq!(merged.ssl_key_passphrase, "hunter2-tls");

        // Rahasia yang ADA di arsip menang atas yang lama.
        let mut with_secret = imported.clone();
        with_secret.password = "from-archive".to_string();
        assert_eq!(
            fill_missing_secrets(with_secret, Some(&existing)).password,
            "from-archive"
        );
        // Tanpa koneksi lama, tidak ada yang diisi.
        assert!(fill_missing_secrets(imported, None).password.is_empty());
    }

    #[test]
    fn test_zip_options() {
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(&mut buf);
        writer.start_file("test.txt", options).unwrap();
        writer.write_all(b"hello world").unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn test_zip_slip_detection_in_archive() {
        let mut buf = std::io::Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(&mut buf);
        let opts = SimpleFileOptions::default();

        // Write normal file
        writer.start_file("manifest.json", opts).unwrap();
        writer.write_all(b"{}").unwrap();
        writer.finish().unwrap();

        // Check inspection of normal file
        let mut archive = ZipArchive::new(buf).unwrap();
        assert!(archive.by_name("manifest.json").is_ok());
        assert!(
            archive
                .by_name("manifest.json")
                .unwrap()
                .enclosed_name()
                .is_some()
        );
    }

    #[test]
    fn test_conflict_strategy_labels() {
        let keep = ConflictStrategy::MergeKeepExisting;
        let overwrite = ConflictStrategy::MergeOverwrite;
        let clean = ConflictStrategy::CleanRestore;

        assert_eq!(keep.display_name(), "Merge (Keep Existing)");
        assert_eq!(overwrite.display_name(), "Merge (Overwrite Existing)");
        assert_eq!(clean.display_name(), "Clean Restore (Replace All)");

        assert!(!keep.description().is_empty());
        assert!(!overwrite.description().is_empty());
        assert!(!clean.description().is_empty());
    }

    #[test]
    fn test_manifest_serialization() {
        let manifest = ExportAllManifest {
            version: "1.0".to_string(),
            app: "Tabular".to_string(),
            exported_at: "2026-09-09T14:30:00Z".to_string(),
            counts: ExportCounts {
                connections: 3,
                connection_folders: 1,
                queries: 5,
                http_workspaces: 2,
                history_items: 20,
            },
            includes: ExportIncludes {
                connections: true,
                queries: true,
                http_api: true,
                history: true,
                secrets: false,
            },
        };

        let json = serde_json::to_string_pretty(&manifest).unwrap();
        let deserialized: ExportAllManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.version, "1.0");
        assert_eq!(deserialized.app, "Tabular");
        assert_eq!(deserialized.counts.connections, 3);
        assert_eq!(deserialized.counts.queries, 5);
        assert!(deserialized.includes.connections);
        assert!(deserialized.includes.queries);
    }

    #[test]
    fn test_archive_creation_and_inspection() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_path = temp_dir.join("test_export.zip");

        // Create a test ZIP archive
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

            let manifest = ExportAllManifest {
                version: "1.0".to_string(),
                app: "Tabular".to_string(),
                exported_at: "2026-09-09T14:30:00Z".to_string(),
                counts: ExportCounts {
                    connections: 2,
                    connection_folders: 1,
                    queries: 1,
                    http_workspaces: 1,
                    history_items: 3,
                },
                includes: ExportIncludes {
                    connections: true,
                    queries: true,
                    http_api: true,
                    history: true,
                    secrets: false,
                },
            };
            zip.start_file("manifest.json", opts).unwrap();
            zip.write_all(serde_json::to_string_pretty(&manifest).unwrap().as_bytes())
                .unwrap();

            // Connections
            let conns = vec![ConnectionConfig {
                id: Some(1),
                plugin_options: Default::default(),
                name: "Test MySQL".to_string(),
                host: "localhost".to_string(),
                port: "3306".to_string(),
                username: "root".to_string(),
                password: "secretpassword".to_string(),
                database: "app_db".to_string(),
                connection_type: crate::models::enums::DatabaseType::MySQL,
                folder: Some("Production".to_string()),
                ssh_enabled: false,
                ssh_host: String::new(),
                ssh_port: String::new(),
                ssh_username: String::new(),
                ssh_auth_method: crate::models::enums::SshAuthMethod::Password,
                ssh_private_key: String::new(),
                ssh_password: String::new(),
                ssh_accept_unknown_host_keys: false,
                ssh_jump_host: String::new(),
                ssl_enabled: false,
                ssl_ca_cert: String::new(),
                ssl_client_cert: String::new(),
                ssl_client_key: String::new(),
                ssl_key_passphrase: String::new(),
                ssl_verify_server: true,
                custom_views: Vec::new(),
                replication_master_id: None,
                ssh_profile_id: None,
                credential_profile_id: None,
                password_command: String::new(),
                tunnel_command: String::new(),
            }];
            zip.start_file("connections/connections.json", opts)
                .unwrap();
            zip.write_all(serde_json::to_string_pretty(&conns).unwrap().as_bytes())
                .unwrap();

            // Folders
            let folders = vec!["Production".to_string()];
            zip.start_file("connections/folders.json", opts).unwrap();
            zip.write_all(serde_json::to_string_pretty(&folders).unwrap().as_bytes())
                .unwrap();

            // Queries
            zip.start_file("queries/analytics/summary.sql", opts)
                .unwrap();
            zip.write_all(b"SELECT COUNT(*) FROM users;").unwrap();

            // HTTP Collections
            zip.start_file("http_collections/ws_1.json", opts).unwrap();
            zip.write_all(b"{\"id\":\"ws_1\",\"name\":\"Test API\",\"requests\":[],\"folders\":[],\"environments\":[]}").unwrap();

            // History
            let history = vec![HistoryItem {
                id: Some(10),
                query: "SELECT 1;".to_string(),
                connection_id: 1,
                connection_name: "Test MySQL".to_string(),
                executed_at: "2026-09-09 12:00:00".to_string(),
            }];
            zip.start_file("history/history.json", opts).unwrap();
            zip.write_all(serde_json::to_string_pretty(&history).unwrap().as_bytes())
                .unwrap();

            zip.finish().unwrap();
        }

        // Now inspect the archive
        let manifest = inspect_archive(&zip_path).expect("Failed to inspect archive");
        assert_eq!(manifest.version, "1.0");
        assert_eq!(manifest.app, "Tabular");
        assert_eq!(manifest.counts.connections, 2);
        assert_eq!(manifest.counts.queries, 1);
        assert_eq!(manifest.counts.http_workspaces, 1);
        assert_eq!(manifest.counts.history_items, 3);
        assert!(manifest.includes.connections);
        assert!(manifest.includes.queries);
        assert!(manifest.includes.http_api);
        assert!(manifest.includes.history);

        // Cleanup
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_zip_slip_rejection() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_slip_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let evil_zip_path = temp_dir.join("evil.zip");

        {
            let file = File::create(&evil_zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let opts = SimpleFileOptions::default();

            // Write an entry with directory traversal
            zip.start_file("../../etc/malicious.txt", opts).unwrap();
            zip.write_all(b"malicious content").unwrap();
            zip.finish().unwrap();
        }

        let result = inspect_archive(&evil_zip_path);
        assert!(
            result.is_err(),
            "Expected zip slip detection to fail inspection"
        );
        match result {
            Err(ExportImportError::ZipSlip(path)) => {
                assert!(path.contains("../../etc/malicious.txt"));
            }
            other => panic!("Unexpected result: {:?}", other),
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_roundtrip_export_import() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_roundtrip_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("test_tabular.db");
        let zip_path = temp_dir.join("full_backup.zip");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let pool = rt.block_on(async {
            use sqlx::sqlite::SqliteConnectOptions;
            use std::str::FromStr;
            let options =
                SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", db_path.display()))
                    .unwrap();
            let p = sqlx::SqlitePool::connect_with(options).await.unwrap();

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS connections (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    host TEXT NOT NULL,
                    port TEXT NOT NULL,
                    username TEXT NOT NULL,
                    password TEXT NOT NULL,
                    database_name TEXT NOT NULL,
                    connection_type TEXT NOT NULL,
                    folder TEXT,
                    ssh_enabled INTEGER DEFAULT 0,
                    ssh_host TEXT DEFAULT '',
                    ssh_port TEXT DEFAULT '',
                    ssh_username TEXT DEFAULT '',
                    ssh_auth_method TEXT DEFAULT 'password',
                    ssh_private_key TEXT DEFAULT '',
                    ssh_password TEXT DEFAULT '',
                    ssh_accept_unknown_host_keys INTEGER DEFAULT 0,
                    custom_views TEXT DEFAULT '[]',
                    replication_master_id INTEGER,
                    ssh_jump_host TEXT DEFAULT '',
                    ssl_enabled INTEGER DEFAULT 0,
                    ssl_ca_cert TEXT DEFAULT '',
                    ssl_client_cert TEXT DEFAULT '',
                    ssl_client_key TEXT DEFAULT '',
                    ssl_key_passphrase TEXT DEFAULT '',
                    ssl_verify_server INTEGER DEFAULT 1
                );",
            )
            .execute(&p)
            .await
            .unwrap();

            sqlx::query("CREATE TABLE IF NOT EXISTS connection_folders (path TEXT PRIMARY KEY);")
                .execute(&p)
                .await
                .unwrap();

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS query_history (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    query_text TEXT NOT NULL,
                    connection_id INTEGER NOT NULL,
                    connection_name TEXT NOT NULL,
                    executed_at DATETIME DEFAULT CURRENT_TIMESTAMP,
                    FOREIGN KEY (connection_id) REFERENCES connections (id) ON DELETE CASCADE
                );",
            )
            .execute(&p)
            .await
            .unwrap();

            p
        });

        let mut tabular = Tabular::new();
        tabular.db_pool = Some(std::sync::Arc::new(pool));

        // Add dummy connection
        let conn = ConnectionConfig {
            id: Some(1),
            plugin_options: Default::default(),
            name: "Demo Database".to_string(),
            host: "127.0.0.1".to_string(),
            port: "5432".to_string(),
            username: "postgres".to_string(),
            password: "mypassword".to_string(),
            database: "demo_db".to_string(),
            connection_type: crate::models::enums::DatabaseType::PostgreSQL,
            folder: Some("Development".to_string()),
            ssh_enabled: false,
            ssh_host: String::new(),
            ssh_port: String::new(),
            ssh_username: String::new(),
            ssh_auth_method: crate::models::enums::SshAuthMethod::Password,
            ssh_private_key: String::new(),
            ssh_password: String::new(),
            ssh_accept_unknown_host_keys: false,
            ssh_jump_host: String::new(),
            ssl_enabled: false,
            ssl_ca_cert: String::new(),
            ssl_client_cert: String::new(),
            ssl_client_key: String::new(),
            ssl_key_passphrase: String::new(),
            ssl_verify_server: true,
            custom_views: Vec::new(),
            replication_master_id: None,
            ssh_profile_id: None,
            credential_profile_id: None,
            password_command: String::new(),
            tunnel_command: String::new(),
        };
        tabular.connections.push(conn.clone());
        tabular.connection_folders.push("Development".to_string());

        // Add dummy HTTP workspace
        tabular
            .yaak_workspaces
            .push(crate::http_collection::HttpWorkspace {
                openapi_source: None,
                auth: None,
                id: "ws_test_123".to_string(),
                name: "Internal APIs".to_string(),
                requests: Vec::new(),
                folders: Vec::new(),
                environments: Vec::new(),
            });

        // Add dummy history item
        tabular.history_items.push(HistoryItem {
            id: Some(1),
            query: "SELECT * FROM products;".to_string(),
            connection_id: 1,
            connection_name: "Demo Database".to_string(),
            executed_at: "2026-09-09 14:00:00".to_string(),
        });

        // Populate SQLite tables
        let p = tabular.db_pool.as_ref().unwrap().clone();
        rt.block_on(async {
            sqlx::query("INSERT INTO connections (id, name, host, port, username, password, database_name, connection_type, folder) VALUES (1, 'Demo Database', '127.0.0.1', '5432', 'postgres', 'mypassword', 'demo_db', 'PostgreSQL', 'Development')")
                .execute(p.as_ref())
                .await
                .unwrap();
            sqlx::query("INSERT INTO connection_folders (path) VALUES ('Development')")
                .execute(p.as_ref())
                .await
                .unwrap();
            sqlx::query("INSERT INTO query_history (id, query_text, connection_id, connection_name, executed_at) VALUES (1, 'SELECT * FROM products;', 1, 'Demo Database', '2026-09-09 14:00:00')")
                .execute(p.as_ref())
                .await
                .unwrap();
        });

        // 1. Export data
        let export_res = export_all_data(&mut tabular, &zip_path, &ExportAllOptions::default());
        assert!(export_res.is_ok(), "Export failed: {:?}", export_res.err());
        let summary = export_res.unwrap();
        assert!(summary.connections_count >= 1);
        assert!(summary.folders_count >= 1);
        assert!(summary.http_workspaces_count >= 1);
        assert!(summary.history_count >= 1);
        assert!(summary.zip_file_size > 0);

        // 2. Inspect archive
        let inspect_res = inspect_archive(&zip_path);
        assert!(
            inspect_res.is_ok(),
            "Inspect failed: {:?}",
            inspect_res.err()
        );
        let manifest = inspect_res.unwrap();
        assert_eq!(manifest.counts.connections, summary.connections_count);
        assert_eq!(manifest.counts.connection_folders, summary.folders_count);
        assert_eq!(
            manifest.counts.http_workspaces,
            summary.http_workspaces_count
        );
        assert_eq!(manifest.counts.history_items, summary.history_count);
        assert_eq!(manifest.counts.queries, summary.queries_count);

        // 3. Clear memory and test restore
        tabular.connections.clear();
        tabular.connection_folders.clear();
        tabular.yaak_workspaces.clear();
        tabular.history_items.clear();

        let import_opts = ImportAllOptions {
            conflict_strategy: ConflictStrategy::CleanRestore,
            ..Default::default()
        };

        let import_res = import_all_data(&mut tabular, &zip_path, &import_opts);
        assert!(import_res.is_ok(), "Import failed: {:?}", import_res.err());
        let imp_summary = import_res.unwrap();
        assert!(imp_summary.connections_restored >= 1);
        assert!(imp_summary.folders_restored >= 1);
        assert!(imp_summary.http_workspaces_restored >= 1);
        assert!(imp_summary.history_restored >= 1);

        // Verify in-memory state was reloaded
        assert!(!tabular.connections.is_empty());
        assert!(
            tabular
                .connections
                .iter()
                .any(|c| c.name == "Demo Database")
        );
        assert!(!tabular.connection_folders.is_empty());
        assert!(
            tabular
                .connection_folders
                .iter()
                .any(|f| f == "Development")
        );

        // Clean up
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_import_queries_only_without_db_pool() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_queries_only_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let zip_path = temp_dir.join("queries_backup.zip");

        unsafe {
            std::env::set_var("TABULAR_DATA_DIR", &temp_dir);
        }

        // Create an archive with queries and http collections, without any connections/history
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let file_opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

            zip.start_file("queries/test_query.sql", file_opts).unwrap();
            zip.write_all(b"SELECT 1;").unwrap();

            let manifest = ExportAllManifest {
                version: "1.0.0".to_string(),
                app: "Tabular".to_string(),
                exported_at: "2026-09-10T00:00:00Z".to_string(),
                counts: ExportCounts {
                    queries: 1,
                    ..Default::default()
                },
                includes: ExportIncludes {
                    queries: true,
                    ..Default::default()
                },
            };
            let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
            zip.start_file("manifest.json", file_opts).unwrap();
            zip.write_all(manifest_json.as_bytes()).unwrap();

            zip.finish().unwrap();
        }

        let mut tabular = Tabular::new();
        tabular.db_pool = None; // Explicitly ensure pool is None

        let options = ImportAllOptions {
            include_connections: false,
            include_history: false,
            include_queries: true,
            include_http_api: false,
            conflict_strategy: ConflictStrategy::MergeKeepExisting,
        };

        let result = import_all_data(&mut tabular, &zip_path, &options);
        assert!(
            result.is_ok(),
            "Import queries only should succeed without db_pool: {:?}",
            result.err()
        );
        let summary = result.unwrap();
        assert_eq!(summary.queries_restored, 1);
        assert_eq!(summary.connections_restored, 0);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_import_with_uninitialized_db_pool_isolated() {
        let temp_dir = std::env::temp_dir().join(format!(
            "tabular_isolated_restore_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("isolated.db");
        let zip_path = temp_dir.join("isolated_backup.zip");

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // Create initial isolated SQLite schema
        let pool = rt.block_on(async {
            use sqlx::sqlite::SqliteConnectOptions;
            use std::str::FromStr;
            let options =
                SqliteConnectOptions::from_str(&format!("sqlite://{}?mode=rwc", db_path.display()))
                    .unwrap();
            let p = sqlx::SqlitePool::connect_with(options).await.unwrap();

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS connections (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL,
                    host TEXT NOT NULL,
                    port TEXT NOT NULL,
                    username TEXT NOT NULL,
                    password TEXT NOT NULL,
                    database_name TEXT NOT NULL,
                    connection_type TEXT NOT NULL,
                    folder TEXT,
                    ssh_enabled INTEGER DEFAULT 0,
                    ssh_host TEXT DEFAULT '',
                    ssh_port TEXT DEFAULT '',
                    ssh_username TEXT DEFAULT '',
                    ssh_auth_method TEXT DEFAULT 'password',
                    ssh_private_key TEXT DEFAULT '',
                    ssh_password TEXT DEFAULT '',
                    ssh_accept_unknown_host_keys INTEGER DEFAULT 0,
                    custom_views TEXT DEFAULT '[]',
                    replication_master_id INTEGER,
                    ssh_jump_host TEXT DEFAULT '',
                    ssl_enabled INTEGER DEFAULT 0,
                    ssl_ca_cert TEXT DEFAULT '',
                    ssl_client_cert TEXT DEFAULT '',
                    ssl_client_key TEXT DEFAULT '',
                    ssl_key_passphrase TEXT DEFAULT '',
                    ssl_verify_server INTEGER DEFAULT 1
                );",
            )
            .execute(&p)
            .await
            .unwrap();

            sqlx::query(
                "CREATE TABLE IF NOT EXISTS connection_folders (path TEXT NOT NULL UNIQUE);",
            )
            .execute(&p)
            .await
            .unwrap();

            p
        });

        // Create an isolated zip archive with connection data
        {
            let file = File::create(&zip_path).unwrap();
            let mut zip = ZipWriter::new(file);
            let file_opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

            let conns = vec![ConnectionConfig {
                id: Some(1),
                plugin_options: Default::default(),
                name: "Isolated DB".to_string(),
                host: "localhost".to_string(),
                port: "3306".to_string(),
                username: "root".to_string(),
                password: "root".to_string(),
                database: "test".to_string(),
                connection_type: crate::models::enums::DatabaseType::MySQL,
                folder: Some("Testing".to_string()),
                ssh_enabled: false,
                ssh_host: String::new(),
                ssh_port: String::new(),
                ssh_username: String::new(),
                ssh_auth_method: crate::models::enums::SshAuthMethod::Password,
                ssh_private_key: String::new(),
                ssh_password: String::new(),
                ssh_accept_unknown_host_keys: false,
                ssh_jump_host: String::new(),
                ssl_enabled: false,
                ssl_ca_cert: String::new(),
                ssl_client_cert: String::new(),
                ssl_client_key: String::new(),
                ssl_key_passphrase: String::new(),
                ssl_verify_server: true,
                custom_views: Vec::new(),
                replication_master_id: None,
                ssh_profile_id: None,
                credential_profile_id: None,
                password_command: String::new(),
                tunnel_command: String::new(),
            }];
            let conns_json = serde_json::to_string_pretty(&conns).unwrap();
            zip.start_file("connections/connections.json", file_opts)
                .unwrap();
            zip.write_all(conns_json.as_bytes()).unwrap();

            let folders = vec!["Testing".to_string()];
            let folders_json = serde_json::to_string_pretty(&folders).unwrap();
            zip.start_file("connections/folders.json", file_opts)
                .unwrap();
            zip.write_all(folders_json.as_bytes()).unwrap();

            let manifest = ExportAllManifest {
                version: "1.0.0".to_string(),
                app: "Tabular".to_string(),
                exported_at: "2026-09-10T00:00:00Z".to_string(),
                counts: ExportCounts {
                    connections: 1,
                    connection_folders: 1,
                    ..Default::default()
                },
                includes: ExportIncludes {
                    connections: true,
                    ..Default::default()
                },
            };
            let manifest_json = serde_json::to_string_pretty(&manifest).unwrap();
            zip.start_file("manifest.json", file_opts).unwrap();
            zip.write_all(manifest_json.as_bytes()).unwrap();

            zip.finish().unwrap();
        }

        let mut tabular = Tabular::new();
        // Set isolated pool on shared_db_pool so ensure_db_pool picks it up without touching live DB
        tabular.db_pool = None;
        tabular.set_db_pool(Some(std::sync::Arc::new(pool)));
        tabular.db_pool = None; // clear db_pool so ensure_db_pool must recover it from shared_db_pool

        let options = ImportAllOptions {
            include_connections: true,
            include_queries: false,
            include_http_api: false,
            include_history: false,
            conflict_strategy: ConflictStrategy::CleanRestore,
        };

        let result = import_all_data(&mut tabular, &zip_path, &options);
        assert!(
            result.is_ok(),
            "Import with uninitialized pool should recover: {:?}",
            result.err()
        );
        let summary = result.unwrap();
        assert_eq!(summary.connections_restored, 1);
        assert_eq!(summary.folders_restored, 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    #[ignore = "manual verification fixture for desktop backup"]
    fn test_restore_desktop_backup_archive() {
        let zip_path = PathBuf::from("/Users/jayuda/Desktop/tabular_backup_20260909_203357.zip");
        if !zip_path.exists() {
            return;
        }

        let mut tabular = Tabular::new();
        tabular.db_pool = None;

        let options = ImportAllOptions {
            include_connections: true,
            include_queries: false,
            include_http_api: false,
            include_history: true,
            conflict_strategy: ConflictStrategy::MergeKeepExisting,
        };

        let result = import_all_data(&mut tabular, &zip_path, &options);
        assert!(
            result.is_ok(),
            "Restoring actual desktop backup failed: {:?}",
            result.err()
        );
        let summary = result.unwrap();
        assert!(
            summary.connections_restored > 0 || !tabular.connections.is_empty(),
            "Expected connections restored"
        );
    }
}
