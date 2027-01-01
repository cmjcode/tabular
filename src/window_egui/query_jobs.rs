use crate::{connection, editor, models, sidebar_history};

impl super::Tabular {
    pub fn handle_query_result_message(&mut self, mut message: connection::QueryResultMessage) {
        if message.partial {
            self.apply_partial_result(message);
            return;
        }
        self.prune_cancelled_jobs();
        self.jobs.handles.remove(&message.job_id);
        self.jobs.stop_flags.remove(&message.job_id);
        // Simpan grid di sesi manual-commit: perubahan baru tertulis di
        // transaksi terbuka, belum di-commit.
        if let Some((tab_id, changes)) = self.jobs.grid_batches.remove(&message.job_id)
            && message.success
        {
            *self.jobs.tx_grid_pending.entry(tab_id).or_default() += changes;
        }
        if !message.success {
            self.jobs.history_text.remove(&message.query);
        }

        // Drop this job from its sequential-batch group (if any); the group
        // entry disappears once every member has reported a result.
        if let Some(pos) = self
            .jobs
            .batches
            .iter()
            .position(|(ids, _)| ids.contains(&message.job_id))
        {
            let ids = &mut self.jobs.batches[pos].0;
            ids.retain(|id| *id != message.job_id);
            if ids.is_empty() {
                self.jobs.batches.remove(pos);
            }
        }

        self.jobs.tab_of.remove(&message.job_id);

        if self.jobs.cancelled.remove(&message.job_id).is_some() {
            self.jobs.paginated.remove(&message.job_id);
            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }
            return;
        }

        if let Some(status) = self.jobs.active.get_mut(&message.job_id) {
            status.completed = true;
        }
        self.jobs.active.remove(&message.job_id);

        // Statistik eksekusi untuk Query Insights (job ber-callback adalah
        // operasi internal, tidak dicatat) dan notifikasi OS query panjang.
        if !self.jobs.callbacks.contains_key(&message.job_id) {
            let paginated = self.jobs.paginated.contains(&message.job_id);
            self.record_query_stats(&message, paginated);
        }
        self.notify_long_query(&message);
        // Perubahan skema/data yang berhasil (termasuk structure editor dan
        // simpan grid lewat job ber-callback) dicatat ke Engram.
        self.engram_record_query(&message);

        // Job ber-callback (structure editor, simpan spreadsheet, wizard, …)
        // menangani hasilnya sendiri, bukan lewat panel hasil tab.
        if let Some(callback) = self.jobs.callbacks.remove(&message.job_id) {
            callback(self, &message);
            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }
            return;
        }

        let was_paginated = self.jobs.paginated.remove(&message.job_id);
        // Notice / PRINT: menjadi hasil statement bila statement tidak punya
        // result set, selain itu ditampilkan di tab hasil "Messages" tambahan.
        let extra_messages = take_server_messages_for_display(&mut message, was_paginated);

        if message.stopped {
            self.toasts.info(stopped_status(message.rows.len()));
        } else if message.truncated {
            self.toasts.warning(format!(
                "Result truncated to the first {} rows. Add a LIMIT or raise “Max rows per result” in Settings → Performance.",
                message.rows.len()
            ));
        }

        // Tab asal sudah ditutup selama query berjalan: buang hasilnya. Tanpa
        // ini hasil jatuh ke tab yang sedang aktif dan menimpa datanya.
        if let Some(origin_id) = message.tab_id
            && !self.query_tabs.iter().any(|t| t.id == origin_id)
        {
            log::debug!(
                "[QUERY] hasil job {} dibuang: tab {} sudah ditutup",
                message.job_id,
                origin_id
            );
            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }
            return;
        }

        // Sumber hasil find MongoDB ikut tab yang menerima hasil ini (tab asal,
        // atau tab aktif bila pesan tanpa tab). Hasil lain dan kegagalan
        // mengosongkannya, agar kunci lama tidak dipakai untuk grid baru.
        let find = if message.success {
            message.mongo_find.take()
        } else {
            None
        };
        let receiving = match message.tab_id {
            Some(id) => self.query_tabs.iter().position(|t| t.id == id),
            None => Some(self.active_tab_index),
        };
        if let Some(tab) = receiving.and_then(|i| self.query_tabs.get_mut(i)) {
            tab.mongo_find = find;
        }

        // User bisa saja pindah tab selama query berjalan. Hasil tab aktif
        // disimpan di state tampilan global, sedangkan tab lain di field
        // miliknya sendiri. Jadi hasil untuk tab di latar belakang ditulis
        // langsung ke tab tersebut, tanpa menimpa data yang sedang tampil.
        if let Some(origin_idx) = message
            .tab_id
            .and_then(|id| self.query_tabs.iter().position(|t| t.id == id))
            && origin_idx != self.active_tab_index
        {
            self.apply_result_to_background_tab(origin_idx, message, was_paginated, extra_messages);
            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }
            return;
        }

        if let Some(ast_sql) = message.ast_debug_sql.clone() {
            self.last_compiled_sql = Some(ast_sql);
        }
        if let Some(ast_headers) = message.ast_headers.clone() {
            self.last_compiled_headers = ast_headers;
        }

        // Simpan lokasi error untuk tombol "Go to error"; hapus saat query sukses.
        let active_tab_id = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        // Driver tanpa posisi (SQLite, MsSQL) tetap mendapat lokasi: statement
        // yang dijalankan plus nomor baris bila pesan MsSQL menyebutnya; penanda
        // di editor mencari nama objek dari pesan error di statement itu.
        let fallback_location = (!message.success && !message.query.trim().is_empty()).then(|| {
            crate::connection::types::ErrorLocation {
                statement: message.query.trim().to_string(),
                char_offset: None,
                line: message
                    .error
                    .as_deref()
                    .and_then(crate::query_diagnostics::locate::mssql_error_line),
            }
        });
        match (
            message
                .error_location
                .as_ref()
                .or(fallback_location.as_ref()),
            active_tab_id,
        ) {
            (Some(location), Some(tab_id)) if !message.success => {
                self.last_error_location = Some((tab_id, location.clone()));
                self.last_error_message = message.error.clone();
            }
            (_, Some(tab_id))
                if message.success
                    && self
                        .last_error_location
                        .as_ref()
                        .is_some_and(|(id, _)| *id == tab_id) =>
            {
                self.last_error_location = None;
                self.last_error_message = None;
            }
            _ => {}
        }

        let stmt_type = models::structs::StatementType::from_sql(&message.query);
        let duration_ms = message.duration.as_millis();
        self.last_executed_sql = message.query.clone();
        self.last_statement_type = stmt_type;
        self.last_affected_rows = message.affected_rows;
        self.last_execution_duration_ms = duration_ms;

        // Update query message panel
        if message.success {
            self.query_message = describe_query_outcome(&message);
            self.query_message_is_error = false;
            // Auto-switch to Data tab to show results
            self.table_bottom_view = models::structs::TableBottomView::Data;
        } else {
            let error_msg = message
                .error
                .clone()
                .unwrap_or_else(|| "Unknown error".to_string());
            self.query_message = format!("Error: {}", error_msg);
            self.query_message_is_error = true;
            // Keep Data view active in bottom panel
            self.table_bottom_view = models::structs::TableBottomView::Data;
        }
        self.show_message_panel = true;
        self.message_shown_at = Some(std::time::Instant::now());

        // Update active tab message and execution state
        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
            active_tab.query_message = self.query_message.clone();
            active_tab.query_message_is_error = self.query_message_is_error;
            active_tab.last_executed_sql = message.query.clone();
            active_tab.last_statement_type = stmt_type;
            active_tab.last_affected_rows = message.affected_rows;
        }

        if was_paginated && message.success {
            let rows = std::mem::take(&mut message.rows);
            self.apply_paginated_rows(message.headers.clone(), rows);
            // Status eksekusi wajib dimatikan di sini juga: tanpa ini SELECT
            // tanpa LIMIT (auto-paginasi) tertahan di "Executing query..."
            // padahal halaman sudah diterapkan, dan baru tampil setelah Cancel.
            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }
            return;
        }

        // Simpan hasil ke daftar multi-result. Hanya `all_rows` yang diisi
        // (`rows` dibiarkan kosong; potongan halaman dibuat ulang dari
        // `all_rows` saat result dipilih). Result pertama juga ditampilkan,
        // jadi barisnya disalin sekali: satu salinan di daftar result (untuk
        // kembali ke "Result 1") dan satu dipindahkan ke tampilan. Result
        // berikutnya dalam batch hanya dipindahkan ke daftar, tanpa salinan.
        let rows = std::mem::take(&mut message.rows);
        let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) else {
            editor::process_query_result(
                self,
                &message.query,
                message.connection_id,
                Some((message.headers.clone(), rows)),
                message.column_metadata.clone(),
            );
            self.query_execution_in_progress = false;
            self.extend_query_icon_hold();
            return;
        };
        let new_index = active_tab.results.len();
        let row_count = rows.len();
        // Result pertama batch ini ditampilkan. Result yang di-pin dari run
        // sebelumnya tetap di depan daftar, jadi indeksnya belum tentu 0.
        // Invarian: `result_tabs::begin_run` hanya menyisakan result pinned,
        // dan pin tidak bisa diubah selama query berjalan.
        let is_first_of_batch = active_tab.results.iter().all(|r| r.pinned);
        let display_rows = is_first_of_batch.then(|| rows.clone());
        active_tab.results.push(models::structs::QueryResult {
            headers: message.headers.clone(),
            rows: Vec::new(),
            all_rows: rows,
            // Komentar baris pertama (`-- Total per bulan`) menjadi judul tab.
            table_name: if message.success {
                connection::sql::result_title_from_query(&message.query)
                    .unwrap_or_else(|| format!("Result {}", new_index + 1))
            } else {
                "Error".to_string()
            },
            current_page: 0,
            page_size: self.page_size.max(1),
            total_rows: row_count,
            query_message: self.query_message.clone(),
            query_message_is_error: self.query_message_is_error,
            execution_time_ms: message.duration.as_millis(),
            column_metadata: message.column_metadata.clone(),
            explain_plan_json: None,
            pinned_columns: std::collections::HashSet::new(),
            executed_sql: message.query.clone(),
            statement_type: stmt_type,
            affected_rows: message.affected_rows,
            pinned: false,
        });
        if let Some(messages) = &extra_messages {
            active_tab.results.push(messages_result(
                messages,
                self.page_size,
                &message.query,
                stmt_type,
            ));
        }

        if let Some(display_rows) = display_rows {
            active_tab.active_result_index = new_index;
            active_tab.result_shown = true;
            active_tab.live_stash = None;
            active_tab.awaiting_first_result = false;
            editor::process_query_result(
                self,
                &message.query,
                message.connection_id,
                Some((message.headers.clone(), display_rows)),
                message.column_metadata.clone(),
            );
        } else if message.success {
            // Save query to history for multi-statement execution results (new_index > 0)
            sidebar_history::save_query_to_history(self, &message.query, message.connection_id);
        }

        // Baris hasil untuk tab aktif ada di state tampilan global; switch_to_tab
        // memindahkannya ke field tab saat berpindah, jadi tidak perlu di-clone ke sini.
        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
            active_tab.total_rows = self.actual_total_rows.unwrap_or(self.total_rows);
            active_tab.current_page = self.current_page;
            active_tab.page_size = self.page_size;
            active_tab.is_table_browse_mode = self.is_table_browse_mode;
            active_tab.base_query = self.current_base_query.clone();
            active_tab.result_table_name = self.current_table_name.clone();
        }

        self.query_execution_in_progress = false;
        self.extend_query_icon_hold();
    }
    pub fn set_active_tab_connection_with_database(
        &mut self,
        connection_id: Option<i64>,
        database_name: Option<String>,
    ) {
        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
            tab.connection_id = connection_id;
            tab.database_name = database_name;
        }

        // Eagerly open the connection pool when a connection is assigned to the active tab.
        // This restores previous behavior where opening a query file (with embedded connection_id)
        // would ensure the connection is ready before the user executes a query.
        if let Some(cid) = connection_id {
            // Update global current_connection_id so other components (e.g. spreadsheet) pick it up
            self.current_connection_id = Some(cid);

            // Open the pool in the background. This used to `block_on` the
            // quick-attempt path, which parked the UI thread inside the connect
            // itself — a slow server froze the whole app on connection select.
            // `ensure_background_pool_creation` is a no-op when a pool already
            // exists or one is already being created.
            crate::gui_glue::connection::ensure_background_pool_creation(self, cid);
        }
    }
    /// Menyimpan hasil query yang selesai ke tab yang sedang tidak ditampilkan.
    /// Data masuk ke field hasil milik tab tersebut, lalu `switch_to_tab`
    /// menukarnya ke tampilan saat user kembali ke tab itu.
    fn apply_result_to_background_tab(
        &mut self,
        tab_index: usize,
        mut message: connection::QueryResultMessage,
        was_paginated: bool,
        extra_messages: Option<Vec<connection::server_messages::ServerMessage>>,
    ) {
        let query_message = describe_query_outcome(&message);
        // Baris dipindahkan dari message; disalin hanya bila dua pemilik
        // benar-benar membutuhkannya (daftar result + state tampilan tab).
        let rows = std::mem::take(&mut message.rows);
        let row_count = rows.len();
        let mut rows = Some(rows);
        let stmt_type = models::structs::StatementType::from_sql(&message.query);
        let tab_title;
        {
            let Some(tab) = self.query_tabs.get_mut(tab_index) else {
                return;
            };
            tab_title = tab.title.clone();
            tab.has_executed_query = true;
            tab.query_message = query_message.clone();
            tab.query_message_is_error = !message.success;
            tab.last_executed_sql = message.query.clone();
            tab.last_statement_type = stmt_type;
            tab.last_affected_rows = message.affected_rows;

            let pushes_result = !(was_paginated && message.success);
            // Result yang di-pin dari run sebelumnya tidak dihitung: result
            // pertama batch ini tetap menjadi tampilan utama tab.
            let unpinned = tab.results.iter().filter(|r| !r.pinned).count();
            let is_primary = was_paginated || unpinned + usize::from(pushes_result) <= 1;
            let primary_index = if pushes_result {
                tab.results.len()
            } else {
                tab.active_result_index
            };
            if pushes_result {
                let new_index = tab.results.len();
                // `rows` (potongan halaman) tidak pernah dibaca dari daftar
                // result; sama seperti jalur tab aktif, hanya `all_rows` yang diisi.
                let all_rows = if is_primary {
                    rows.clone().unwrap_or_default()
                } else {
                    rows.take().unwrap_or_default()
                };
                tab.results.push(models::structs::QueryResult {
                    headers: message.headers.clone(),
                    rows: Vec::new(),
                    all_rows,
                    // Sama dengan jalur tab aktif: komentar baris pertama jadi judul.
                    table_name: if message.success {
                        connection::sql::result_title_from_query(&message.query)
                            .unwrap_or_else(|| format!("Result {}", new_index + 1))
                    } else {
                        "Error".to_string()
                    },
                    current_page: 0,
                    page_size: tab.page_size.max(1),
                    total_rows: row_count,
                    query_message: query_message.clone(),
                    query_message_is_error: !message.success,
                    execution_time_ms: message.duration.as_millis(),
                    column_metadata: message.column_metadata.clone(),
                    explain_plan_json: None,
                    pinned_columns: std::collections::HashSet::new(),
                    executed_sql: message.query.clone(),
                    statement_type: stmt_type,
                    affected_rows: message.affected_rows,
                    pinned: false,
                });
                if let Some(messages) = &extra_messages {
                    let page_size = tab.page_size;
                    tab.results.push(messages_result(
                        messages,
                        page_size,
                        &message.query,
                        stmt_type,
                    ));
                }
                if !is_primary {
                    // Statement berikutnya dalam batch hanya menambah tab hasil.
                    tab.active_result_index = tab.active_result_index.min(new_index);
                }
            }

            if is_primary {
                let rows = rows.take().unwrap_or_default();
                tab.active_result_index = primary_index;
                // Halaman server pagination adalah live view; selain itu
                // field hasil tab berisi result yang baru didorong.
                tab.result_shown = pushes_result;
                tab.live_stash = None;
                tab.awaiting_first_result = false;
                tab.result_headers = message.headers.clone();
                // `result_rows` menjadi halaman yang tampil saat user kembali ke
                // tab ini: untuk server pagination `rows` sudah satu halaman,
                // selain itu cukup halaman pertama (konsisten dengan jalur tab
                // aktif, dan tidak menyalin seluruh hasil). `result_all_rows`
                // menerima vektor aslinya tanpa salinan.
                tab.result_rows = if was_paginated {
                    rows.clone()
                } else {
                    let page_len = tab.page_size.max(1).min(rows.len());
                    rows[..page_len].to_vec()
                };
                tab.result_all_rows = rows;
                tab.result_column_metadata = message.column_metadata.clone();
                tab.total_rows = row_count;
                if !was_paginated {
                    tab.current_page = 0;
                }
                tab.result_table_name = if !message.success {
                    "Error".to_string()
                } else if row_count == 0 {
                    "Query executed successfully (no results)".to_string()
                } else {
                    format!("Query Results ({} rows)", row_count)
                };
            }
        }

        if message.success && !was_paginated {
            sidebar_history::save_query_to_history(self, &message.query, message.connection_id);
        }

        let summary = format!("“{}” finished: {}", tab_title, query_message);
        if message.success {
            self.toasts.info(summary);
        } else {
            self.toasts.error(summary);
        }
    }
    pub fn apply_paginated_query_result(&mut self, message: &connection::QueryResultMessage) {
        self.apply_paginated_rows(message.headers.clone(), message.rows.clone());
    }

    /// Terapkan satu halaman hasil server pagination ke tampilan. `rows`
    /// dipindahkan, jadi halaman hanya disalin sekali (untuk `all_table_data`).
    fn apply_paginated_rows(&mut self, headers: Vec<String>, rows: Vec<Vec<String>>) {
        // Halaman milik live view: jangan menimpa result pinned yang mungkin
        // sedang tampil.
        super::result_tabs::ensure_live_shown(self);
        self.current_table_headers = headers;
        self.current_table_data = rows;
        self.all_table_data = self.current_table_data.clone();
        self.total_rows = self.current_table_data.len();

        if self.total_rows == 0 {
            self.current_table_name = format!(
                "Query Results (page {} empty)",
                self.current_page.saturating_add(1)
            );
        } else {
            self.current_table_name = format!(
                "Query Results (page {} showing {} rows)",
                self.current_page.saturating_add(1),
                self.current_table_data.len()
            );
        }

        if let Some(active_tab) = self.query_tabs.get_mut(self.active_tab_index) {
            active_tab.total_rows = self.actual_total_rows.unwrap_or(self.total_rows);
        }
    }
    /// Offset byte lokasi error query terakhir di editor tab aktif, jika ada
    /// dan statement-nya masih ada di teks editor.
    pub fn error_location_in_editor(&self) -> Option<usize> {
        let (tab_id, location) = self.last_error_location.as_ref()?;
        let active_id = self.query_tabs.get(self.active_tab_index)?.id;
        if *tab_id != active_id {
            return None;
        }
        // Penanda diagnostik lebih presisi (token yang disebut pesan error).
        if let Some(span) = &self.diagnostics.execution_span {
            return Some(span.start);
        }
        connection::sql::locate_error_in_text(&self.editor.text, location)
    }

    /// Pindahkan kursor editor ke lokasi error query terakhir.
    pub fn jump_to_error_location(&mut self) {
        let Some(pos) = self.error_location_in_editor() else {
            self.toasts
                .info("The failing statement is no longer in the editor.");
            return;
        };
        let pos = pos.min(self.editor.text.len());
        self.multi_selection.clear();
        self.multi_selection.add_collapsed(pos);
        self.cursor_position = pos;
        self.selection_start = pos;
        self.selection_end = pos;
        self.selection_force_clear = true;
        self.pending_cursor_set = Some(pos);
        self.editor_focus_boost_frames = self.editor_focus_boost_frames.max(6);
    }

    /// True jika pool koneksi untuk `connection_id` sudah tersedia.
    pub fn connection_pool_ready(&self, connection_id: i64) -> bool {
        self.connection_pools.contains_key(&connection_id)
            || self
                .shared_connection_pools
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .contains_key(&connection_id)
    }

    /// Jalankan query di latar belakang dan tampilkan hasilnya di tab aktif,
    /// sama seperti tombol Run. Jika pool belum siap, query diantrekan dan
    /// dijalankan otomatis begitu koneksi terbentuk. Pengganti pemanggilan
    /// `execute_query_with_connection` yang memblokir UI.
    pub fn run_query_for_active_tab(&mut self, connection_id: i64, sql: String) {
        let Some(sql) = editor::env_or_block(self, connection_id, &sql) else {
            return;
        };
        // Sama seperti tombol Run: result pinned bertahan, sisanya diganti.
        super::result_tabs::begin_run(self);
        if !self.connection_pool_ready(connection_id) {
            crate::gui_glue::connection::ensure_background_pool_creation(self, connection_id);
            self.pool_wait_in_progress = true;
            self.pool_wait_connection_id = Some(connection_id);
            self.pool_wait_query = sql;
            self.pool_wait_started_at = Some(std::time::Instant::now());
            self.query_execution_in_progress = true;
            self.current_table_name = "Connecting… waiting for pool".to_string();
            return;
        }

        let job_id = self.jobs.allocate_id();
        let result = crate::gui_glue::connection::prepare_query_job(
            self,
            connection_id,
            sql.clone(),
            job_id,
        )
        .and_then(|job| {
            crate::gui_glue::connection::spawn_query_job(
                self,
                job,
                self.query_result_sender.clone(),
            )
        });
        match result {
            Ok(handle) => {
                self.jobs.active.insert(
                    job_id,
                    connection::QueryJobStatus {
                        job_id,
                        connection_id,
                        query_preview: sql.chars().take(80).collect(),
                        started_at: std::time::Instant::now(),
                        completed: false,
                    },
                );
                self.jobs.handles.insert(job_id, handle);
                self.query_execution_in_progress = true;
                self.current_table_name = "Running query…".to_string();
            }
            Err(err) => {
                log::warn!("Could not start query for active tab: {:?}", err);
                self.toasts
                    .error(format!("Query could not be started: {:?}", err));
                if self.jobs.active.is_empty() {
                    self.query_execution_in_progress = false;
                }
            }
        }
    }

    /// Jalankan query di latar belakang dan serahkan hasilnya ke `on_result`
    /// (sukses maupun gagal). Jika pool belum siap, query diantrekan sampai
    /// koneksi terbentuk, gagal, atau menunggu terlalu lama.
    pub fn run_query_with_callback(
        &mut self,
        connection_id: i64,
        sql: String,
        on_result: impl FnOnce(&mut super::Tabular, &connection::QueryResultMessage) + 'static,
    ) {
        let callback: super::QueryCallback = Box::new(on_result);
        if self.connection_pool_ready(connection_id) {
            self.spawn_callback_job(connection_id, sql, callback);
        } else {
            crate::gui_glue::connection::ensure_background_pool_creation(self, connection_id);
            self.jobs
                .deferred_callbacks
                .push(super::DeferredCallbackQuery {
                    connection_id,
                    sql,
                    callback,
                    queued_at: std::time::Instant::now(),
                });
            self.query_execution_in_progress = true;
        }
    }

    /// Jalankan statement simpan grid dalam satu transaksi (lihat
    /// `connection::atomic`), lalu panggil `callback` dengan hasilnya seperti
    /// job ber-callback biasa. Koneksi tanpa dukungan transaksi di sini
    /// (plugin, Redis, MongoDB) jatuh ke eksekusi statement-per-statement dengan
    /// peringatan; pool yang belum siap tidak menyimpan apa pun.
    pub(crate) fn run_grid_save(
        &mut self,
        connection_id: i64,
        statements: Vec<connection::atomic::TransactionalStatement>,
        callback: super::QueryCallback,
    ) {
        let joined = statements
            .iter()
            .map(|s| s.sql.as_str())
            .collect::<Vec<_>>()
            .join(";\n");
        // Tab manual-commit: perubahan grid ikut transaksi sesi yang terbuka
        // (savepoint di sesi), bukan di-commit lewat koneksi pool lain.
        let tx_tab = self
            .query_tabs
            .get(self.active_tab_index)
            .filter(|t| t.tx_mode && t.connection_id == Some(connection_id))
            .is_some();
        if tx_tab {
            self.run_grid_save_in_session(connection_id, statements, joined, callback);
            return;
        }
        let pool = self
            .connection_pools
            .get(&connection_id)
            .cloned()
            .or_else(|| {
                connection::pool::lock_or_recover(&self.shared_connection_pools)
                    .get(&connection_id)
                    .cloned()
            });
        let Some(pool) = pool else {
            // Pool belum siap: jangan turun ke eksekusi per statement (tidak atomik,
            // tanpa cek jumlah baris). Edit tetap di antrean; user menyimpan ulang.
            crate::gui_glue::connection::ensure_background_pool_creation(self, connection_id);
            self.toasts.warning(
                "Still connecting to the database. Nothing was saved; press Save again in a moment.",
            );
            return;
        };
        let Some(runtime) = self.runtime.clone() else {
            self.toasts
                .error("Nothing was saved: the background runtime is not available.");
            return;
        };
        if !connection::atomic::supports_transactions(&pool) {
            // Engine tanpa transaksi di sini (plugin, Redis, MongoDB): satu-satunya
            // jalur yang ada. Beri tahu bila lebih dari satu statement tidak atomik.
            log::warn!(
                "[GRID] connection {} does not support transactional save; running {} statement(s) one by one",
                connection_id,
                statements.len()
            );
            if statements.len() > 1 {
                self.toasts.warning(
                    "This connection does not support transactions: changes are saved one statement at a time, and a failure part-way will not undo earlier ones.",
                );
            }
            self.run_query_with_callback(connection_id, joined, callback);
            return;
        }

        let job_id = self.jobs.allocate_id();
        let sender = self.query_result_sender.clone();
        let wake = self.result_wake_hook();
        let tab_id = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        let timeout = (self.query_timeout_secs > 0)
            .then(|| std::time::Duration::from_secs(self.query_timeout_secs as u64));
        let query = joined.clone();
        let handle = runtime.spawn(async move {
            let started = std::time::Instant::now();
            let outcome =
                connection::atomic::execute_in_transaction(&pool, &statements, timeout).await;
            let (success, affected_rows, error) = match outcome {
                Ok(affected) => (true, Some(affected as usize), None),
                Err(e) => (false, None, Some(e.to_string())),
            };
            let message = connection::QueryResultMessage {
                partial: false,
                mongo_find: None,
                stopped: false,
                job_id,
                tab_id,
                connection_id,
                success,
                headers: if success {
                    Vec::new()
                } else {
                    vec!["Error".to_string()]
                },
                rows: error
                    .as_ref()
                    .map(|e| vec![vec![e.clone()]])
                    .unwrap_or_default(),
                error,
                duration: started.elapsed(),
                query,
                dba_special_mode: None,
                ast_debug_sql: None,
                ast_headers: None,
                affected_rows,
                column_metadata: None,
                truncated: false,
                error_location: None,
                timing: None,
                server_messages: Vec::new(),
            };
            connection::execute::send_and_wake(&sender, message, wake.as_ref());
        });
        self.jobs.active.insert(
            job_id,
            connection::QueryJobStatus {
                job_id,
                connection_id,
                query_preview: joined.chars().take(80).collect(),
                started_at: std::time::Instant::now(),
                completed: false,
            },
        );
        self.jobs.handles.insert(job_id, handle);
        self.jobs.callbacks.insert(job_id, callback);
        self.query_execution_in_progress = true;
        self.extend_query_icon_hold();
    }

    /// [`Self::run_grid_save`] untuk tab manual-commit: kirim `ExecuteBatch`
    /// ke sesi tab (dibuat bila belum ada). Hasilnya memanggil `callback`.
    fn run_grid_save_in_session(
        &mut self,
        connection_id: i64,
        statements: Vec<connection::atomic::TransactionalStatement>,
        joined: String,
        callback: super::QueryCallback,
    ) {
        let needs_new = self
            .query_tabs
            .get(self.active_tab_index)
            .map(|t| match &t.session {
                Some(s) => s.connection_id != connection_id || s.sender.is_closed(),
                None => true,
            })
            .unwrap_or(true);
        if needs_new {
            let database_name = self
                .query_tabs
                .get(self.active_tab_index)
                .and_then(|t| t.database_name.clone());
            if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index)
                && let Some(old) = tab.session.take()
            {
                old.close();
                tab.tx_active = false;
            }
            let session =
                crate::gui_glue::connection::spawn_session(self, connection_id, database_name);
            if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
                tab.session = session;
            }
        }
        let Some((tab_id, session)) = self
            .query_tabs
            .get(self.active_tab_index)
            .and_then(|t| t.session.clone().map(|s| (t.id, s)))
        else {
            crate::gui_glue::connection::ensure_background_pool_creation(self, connection_id);
            self.toasts.warning(
                "Still connecting to the database. Nothing was saved; press Save again in a moment.",
            );
            return;
        };
        let job_id = self.jobs.allocate_id();
        let changes = statements.len();
        self.jobs.active.insert(
            job_id,
            connection::QueryJobStatus {
                job_id,
                connection_id,
                query_preview: format!("[tx] {}", joined.chars().take(72).collect::<String>()),
                started_at: std::time::Instant::now(),
                completed: false,
            },
        );
        if !session.send(connection::session::SessionCommand::ExecuteBatch { job_id, statements }) {
            self.jobs.active.remove(&job_id);
            self.toasts.error(
                "Nothing was saved: the session connection is gone. Turn manual commit off and on again.",
            );
            return;
        }
        self.jobs.callbacks.insert(job_id, callback);
        self.jobs.grid_batches.insert(job_id, (tab_id, changes));
        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
            tab.tx_active = true;
        }
        self.query_execution_in_progress = true;
        self.extend_query_icon_hold();
    }

    fn spawn_callback_job(
        &mut self,
        connection_id: i64,
        sql: String,
        callback: super::QueryCallback,
    ) {
        let job_id = self.jobs.allocate_id();
        let result = crate::gui_glue::connection::prepare_query_job(
            self,
            connection_id,
            sql.clone(),
            job_id,
        )
        .and_then(|mut job| {
            job.options.save_to_history = false;
            job.options.split_result_sets = false;
            crate::gui_glue::connection::spawn_query_job(
                self,
                job,
                self.query_result_sender.clone(),
            )
        });
        match result {
            Ok(handle) => {
                self.jobs.active.insert(
                    job_id,
                    connection::QueryJobStatus {
                        job_id,
                        connection_id,
                        query_preview: sql.chars().take(80).collect(),
                        started_at: std::time::Instant::now(),
                        completed: false,
                    },
                );
                self.jobs.handles.insert(job_id, handle);
                self.jobs.callbacks.insert(job_id, callback);
                self.query_execution_in_progress = true;
                self.extend_query_icon_hold();
            }
            Err(err) => {
                let message = failed_query_message(
                    job_id,
                    connection_id,
                    &sql,
                    format!("Query could not be started: {:?}", err),
                );
                callback(self, &message);
            }
        }
    }

    /// Dipanggil setiap frame: jalankan query ber-callback yang pool-nya
    /// sudah siap, atau gagalkan jika koneksi error / menunggu lebih dari 60 detik.
    pub fn process_deferred_callback_queries(&mut self) {
        if self.jobs.deferred_callbacks.is_empty() {
            return;
        }
        let queued = std::mem::take(&mut self.jobs.deferred_callbacks);
        for item in queued {
            if self.connection_pool_ready(item.connection_id) {
                self.spawn_callback_job(item.connection_id, item.sql, item.callback);
            } else if let Some(err) = self.connection_errors.get(&item.connection_id).cloned() {
                let message = failed_query_message(
                    0,
                    item.connection_id,
                    &item.sql,
                    format!("Connection failed: {}", err),
                );
                (item.callback)(self, &message);
            } else if item.queued_at.elapsed() > std::time::Duration::from_secs(60) {
                let message = failed_query_message(
                    0,
                    item.connection_id,
                    &item.sql,
                    "Timed out waiting for the database connection".to_string(),
                );
                (item.callback)(self, &message);
            } else {
                self.jobs.deferred_callbacks.push(item);
            }
        }
        if self.jobs.deferred_callbacks.is_empty() && self.jobs.active.is_empty() {
            self.query_execution_in_progress = false;
        }
    }

    /// Kirim perintah cancel ke server (pg_cancel_backend / KILL QUERY) untuk
    /// job yang backend pid-nya sudah tercatat. `abort()` pada task saja hanya
    /// menghentikan penantian di klien, query tetap berjalan di server.
    /// Hook yang membangunkan UI ketika hasil sebuah job tiba di channel.
    /// `None` sebelum frame pertama (context egui belum tersedia).
    pub(crate) fn result_wake_hook(&self) -> Option<connection::types::ResultWakeHook> {
        let ctx = self.egui_ctx.clone()?;
        Some(std::sync::Arc::new(move || ctx.request_repaint()))
    }

    fn cancel_queries_on_server(&self, job_ids: &[u64]) {
        let Some(runtime) = self.runtime.clone() else {
            return;
        };
        for job_id in job_ids {
            let pid = connection::pool::lock_or_recover(&self.jobs.backend_pids)
                .get(job_id)
                .copied();
            // Pool yang belum dipromosikan ke `connection_pools` masih berada di
            // map bersama; job-nya tetap harus bisa dihentikan di server.
            let pool = self.jobs.active.get(job_id).and_then(|status| {
                self.connection_pools
                    .get(&status.connection_id)
                    .cloned()
                    .or_else(|| {
                        connection::pool::lock_or_recover(&self.shared_connection_pools)
                            .get(&status.connection_id)
                            .cloned()
                    })
            });
            // Job sesi (manual commit) tidak ada di registry pid; pid-nya ada
            // di handle sesi tab asalnya.
            let pid = pid.or_else(|| {
                let tab_id = self.jobs.tab_of.get(job_id).copied()?;
                let session = self
                    .query_tabs
                    .iter()
                    .find(|t| t.id == tab_id)?
                    .session
                    .as_ref()?;
                session.backend_pid()
            });
            if let (Some(pid), Some(pool)) = (pid, pool.as_ref()) {
                runtime.spawn(connection::execute::cancel_backend_query(pool.clone(), pid));
            }
            // SQL Server: kirim ATTENTION lewat cancel handle batch yang berjalan.
            if matches!(pool, Some(models::enums::DatabasePool::MsSQL(_)))
                && let Some(handle) = crate::driver_mssql::take_cancel_handle(*job_id)
            {
                runtime.spawn(async move {
                    match tokio::time::timeout(std::time::Duration::from_secs(5), handle.cancel())
                        .await
                    {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => log::warn!("[CANCEL] MsSQL cancel failed: {}", e),
                        Err(_) => log::warn!("[CANCEL] MsSQL cancel timed out"),
                    }
                });
            }
        }
    }

    /// Catat tab asal untuk job aktif yang belum tercatat (tab aktif saat
    /// ini, sama dengan yang dicap `prepare_query_job`) dan buang catatan job
    /// yang sudah selesai. Dipanggil tiap frame serta sebelum tab aktif
    /// berganti atau tab ditutup.
    /// Selaraskan `tx_active` tiap tab dengan status transaksi sebenarnya di
    /// koneksi sesi (BEGIN gagal, timeout, sesi mati). Selama ada job berjalan
    /// nilai optimistis `true` dari editor dipertahankan.
    /// Terapkan DDL view yang selesai diambil di latar ke tab asalnya.
    pub fn poll_view_ddl(&mut self) {
        let Some((tab_id, rx)) = &self.pending_view_ddl else {
            return;
        };
        let ddl = match rx.try_recv() {
            Ok(ddl) => ddl,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                "-- Unable to fetch view definition".to_string()
            }
        };
        let tab_id = *tab_id;
        self.pending_view_ddl = None;
        let is_active = self.query_tabs.get(self.active_tab_index).map(|t| t.id) == Some(tab_id);
        if let Some(tab) = self.query_tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.object_ddl = Some(ddl.clone());
        }
        if is_active {
            self.current_object_ddl = Some(ddl);
        }
    }

    pub fn sync_tab_tx_state(&mut self) {
        let idle = self.jobs.active.is_empty();
        for tab in &mut self.query_tabs {
            let open = tab.session.as_ref().is_some_and(|s| s.tx_open());
            if idle {
                tab.tx_active = open;
                // Commit/Rollback (tombol atau diketik) menutup transaksi:
                // perubahan grid tidak lagi menunggu.
                if !open {
                    self.jobs.tx_grid_pending.remove(&tab.id);
                }
            } else {
                tab.tx_active |= open;
            }
        }
    }

    pub fn sync_job_tabs(&mut self) {
        if self.jobs.active.is_empty() {
            self.jobs.tab_of.clear();
            return;
        }
        let active_tab_id = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        let jobs = &mut self.jobs;
        jobs.tab_of.retain(|id, _| jobs.active.contains_key(id));
        if let Some(tab_id) = active_tab_id {
            for id in jobs.active.keys() {
                jobs.tab_of.entry(*id).or_insert(tab_id);
            }
        }
    }

    /// Batalkan query yang hasilnya ditujukan ke panel hasil tab `tab_id`.
    /// Job ber-callback (simpan spreadsheet, structure editor, …) dibiarkan
    /// selesai karena pemanggilnya menunggu callback itu.
    pub fn cancel_jobs_of_tab(&mut self, tab_id: usize) -> usize {
        let ids: Vec<u64> = self
            .jobs
            .tab_of
            .iter()
            .filter(|(id, tab)| **tab == tab_id && !self.jobs.callbacks.contains_key(*id))
            .map(|(id, _)| *id)
            .collect();
        let mut cancelled = 0;
        for id in ids {
            self.jobs.tab_of.remove(&id);
            if self.cancel_query_job(id, false) {
                cancelled += 1;
            }
        }
        if cancelled > 0 {
            log::debug!(
                "[QUERY] {} job dibatalkan karena tab {} ditutup",
                cancelled,
                tab_id
            );
        }
        cancelled
    }

    /// Batalkan query milik tab yang sudah tidak ada lagi di `query_tabs`.
    pub fn cancel_jobs_of_closed_tabs(&mut self) {
        if self.jobs.tab_of.is_empty() {
            return;
        }
        let mut orphaned: Vec<usize> = self
            .jobs
            .tab_of
            .values()
            .copied()
            .filter(|tab_id| !self.query_tabs.iter().any(|t| t.id == *tab_id))
            .collect();
        orphaned.sort_unstable();
        orphaned.dedup();
        let mut cancelled = 0;
        for tab_id in orphaned {
            cancelled += self.cancel_jobs_of_tab(tab_id);
        }
        if cancelled > 0 {
            self.toasts.info(if cancelled == 1 {
                "Cancelled the running query of the closed tab.".to_string()
            } else {
                format!("Cancelled {} running queries of closed tabs.", cancelled)
            });
        }
    }

    pub fn cancel_active_query_job(&mut self, job_id: u64) -> bool {
        self.cancel_query_job(job_id, true)
    }

    /// Tombol Stop: hentikan pembacaan baris job dan simpan baris yang sudah
    /// terbaca (berbeda dengan Cancel yang membuang hasilnya).
    pub(crate) fn stop_query_job(&mut self, job_id: u64) -> bool {
        let Some(flag) = self.jobs.stop_flags.get(&job_id).cloned() else {
            return false;
        };
        flag.stop();
        // Server juga diminta berhenti (tanpa ini PostgreSQL terus mengirim
        // sisa baris ke koneksi). Error yang datang setelah Stop dikembalikan
        // eksekutor sebagai hasil terhenti berisi baris yang sudah terbaca.
        self.cancel_queries_on_server(&[job_id]);
        true
    }

    /// Batas baris untuk job yang sedang disiapkan: override sekali pakai
    /// dari "Run Without Row Limit", selain itu preferensi `max_result_rows`.
    pub(crate) fn effective_max_rows(&self) -> usize {
        self.next_run_max_rows
            .unwrap_or(self.max_result_rows)
            .max(1) as usize
    }

    /// Id job milik tab aktif (job yang belum terpetakan ke tab ikut dihitung,
    /// sama seperti `stop_active_tab_jobs`).
    pub(crate) fn active_tab_job_ids(&self) -> Vec<u64> {
        let active_tab = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        self.jobs
            .active
            .keys()
            .copied()
            .filter(|id| match self.jobs.tab_of.get(id) {
                Some(tab) => Some(*tab) == active_tab,
                None => true,
            })
            .collect()
    }

    /// Tombol Run yang sedang menjadi Stop: job yang membaca baris dihentikan
    /// dengan baris yang sudah terbaca tetap ditampilkan; job lain dibatalkan.
    pub(crate) fn halt_active_tab_jobs(&mut self) -> usize {
        let ids = self.active_tab_job_ids();
        ids.into_iter()
            .filter(|id| self.stop_query_job(*id) || self.cancel_active_query_job(*id))
            .count()
    }

    /// Stop untuk semua job tab aktif (menu Query > Stop Fetching).
    pub(crate) fn stop_active_tab_jobs(&mut self) -> usize {
        let active_tab = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        let ids: Vec<u64> = self
            .jobs
            .stop_flags
            .keys()
            .copied()
            .filter(|id| match self.jobs.tab_of.get(id) {
                Some(tab) => Some(*tab) == active_tab,
                None => true,
            })
            .collect();
        let stopped = ids
            .into_iter()
            .filter(|id| self.stop_query_job(*id))
            .count();
        if stopped == 0 {
            self.toasts.info("No running query to stop in this tab");
        }
        stopped
    }

    /// Pesan sementara berisi baris pertama: tampilkan di grid tab aktif
    /// tanpa menyelesaikan job; pesan akhir job yang sama menggantikannya.
    fn apply_partial_result(&mut self, message: connection::QueryResultMessage) {
        let id = message.job_id;
        // Job sudah selesai/dibatalkan, job ber-callback, atau halaman server
        // pagination: pesan sementara tidak dipakai.
        if !self.jobs.active.contains_key(&id)
            || self.jobs.callbacks.contains_key(&id)
            || self.jobs.paginated.contains(&id)
        {
            return;
        }
        let active_tab = self.query_tabs.get(self.active_tab_index).map(|t| t.id);
        if message.tab_id.is_some() && message.tab_id != active_tab {
            return;
        }
        let n = message.rows.len();
        // Baris sementara menimpa grid: grid bukan lagi result pinned yang
        // tadi tampil. Tanda menunggu hasil pertama dibiarkan.
        if let Some(tab) = self.query_tabs.get_mut(self.active_tab_index) {
            tab.result_shown = false;
            tab.live_stash = None;
        }
        self.current_table_headers = message.headers;
        crate::data_table::update_pagination_data(self, message.rows);
        self.current_table_name = format!("Loading… first {n} rows");
    }

    /// Batalkan satu job. `announce` = tampilkan toast dan ubah caption hasil
    /// tab aktif; dimatikan saat job dibatalkan karena tabnya ditutup (tab
    /// aktif bisa saja tab lain).
    fn cancel_query_job(&mut self, job_id: u64, announce: bool) -> bool {
        self.prune_cancelled_jobs();

        let mut server_side_ids = vec![job_id];
        if let Some((ids, _)) = self
            .jobs
            .batches
            .iter()
            .find(|(ids, _)| ids.contains(&job_id))
        {
            server_side_ids.extend(ids.iter().copied().filter(|id| *id != job_id));
        }
        self.cancel_queries_on_server(&server_side_ids);

        let preview_text = self
            .jobs
            .active
            .get(&job_id)
            .map(|status| status.query_preview.replace('\n', " "));

        let mut cancelled = false;
        if let Some(handle) = self.jobs.handles.remove(&job_id) {
            handle.abort();
            cancelled = true;
        }

        // A sequential batch runs on one task: cancelling any member job
        // aborts the entire batch and cleans up the sibling statements.
        if let Some(pos) = self
            .jobs
            .batches
            .iter()
            .position(|(ids, _)| ids.contains(&job_id))
        {
            let (member_ids, abort) = self.jobs.batches.remove(pos);
            abort.abort();
            cancelled = true;
            for member in member_ids {
                if member != job_id {
                    self.jobs.active.remove(&member);
                    self.jobs.handles.remove(&member);
                    self.jobs
                        .cancelled
                        .insert(member, std::time::Instant::now());
                }
            }
        }

        self.jobs.stop_flags.remove(&job_id);
        let had_status = self.jobs.active.remove(&job_id).is_some();
        let was_paginated = self.jobs.paginated.remove(&job_id);

        if had_status || was_paginated || cancelled {
            self.jobs
                .cancelled
                .insert(job_id, std::time::Instant::now());

            if self.jobs.active.is_empty() {
                self.query_execution_in_progress = false;
                self.extend_query_icon_hold();
            }

            if !was_paginated && announce {
                if let Some(preview) = preview_text.filter(|p| !p.is_empty()) {
                    let truncated: String = if preview.chars().count() > 80 {
                        preview.chars().take(80).collect::<String>() + "…"
                    } else {
                        preview
                    };
                    self.toasts
                        .info(format!("Query cancelled: {}", truncated.trim()));
                } else {
                    self.toasts.info("Query cancelled.");
                }
                self.current_table_name = "Query cancelled".to_string();
            }

            true
        } else {
            false
        }
    }
    pub fn cancel_all_active_query_jobs(&mut self) {
        let job_ids: Vec<u64> = self.jobs.active.keys().cloned().collect();
        for job_id in job_ids {
            self.cancel_active_query_job(job_id);
        }
        self.jobs.active.clear();
        self.jobs.handles.clear();
        self.jobs.batches.clear();
        self.query_execution_in_progress = false;
        self.current_table_name = "All queries cancelled".to_string();
        self.extend_query_icon_hold();
    }
    pub fn prune_cancelled_jobs(&mut self) {
        let now = std::time::Instant::now();
        let ttl = std::time::Duration::from_secs(30);
        self.jobs
            .cancelled
            .retain(|_, timestamp| now.duration_since(*timestamp) < ttl);
    }
    pub(crate) fn extend_query_icon_hold(&mut self) {
        self.query_icon_hold_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(900));
    }
}

/// Helper format durasi waktu yang ramah developer: '14ms' atau '1.240s'
pub(crate) fn format_duration_human(duration_ms: u128) -> String {
    if duration_ms < 1000 {
        format!("{}ms", duration_ms)
    } else {
        format!("{}.{:03}s", duration_ms / 1000, duration_ms % 1000)
    }
}

/// Baris status untuk query yang selesai: menyertakan jenis statement (SELECT/UPDATE/DDL),
/// durasi eksekusi, serta jumlah baris returned/affected atau teks error.
pub(crate) fn describe_query_outcome(message: &connection::QueryResultMessage) -> String {
    if !message.success {
        return format!(
            "Error: {}",
            message.error.as_deref().unwrap_or("Unknown error")
        );
    }
    let duration_str = format_duration_human(message.duration.as_millis());
    let stmt_type = models::structs::StatementType::from_sql(&message.query);

    let count = match message.affected_rows {
        Some(n) => format!("{} row(s) affected", n),
        None if message.truncated => {
            format!("first {} row(s) returned (truncated)", message.rows.len())
        }
        None => format!("{} row(s) returned", message.rows.len()),
    };

    let type_str = stmt_type.as_str();
    let mut text = if stmt_type == models::structs::StatementType::Other {
        format!("Query completed in {} • {}", duration_str, count)
    } else {
        format!("{} completed in {} • {}", type_str, duration_str, count)
    };
    let n = message.server_messages.len();
    if n > 0 {
        text.push_str(&format!(
            " • {n} server message{}",
            if n == 1 { "" } else { "s" }
        ));
    }
    text
}

/// Header tabel pesan server.
pub(crate) const SERVER_MESSAGE_HEADERS: [&str; 2] = ["Severity", "Message"];

fn server_message_rows(
    messages: &[connection::server_messages::ServerMessage],
) -> Vec<Vec<String>> {
    messages
        .iter()
        .map(|m| vec![m.severity.clone(), m.text.clone()])
        .collect()
}

/// Statement sukses tanpa result set (blok `DO`, `EXEC` yang hanya `PRINT`)
/// menampilkan pesan servernya sebagai hasil dan mengembalikan `None`. Selain
/// itu pesan dikembalikan untuk tab hasil "Messages" tambahan.
pub(crate) fn take_server_messages_for_display(
    message: &mut connection::QueryResultMessage,
    was_paginated: bool,
) -> Option<Vec<connection::server_messages::ServerMessage>> {
    if message.server_messages.is_empty() || was_paginated {
        return None;
    }
    if message.success && message.headers.is_empty() && message.rows.is_empty() {
        message.headers = SERVER_MESSAGE_HEADERS
            .iter()
            .map(|h| h.to_string())
            .collect();
        message.rows = server_message_rows(&message.server_messages);
        message.column_metadata = None;
        return None;
    }
    Some(message.server_messages.clone())
}

fn messages_result(
    messages: &[connection::server_messages::ServerMessage],
    page_size: usize,
    sql: &str,
    statement_type: models::structs::StatementType,
) -> models::structs::QueryResult {
    let rows = server_message_rows(messages);
    models::structs::QueryResult {
        headers: SERVER_MESSAGE_HEADERS
            .iter()
            .map(|h| h.to_string())
            .collect(),
        rows: Vec::new(),
        total_rows: rows.len(),
        all_rows: rows,
        table_name: "Messages".to_string(),
        current_page: 0,
        page_size: page_size.max(1),
        query_message: connection::server_messages::format_for_panel(messages),
        query_message_is_error: false,
        execution_time_ms: 0,
        column_metadata: None,
        explain_plan_json: None,
        pinned_columns: std::collections::HashSet::new(),
        executed_sql: sql.to_string(),
        statement_type,
        affected_rows: None,
        pinned: false,
    }
}

/// Pesan hasil gagal untuk query yang tidak sempat dijalankan.
pub(crate) fn failed_query_message(
    job_id: u64,
    connection_id: i64,
    sql: &str,
    error: String,
) -> connection::QueryResultMessage {
    connection::QueryResultMessage {
        partial: false,
        mongo_find: None,
        stopped: false,
        job_id,
        tab_id: None,
        connection_id,
        success: false,
        headers: vec!["Error".to_string()],
        rows: vec![vec![error.clone()]],
        error: Some(error),
        duration: std::time::Duration::ZERO,
        query: sql.to_string(),
        dba_special_mode: None,
        ast_debug_sql: None,
        ast_headers: None,
        affected_rows: None,
        column_metadata: None,
        truncated: false,
        error_location: None,
        timing: None,
        server_messages: Vec::new(),
    }
}

#[cfg(test)]
mod server_message_tests {
    use super::*;
    use crate::connection::server_messages::ServerMessage;

    fn msg(headers: &[&str], success: bool) -> connection::QueryResultMessage {
        let mut m =
            failed_query_message(1, 1, "DO $$ BEGIN RAISE NOTICE 'x'; END $$", String::new());
        m.success = success;
        m.error = None;
        m.headers = headers.iter().map(|h| h.to_string()).collect();
        m.rows = if headers.is_empty() {
            vec![]
        } else {
            vec![vec!["1".into()]]
        };
        m.server_messages = vec![ServerMessage {
            severity: "NOTICE".into(),
            text: "x".into(),
        }];
        m
    }

    #[test]
    fn statement_without_result_set_shows_messages_as_result() {
        let mut m = msg(&[], true);
        assert!(take_server_messages_for_display(&mut m, false).is_none());
        assert_eq!(m.headers, vec!["Severity", "Message"]);
        assert_eq!(m.rows, vec![vec!["NOTICE".to_string(), "x".to_string()]]);
        assert!(describe_query_outcome(&m).ends_with("• 1 server message"));
    }

    #[test]
    fn statement_with_rows_gets_extra_messages_tab() {
        let mut m = msg(&["v"], true);
        let extra = take_server_messages_for_display(&mut m, false).unwrap();
        assert_eq!(extra.len(), 1);
        assert_eq!(m.headers, vec!["v"]);
        let r = messages_result(&extra, 100, "q", models::structs::StatementType::Select);
        assert_eq!(r.table_name, "Messages");
        assert_eq!(r.total_rows, 1);
    }

    #[test]
    fn errors_keep_messages_in_extra_tab_and_pagination_skips() {
        let mut m = msg(&["Error"], false);
        assert!(take_server_messages_for_display(&mut m, false).is_some());
        let mut p = msg(&[], true);
        assert!(take_server_messages_for_display(&mut p, true).is_none());
        assert!(p.headers.is_empty());
    }
}

/// Status setelah Stop: berapa baris yang disimpan.
/// Label toolbar transaksi: perubahan grid yang menunggu Commit/Rollback.
pub(crate) fn grid_pending_label(changes: usize) -> String {
    match changes {
        1 => "1 grid change pending in transaction".to_string(),
        n => format!("{n} grid changes pending in transaction"),
    }
}

pub(crate) fn stopped_status(rows: usize) -> String {
    format!("Stopped after {rows} rows (more rows were available)")
}

#[cfg(test)]
mod grid_tx_tests {
    use super::*;
    use crate::connection::atomic::TransactionalStatement;
    use crate::connection::session::{SessionCommand, SessionHandle};

    fn app(
        tx_mode: bool,
    ) -> (
        super::super::Tabular,
        tokio::sync::mpsc::UnboundedReceiver<SessionCommand>,
    ) {
        let mut t = super::super::Tabular::new();
        t.connections.push(models::structs::ConnectionConfig {
            id: Some(41),
            connection_type: models::enums::DatabaseType::SQLite,
            // Bila pool dibuat di latar belakang: database di memori saja.
            database: "sqlite::memory:".into(),
            ..Default::default()
        });
        let rt = crate::runtime::shared().expect("runtime");
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let abort = rt.spawn(async {}).abort_handle();
        let idx = t.active_tab_index;
        t.query_tabs[idx].connection_id = Some(41);
        t.query_tabs[idx].tx_mode = tx_mode;
        t.query_tabs[idx].session = Some(SessionHandle {
            connection_id: 41,
            sender: tx,
            abort,
            backend_pid: Default::default(),
            tx_open: Default::default(),
        });
        (t, rx)
    }

    fn update() -> Vec<TransactionalStatement> {
        vec![TransactionalStatement {
            sql: "UPDATE t SET name = 'b' WHERE id = 1".into(),
            expected_rows: Some(1),
        }]
    }

    #[test]
    fn grid_save_in_tx_mode_targets_session() {
        let (mut t, mut rx) = app(true);
        t.run_grid_save(41, update(), Box::new(|_, _| {}));
        let Ok(SessionCommand::ExecuteBatch { job_id, statements }) = rx.try_recv() else {
            panic!("expected ExecuteBatch");
        };
        assert_eq!(statements, update());
        assert!(t.jobs.callbacks.contains_key(&job_id));
        assert!(t.jobs.handles.is_empty(), "no pool job");
        let tab_id = t.query_tabs[t.active_tab_index].id;
        assert_eq!(t.jobs.grid_batches.get(&job_id), Some(&(tab_id, 1)));
    }

    #[test]
    fn grid_save_outside_tx_mode_uses_pool() {
        let (mut t, mut rx) = app(false);
        t.run_grid_save(41, update(), Box::new(|_, _| {}));
        assert!(rx.try_recv().is_err(), "the session is not used");
        assert!(t.jobs.grid_batches.is_empty());
    }

    #[test]
    fn grid_batch_result_counts_pending_changes() {
        let (mut t, _rx) = app(true);
        let tab_id = t.query_tabs[t.active_tab_index].id;
        t.jobs.grid_batches.insert(7, (tab_id, 3));
        let mut ok = failed_query_message(7, 41, "UPDATE", String::new());
        ok.success = true;
        ok.error = None;
        t.handle_query_result_message(ok);
        assert_eq!(t.jobs.tx_grid_pending.get(&tab_id), Some(&3));
        // Transaksi sudah tidak terbuka (Commit/Rollback): hitungan hilang.
        t.sync_tab_tx_state();
        assert!(t.jobs.tx_grid_pending.is_empty());
    }

    #[test]
    fn grid_pending_label_text() {
        assert_eq!(
            grid_pending_label(1),
            "1 grid change pending in transaction"
        );
        assert_eq!(
            grid_pending_label(4),
            "4 grid changes pending in transaction"
        );
    }
}

#[cfg(test)]
mod stop_tests {
    use super::*;

    fn rows(n: usize) -> Vec<Vec<String>> {
        (0..n).map(|i| vec![i.to_string()]).collect()
    }

    #[test]
    fn partial_message_then_final_replaces_rows() {
        let mut t = super::super::Tabular::new();
        let tab_id = t.query_tabs[t.active_tab_index].id;
        t.jobs.active.insert(
            41,
            connection::QueryJobStatus {
                job_id: 41,
                connection_id: 1,
                query_preview: "SELECT g".into(),
                started_at: std::time::Instant::now(),
                completed: false,
            },
        );
        let mut partial = failed_query_message(41, 1, "SELECT g", String::new());
        partial.tab_id = Some(tab_id);
        partial.success = true;
        partial.error = None;
        partial.partial = true;
        partial.truncated = true;
        partial.headers = vec!["g".into()];
        partial.rows = rows(500);
        t.handle_query_result_message(partial.clone());
        assert_eq!(t.all_table_data.len(), 500, "first rows shown early");
        assert!(t.jobs.active.contains_key(&41), "job still running");

        let mut last = partial;
        last.partial = false;
        last.truncated = false;
        last.rows = rows(800);
        t.handle_query_result_message(last);
        assert_eq!(t.all_table_data.len(), 800);
        assert!(!t.jobs.active.contains_key(&41));
    }

    #[test]
    fn stopped_status_text() {
        assert_eq!(
            stopped_status(1234),
            "Stopped after 1234 rows (more rows were available)"
        );
    }

    #[test]
    fn stop_sets_the_flag_and_keeps_the_job() {
        let mut t = super::super::Tabular::new();
        let flag = connection::types::StopFlag::default();
        t.jobs.stop_flags.insert(5, flag.clone());
        assert!(t.stop_query_job(5));
        assert!(flag.is_stopped());
        assert!(!t.stop_query_job(6), "unknown job");
    }
}
