//! Lem AI Assistant: konteks prompt dan pilihan backend dibangun dari state `Tabular`
//! (tab aktif, koneksi, cache, preferensi). Klien AI dan prompt murninya ada di
//! `crate::ai_assistant` (headless).

use crate::agent::harness::{self, *};
use crate::ai_assistant::*;
use crate::config::{ChatTarget, CliAgentKind};
use crate::ui_models::QueryTab;
use crate::window_egui::Tabular;

/// Build a schema context string from the active connection's cached tables + columns.
/// Returns an empty string if cache is empty or no connection is active.
/// Caps at `max_tables` tables to avoid bloating the prompt.
pub fn build_schema_context(tabular: &crate::window_egui::Tabular, max_tables: usize) -> String {
    build_schema_context_for_prompt(tabular, "", max_tables)
}

/// Sama seperti [`build_schema_context`], tetapi bila jumlah tabel melebihi
/// `max_tables`, tabel dipilih berdasarkan kemiripan dengan `prompt` lewat
/// indeks vektor lokal (bukan sekadar urutan abjad).
pub fn build_schema_context_for_prompt(
    tabular: &crate::window_egui::Tabular,
    prompt: &str,
    max_tables: usize,
) -> String {
    let conn_id = match tabular.current_connection_id {
        Some(id) => id,
        None => return String::new(),
    };

    // Determine database name from active tab
    let db_name: String = tabular
        .query_tabs
        .get(tabular.active_tab_index)
        .and_then(|t| t.database_name.clone())
        .unwrap_or_default();

    if db_name.is_empty() {
        // Try to pick first available database from in-memory cache
        if let Some(dbs) = tabular.database_cache.get(&conn_id)
            && let Some(first_db) = dbs.first()
        {
            return build_schema_for_db(tabular, conn_id, first_db, max_tables, prompt);
        }
        return String::new();
    }

    build_schema_for_db(tabular, conn_id, &db_name, max_tables, prompt)
}

/// Urutkan tabel dari yang paling relevan dengan `prompt`. Jika indeks vektor
/// tidak tersedia atau gagal, urutan asli dipertahankan. Nilai kedua `true`
/// bila urutan berasal dari ranking relevansi.
pub(crate) fn order_tables_by_relevance(
    tabular: &crate::window_egui::Tabular,
    conn_id: i64,
    db_name: &str,
    tables: Vec<String>,
    prompt: &str,
) -> (Vec<String>, bool) {
    let (Some(pool), Some(rt)) = (tabular.db_pool.clone(), tabular.runtime.clone()) else {
        return (tables, false);
    };
    let ranked = rt.block_on(async {
        crate::vector_index::sync_schema_embeddings(&pool, conn_id, db_name).await?;
        crate::vector_index::rank_tables(&pool, conn_id, db_name, prompt, tables.len()).await
    });

    match ranked {
        Ok(ranked) if !ranked.is_empty() => {
            let known: std::collections::HashSet<&str> =
                tables.iter().map(String::as_str).collect();
            let mut ordered: Vec<String> = ranked
                .into_iter()
                .map(|(table, _)| table)
                .filter(|t| known.contains(t.as_str()))
                .collect();
            let picked: std::collections::HashSet<String> = ordered.iter().cloned().collect();
            ordered.extend(tables.into_iter().filter(|t| !picked.contains(t)));
            (ordered, true)
        }
        Ok(_) => (tables, false),
        Err(e) => {
            log::warn!("Schema relevance ranking failed, using default order: {e}");
            (tables, false)
        }
    }
}

pub(crate) fn build_schema_for_db(
    tabular: &crate::window_egui::Tabular,
    conn_id: i64,
    db_name: &str,
    max_tables: usize,
    prompt: &str,
) -> String {
    // Fetch tables from cache
    let tables = match crate::cache_data::get_tables_from_cache(tabular, conn_id, db_name, "table")
    {
        Some(t) if !t.is_empty() => t,
        _ => return String::new(),
    };

    // Ranking hanya diperlukan bila tidak semua tabel muat di prompt.
    let (tables, ranked) = if tables.len() > max_tables && !prompt.trim().is_empty() {
        order_tables_by_relevance(tabular, conn_id, db_name, tables, prompt)
    } else {
        (tables, false)
    };

    let mut out = format!("-- Database: {db_name}\n");

    for table in tables.iter().take(max_tables) {
        out.push_str(&format!("-- Table: {table}\n"));

        if let Some(cols) =
            crate::cache_data::get_columns_from_cache(tabular, conn_id, db_name, table)
        {
            if cols.is_empty() {
                out.push_str("--   (no columns cached)\n");
            } else {
                let col_list: Vec<String> = cols
                    .iter()
                    .map(|(name, typ)| format!("  {name} {typ}"))
                    .collect();
                out.push_str(&format!(
                    "CREATE TABLE {table} (\n{}\n);\n",
                    col_list.join(",\n")
                ));
            }
        } else {
            out.push_str(&format!(
                "-- Table {table}: (columns not cached yet — browse the table first)\n"
            ));
        }
        out.push('\n');
    }

    if tables.len() > max_tables {
        out.push_str(&format!(
            "-- ... and {} more tables (showing {})\n",
            tables.len() - max_tables,
            if ranked {
                format!("the {max_tables} most relevant to the request")
            } else {
                format!("first {max_tables}")
            }
        ));
    }

    out
}

pub fn chat_backend_for(tabular: &Tabular, target: ChatTarget) -> ChatBackend {
    let (cli, mcp_available) = match target {
        ChatTarget::Cli(kind) => {
            let config = tabular.ai_cli_config_for(kind);
            let mcp = match kind {
                CliAgentKind::ClaudeCode => true,
                CliAgentKind::Custom => false,
                _ => tabular.mcp_registered(kind) == Some(true),
            };
            (config, mcp)
        }
        ChatTarget::Api => (CliAgentConfig::default(), false),
    };
    ChatBackend {
        target,
        backend: target.backend(),
        provider: tabular.ai_provider,
        api_key: tabular.ai_api_key.clone(),
        model: tabular.ai_model.clone(),
        base_url: tabular.ai_base_url.clone(),
        cli,
        mcp_available,
        notes_enabled: tabular.obsidian_root().is_some(),
        notes_writable: tabular.obsidian_root().is_some() && tabular.ai_obsidian_allow_write,
    }
}

/// Label singkat backend aktif untuk header panel dan picker.
pub fn backend_label_for(tabular: &Tabular, target: ChatTarget) -> String {
    match target {
        ChatTarget::Api => tabular.ai_provider.display_name().to_string(),
        ChatTarget::Cli(kind) => {
            let profile = tabular.cli_profile(kind);
            let bin = CliAgentConfig {
                kind,
                bin: profile.bin.clone(),
                ..Default::default()
            }
            .effective_bin();
            let bin_name = std::path::Path::new(&bin)
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or(bin);
            if profile.model.trim().is_empty() {
                bin_name
            } else {
                format!("{bin_name} · {}", profile.model.trim())
            }
        }
    }
}

/// Pemeriksaan murah (tanpa menyentuh filesystem) apakah backend bisa dipakai.
pub fn backend_ready_for(tabular: &Tabular, target: ChatTarget) -> Result<(), String> {
    match target {
        ChatTarget::Api => {
            if tabular.ai_provider.requires_api_key() && tabular.ai_api_key.trim().is_empty() {
                Err("No API key configured. Open Settings → AI Assistant to add one, or switch to a CLI agent.".to_string())
            } else {
                Ok(())
            }
        }
        ChatTarget::Cli(kind) => {
            if let Err(e) = crate::platform_caps::require(
                crate::platform_caps::Capability::SpawnProcess,
                "Running a CLI agent",
            ) {
                Err(e)
            } else if harness::is_app_sandboxed() {
                Err(harness::SANDBOX_UNAVAILABLE_MESSAGE.to_string())
            } else {
                let profile = tabular.cli_profile(kind);
                if !profile.enabled {
                    Err(format!(
                        "Agent {} is disabled. Enable it in Settings → AI Assistant.",
                        kind.display_name()
                    ))
                } else if kind == CliAgentKind::Custom && profile.bin.trim().is_empty() {
                    Err("No CLI command configured. Open Settings → AI Assistant.".to_string())
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// Tab yang berisi SQL (bukan HTTP client, Redis browser, diagram, DBA, dll.).
pub fn is_sql_tab(tab: &QueryTab) -> bool {
    tab.http_client_state.is_none()
        && tab.redis_browser_state.is_none()
        && tab.dba_monitor_state.is_none()
        && tab.user_manager_state.is_none()
        && tab.diagram_state.is_none()
        && tab.git_state.is_none()
        && tab.compare_state.is_none()
        && tab.schema_compare_state.is_none()
        && tab.integration_test_state.is_none()
        && tab.file_viewer_state.is_none()
        && tab.security_audit_state.is_none()
        && tab.project_home_state.is_none()
        && tab.migrations_state.is_none()
        && tab.dev_toolbox_state.is_none()
        && tab.mock_server_state.is_none()
        && tab.log_viewer_state.is_none()
        && tab.env_matrix_state.is_none()
        && tab.welcome_state.is_none()
}

pub(crate) fn describe_connection(tabular: &Tabular, conn_id: Option<i64>) -> String {
    match conn_id.and_then(|id| tabular.connections.iter().find(|c| c.id == Some(id))) {
        Some(c) => format!(
            "\"{}\" (connection_id={}, {:?})",
            c.name,
            c.id.unwrap_or_default(),
            c.connection_type
        ),
        None => "(no connection selected)".to_string(),
    }
}

/// Id tab yang benar-benar dikirim: tab aktif selalu pertama, lalu lampiran
/// yang masih terbuka dan berisi SQL.
pub fn context_tab_ids(tabular: &Tabular) -> Vec<usize> {
    let mut ids = Vec::new();
    if let Some(active) = tabular.query_tabs.get(tabular.active_tab_index)
        && is_sql_tab(active)
    {
        ids.push(active.id);
    }
    for id in &tabular.ai_attached_tab_ids {
        if ids.contains(id) {
            continue;
        }
        if tabular
            .query_tabs
            .iter()
            .any(|t| t.id == *id && is_sql_tab(t))
        {
            ids.push(*id);
        }
    }
    ids
}

/// Susun bagian "Open editor tabs" untuk prompt: judul, `tab_id`, koneksi,
/// database, isi (dibatasi), dan seleksi aktif.
pub fn build_editor_context(tabular: &Tabular) -> String {
    let ids = context_tab_ids(tabular);
    if ids.is_empty() {
        return String::new();
    }
    let mut out = String::from("## Open editor tabs\n");
    let mut total = 0usize;
    for id in ids {
        let Some((idx, tab)) = tabular
            .query_tabs
            .iter()
            .enumerate()
            .find(|(_, t)| t.id == id)
        else {
            continue;
        };
        let is_active = idx == tabular.active_tab_index;
        let content: &str = if is_active {
            &tabular.editor.text
        } else {
            &tab.content
        };
        let conn_id = tab.connection_id.or(if is_active {
            tabular.current_connection_id
        } else {
            None
        });
        let db = tab.database_name.clone().unwrap_or_default();

        let mut section = format!(
            "\n### Tab \"{}\" (tab_id={}{})\n",
            tab.title,
            tab.id,
            if is_active { ", ACTIVE" } else { "" }
        );
        section.push_str(&format!(
            "Connection: {}; database: {}\n",
            describe_connection(tabular, conn_id),
            if db.is_empty() {
                "(default)"
            } else {
                db.as_str()
            }
        ));
        let (body, truncated) = truncate_utf8(content, MAX_TAB_CONTEXT_BYTES);
        if body.trim().is_empty() {
            section.push_str("(empty)\n");
        } else {
            section.push_str(&format!("```sql\n{body}\n```\n"));
            if truncated {
                section.push_str("(content truncated)\n");
            }
        }
        if is_active
            && tabular.selection_start < tabular.selection_end
            && tabular.selection_end <= tabular.editor.text.len()
            && tabular
                .editor
                .text
                .is_char_boundary(tabular.selection_start)
            && tabular.editor.text.is_char_boundary(tabular.selection_end)
        {
            let sel = &tabular.editor.text[tabular.selection_start..tabular.selection_end];
            let (sel, _) = truncate_utf8(sel, MAX_TAB_CONTEXT_BYTES);
            section.push_str(&format!("Selected text in this tab:\n```sql\n{sel}\n```\n"));
        }

        if total + section.len() > MAX_TOTAL_CONTEXT_BYTES {
            out.push_str("\n(more tabs omitted: context limit reached)\n");
            break;
        }
        total += section.len();
        out.push_str(&section);
    }
    out
}

/// Kutipan catatan vault yang relevan dengan `query`. Kosong bila memory
/// mati, vault belum terindeks, atau tidak ada yang cukup mirip; kegagalan
/// indeks tidak boleh menggagalkan chat.
pub fn build_notes_context(tabular: &Tabular, query: &str) -> String {
    let (Some(root), Some(pool), Some(rt)) = (
        tabular.obsidian_root(),
        tabular.db_pool.clone(),
        tabular.runtime.clone(),
    ) else {
        return String::new();
    };
    let found = rt.block_on(async {
        // Sinkronisasi inkremental (hanya stat file) supaya catatan yang baru
        // diedit di Obsidian, atau disimpan agent, langsung ikut; bila gagal,
        // indeks terakhir tetap dipakai.
        if let Err(e) = crate::vector_index::sync_note_embeddings(&pool, &root).await {
            log::warn!("Note index sync failed, using the last index: {e}");
        }
        crate::vector_index::search_notes(
            &pool,
            &root,
            query,
            MAX_NOTE_HITS,
            crate::vector_index::NOTE_MAX_DISTANCE,
        )
        .await
    });
    match found {
        Ok(hits) => format_notes_context(&hits),
        Err(e) => {
            log::warn!("Note retrieval failed, continuing without notes: {e}");
            String::new()
        }
    }
}

/// Susun (system, user) prompt untuk satu giliran chat dari state UI.
/// `has_native_session`: true jika agen yang dituju sudah memiliki sesi native yang aktif.
/// Jika false (misal target API, atau CLI yang berganti jenis agen), `history_prefix` akan disertakan.
pub fn build_chat_prompts(
    tabular: &Tabular,
    cfg: &ChatBackend,
    user_text: &str,
    has_native_session: bool,
) -> (String, String) {
    build_chat_prompt_parts(tabular, cfg, user_text, has_native_session).join("")
}

/// Seperti [`build_chat_prompts`], tetapi bagian-bagiannya dipisah (lihat
/// [`ChatPromptParts`]).
pub fn build_chat_prompt_parts(
    tabular: &Tabular,
    cfg: &ChatBackend,
    user_text: &str,
    has_native_session: bool,
) -> ChatPromptParts {
    let editor_context = build_editor_context(tabular);
    let retrieval_query = format!(
        "{user_text} {}",
        editor_context.chars().take(4_000).collect::<String>()
    );
    let schema = build_schema_context_for_prompt(tabular, &retrieval_query, 30);
    let mut system = system_prompt_for(cfg, &schema);
    system.push_str(&crate::window_egui::project_ui::prompt_section(
        tabular,
        cfg.mcp_available,
    ));

    let mut user = String::new();
    if !has_native_session {
        user.push_str(&history_prefix(&tabular.ai_chat, 12_000));
    }
    // Query retrieval catatan: permintaan user + awal konteks editor (nama
    // tabel di SQL yang sedang dibuka sering jadi kata kunci catatan).
    let notes_query = format!(
        "{user_text} {}",
        editor_context.chars().take(1_000).collect::<String>()
    );
    user.push_str(&build_notes_context(tabular, &notes_query));
    ChatPromptParts {
        system,
        user_prefix: user,
        editor_context,
        request: user_text.trim().to_string(),
    }
}
