use crate::data_table::json_tree::ResponseView;
use crate::models::structs::{
    CodeLang, HttpAuthType, HttpBodyType, HttpClientResponse, HttpClientState, HttpMethod,
    HttpRequestTab, HttpResponseTab, RequestKind,
};
use eframe::egui;
use std::sync::{Arc, Mutex, mpsc};

// ─── Persistence ─────────────────────────────────────────────────────────────

pub fn save_http_state(connection_id: i64, state: &HttpClientState) {
    let dir = crate::directory::get_app_data_dir().join("http_state");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }

    // Store auth secrets in the encrypted store; replace with sentinel in JSON.
    let mut persisted = state.clone();
    persisted.bearer_token = crate::secrets::store_or_keep(
        &crate::secrets::http_secret_name(connection_id, "bearer_token"),
        &state.bearer_token,
    );
    persisted.basic_pass = crate::secrets::store_or_keep(
        &crate::secrets::http_secret_name(connection_id, "basic_pass"),
        &state.basic_pass,
    );
    persisted.api_key_value = crate::secrets::store_or_keep(
        &crate::secrets::http_secret_name(connection_id, "api_key_value"),
        &state.api_key_value,
    );
    for (field, value) in persisted.auth.secret_fields_mut() {
        *value = crate::secrets::store_or_keep(
            &crate::secrets::http_secret_name(connection_id, field),
            value,
        );
    }

    let path = dir.join(format!("{}.json", connection_id));
    let result = serde_json::to_string_pretty(&persisted)
        .map_err(|e| e.to_string())
        .and_then(|json| {
            crate::directory::write_file_atomically(&path, json.as_bytes())
                .map_err(|e| e.to_string())
        });
    if let Err(e) = result {
        log::error!(
            "Failed to save HTTP request state to {}: {}",
            path.display(),
            e
        );
    }
}

pub fn load_http_state(connection_id: i64) -> Option<HttpClientState> {
    let path = crate::directory::get_app_data_dir()
        .join("http_state")
        .join(format!("{}.json", connection_id));
    let json = std::fs::read_to_string(path).ok()?;
    let mut state: HttpClientState = serde_json::from_str(&json).ok()?;

    // Resolve secrets (handles sentinel values and migrates legacy plaintext).
    let (bt, bt_rewrite) = crate::secrets::resolve_stored(
        &crate::secrets::http_secret_name(connection_id, "bearer_token"),
        &state.bearer_token,
    );
    state.bearer_token = bt;

    let (bp, bp_rewrite) = crate::secrets::resolve_stored(
        &crate::secrets::http_secret_name(connection_id, "basic_pass"),
        &state.basic_pass,
    );
    state.basic_pass = bp;

    let (akv, akv_rewrite) = crate::secrets::resolve_stored(
        &crate::secrets::http_secret_name(connection_id, "api_key_value"),
        &state.api_key_value,
    );
    state.api_key_value = akv;

    let mut extra_rewrite = false;
    for (field, value) in state.auth.secret_fields_mut() {
        let (resolved, rewrite) = crate::secrets::resolve_stored(
            &crate::secrets::http_secret_name(connection_id, field),
            value,
        );
        *value = resolved;
        extra_rewrite |= rewrite.is_some();
    }

    // If any field was legacy plaintext, rewrite the JSON file with sentinels.
    if bt_rewrite.is_some() || bp_rewrite.is_some() || akv_rewrite.is_some() || extra_rewrite {
        save_http_state(connection_id, &state);
    }

    // Load saved workspaces (collections) from disk.
    state.workspaces = crate::http_collection::load_workspaces();

    Some(state)
}

// ─── Public entry-point called from window_egui ─────────────────────────────

/// Backend AI yang siap dipakai, atau alasan kenapa belum bisa dipakai
/// (ditampilkan apa adanya di UI).
pub type AiBackend = Result<crate::ai_assistant::ChatBackend, String>;

type Toasts = crate::window_egui::notifications::ToastManager;

/// Render the HTTP client panel.
/// Returns `true` if the user just saved a request to a collection workspace
/// (so the caller can reload `app.yaak_workspaces` from disk).
pub fn render_http_client(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut Toasts,
    connection_id: Option<i64>,
    ai: &AiBackend,
    env_store: &mut crate::http_env::HttpEnvStore,
    env_scope: &crate::http_env::HttpEnvScopeInfo,
    collections: &[crate::http_collection::HttpWorkspace],
    net: &crate::http_send::HttpNet,
) -> bool {
    // Auth "Inherit from Parent" selalu dihitung dari collection terkini
    // aplikasi, bukan salinan di tab yang bisa kosong atau basi.
    crate::http_send::refresh_live_parent_auth(state, collections);
    ui.style_mut().visuals.selection.bg_fill = crate::window_egui::style::theme_accent(ui.ctx());
    ui.style_mut().visuals.selection.stroke.color = egui::Color32::WHITE;

    // Resolusi environment host aktif (Folder → Workspace → Global).
    state.resolved_env = env_store.resolve(env_scope);
    if let Some(res) = &state.resolved_env {
        let host = res.normalized_host();
        if !host.is_empty() {
            state
                .env_vars
                .entry("base_url".to_string())
                .or_insert_with(|| host.clone());
            state.env_vars.entry("host".to_string()).or_insert(host);
        }
    }

    // Koneksi WebSocket/SSE: ambil event baru, putus bila jenis berubah.
    crate::window_egui::http_stream_ui::poll(state, net, ui.ctx());

    // Poll background thread for a completed response
    if state.is_loading {
        let received: Option<HttpClientResponse> = state
            .response_receiver
            .as_ref()
            .and_then(|rx| rx.try_lock().ok()?.try_recv().ok());

        if let Some(resp) = received {
            apply_response(state, resp);
        } else {
            // Timer live di panel response butuh repaint berkala.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    if state.ai.is_busy() {
        if let Some((task, reply)) = state.ai.poll() {
            apply_ai_reply(state, task, reply, toasts);
        } else {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    // Cmd/Ctrl+Enter mengirim request dari mana pun di panel ini.
    if !state.show_save_dialog
        && state.save_example_dialog.is_none()
        && !state.show_code_dialog
        && !state.pending_prod_confirm
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter))
    {
        // Di composer WebSocket yang terbuka: kirim pesan; selain itu kirim
        // request atau buka koneksi.
        if state.kind == RequestKind::WebSocket
            && state.stream.composer_focused
            && state.stream.status == crate::http_stream::StreamStatus::Open
        {
            crate::window_egui::http_stream_ui::send_composer(state, toasts);
        } else if can_send(state) {
            trigger_send(state, net);
        }
    }

    // Tab langkah integration test: variabel suite/run ikut dipakai saat kirim.
    if let Some(step) = &state.test_step {
        for (k, v) in &step.vars {
            state.env_vars.insert(k.clone(), v.clone());
        }
    }

    let mut workspaces_saved = false;

    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            if state.test_step.is_some() {
                render_test_step_banner(ui, state, toasts);
                ui.add_space(8.0);
            }
            if render_url_bar(ui, state, toasts, connection_id, env_store, env_scope, net) {
                workspaces_saved = true;
            }
            render_env_url_preview(ui, state, toasts);
            if state.ai.bar_open {
                ui.add_space(8.0);
                render_ai_bar(ui, state, ai);
            }
            ui.add_space(10.0);
            render_split_panels(ui, state, toasts, ai, net);
        });

    // Render the save dialog (outside the Frame so it can float as a Window)
    if render_save_dialog(ui, state, toasts, connection_id) {
        workspaces_saved = true;
    }

    if render_save_example_dialog(ui, state, toasts) {
        workspaces_saved = true;
    }

    // Render the "Copy as Code" dialog (outside the Frame so it can float as a Window)
    render_code_dialog(ui, state, toasts);

    // Konfirmasi keamanan untuk write request ke Production.
    render_prod_confirm_dialog(ui, state, net);

    workspaces_saved
}

/// Banner tab yang mengedit langkah integration test.
fn render_test_step_banner(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    let Some(step) = state.test_step.clone() else {
        return;
    };
    let accent = crate::window_egui::style::theme_accent(ui.ctx());
    egui::Frame::NONE
        .fill(accent.gamma_multiply(0.12))
        .stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.5)))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui_icons::icons::ICON_FACT_CHECK
                        .rich_text()
                        .color(accent),
                );
                ui.label(
                    egui::RichText::new(format!("Integration test step: {}", step.label)).strong(),
                );
                ui.label(
                    egui::RichText::new(format!(
                        "Save ({}S) writes the request back to the step. {{{{variables}}}} come from the suite and the last run.",
                        mod_key()
                    ))
                    .small()
                    .color(ui.visuals().weak_text_color()),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(crate::diagram_repo::accent_button(ui, "Save to step"))
                        .clicked()
                    {
                        save_test_step(state, toasts);
                    }
                });
            });
        });
}

/// Tulis request tab ini kembali ke langkah suite.
fn save_test_step(
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    let Some(step) = state.test_step.clone() else {
        return;
    };
    let snapshot = crate::http_collection::snapshot_from_state(state, "");
    match crate::http_tests::update_step_request(&step.suite_id, &step.step_id, snapshot) {
        Ok(name) => toasts.success(format!("Saved test step '{name}'")),
        Err(e) => toasts.error(e),
    }
}

pub(crate) fn can_send(state: &HttpClientState) -> bool {
    !state.is_loading && !state.url.trim().is_empty()
}

/// Label modifier shortcut sesuai platform (`⌘` ada di font Proportional).
pub(crate) fn mod_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

const ALL_METHODS: [HttpMethod; 7] = [
    HttpMethod::GET,
    HttpMethod::POST,
    HttpMethod::PUT,
    HttpMethod::PATCH,
    HttpMethod::DELETE,
    HttpMethod::HEAD,
    HttpMethod::OPTIONS,
];

// ─── Bantuan AI (agy / Claude Code / API) ──────────────────────────────────

/// Nama backend AI untuk ditampilkan ke user.
fn ai_backend_label(backend: &crate::ai_assistant::ChatBackend) -> &'static str {
    match backend.backend {
        crate::config::AiBackend::Api => backend.provider.display_name(),
        crate::config::AiBackend::Cli => backend.cli.kind.display_name(),
    }
}

fn ai_consent_id() -> egui::Id {
    egui::Id::new("http_ai_consent_v1")
}

/// User sudah menyetujui bahwa request (tanpa secret) dikirim ke backend AI.
fn ai_consent_given(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.get_persisted::<bool>(ai_consent_id()))
        .unwrap_or(false)
}

/// Pemberitahuan sekali pakai sebelum data request pertama kali dikirim ke AI.
/// Mengembalikan `true` bila user sudah setuju.
fn render_ai_consent(ui: &mut egui::Ui, backend_label: &str) -> bool {
    use crate::window_egui::style;
    if ai_consent_given(ui.ctx()) {
        return true;
    }
    let ctx = ui.ctx().clone();
    style::ai_notice_frame(style::theme_info(&ctx)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(
            egui::RichText::new(format!(
                "{}  The request (URL, headers, body) and response are sent to {backend_label}. \
Tokens, passwords, cookies and other secrets are replaced with {} first.",
                egui_icons::icons::ICON_SHIELD.codepoint,
                crate::http_ai::REDACTED
            ))
            .size(12.0),
        );
        ui.add_space(6.0);
        if ui.add(style::btn_secondary("Got it, continue")).clicked() {
            ctx.data_mut(|d| d.insert_persisted(ai_consent_id(), true));
        }
    });
    false
}

fn start_ai_task(
    state: &mut HttpClientState,
    task: crate::http_ai::HttpAiTask,
    backend: &crate::ai_assistant::ChatBackend,
) {
    let (system, user) = crate::http_ai::build_prompts(task, state, &state.ai.prompt);
    log::info!(
        "[HTTP] AI task '{}' via {}",
        task.label(),
        ai_backend_label(backend)
    );
    let rx = crate::ai_assistant::request_text(backend, system, user);
    state.ai.start(task, rx);
    if task == crate::http_ai::HttpAiTask::ExplainResponse {
        state.response_tab = HttpResponseTab::Ai;
    }
}

fn apply_ai_reply(
    state: &mut HttpClientState,
    task: crate::http_ai::HttpAiTask,
    reply: Result<String, String>,
    toasts: &mut Toasts,
) {
    use crate::http_ai::{self, HttpAiTask};
    let reply = match reply {
        Ok(text) => text,
        Err(e) => {
            log::warn!("[HTTP] AI task '{}' failed: {}", task.label(), e);
            state.ai.error = Some(e);
            return;
        }
    };
    match task {
        HttpAiTask::ExplainResponse => {
            state.ai.explanation = Some(reply.trim().to_string());
            state.response_tab = HttpResponseTab::Ai;
        }
        HttpAiTask::GenerateBody => match http_ai::extract_json(&reply) {
            Ok(json) => {
                state.body_type = HttpBodyType::Json;
                state.body_text = json;
                state.active_tab = HttpRequestTab::Body;
                state.ai.prompt.clear();
                toasts.success("Body generated by AI");
            }
            Err(e) => state.ai.error = Some(e),
        },
        HttpAiTask::BuildRequest => {
            let Some(curl) = http_ai::extract_curl(&reply) else {
                state.ai.error = Some("The AI reply did not contain a curl command".to_string());
                return;
            };
            match http_ai::apply_generated_curl(state, &curl) {
                Ok(warnings) => {
                    state.ai.prompt.clear();
                    toasts.success("Request built by AI. Review it, then press Send.");
                    for w in warnings {
                        toasts.warning(w);
                    }
                }
                Err(e) => state.ai.error = Some(format!("Could not apply the AI request: {e}")),
            }
        }
    }
}

/// Bar prompt AI di bawah URL bar: pilih tugas, tulis instruksi, jalankan.
fn render_ai_bar(ui: &mut egui::Ui, state: &mut HttpClientState, ai: &AiBackend) {
    use crate::http_ai::HttpAiTask;
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    let muted = style::nav_text_muted(&ctx);

    egui::Frame::new()
        .fill(style::ai_surface(&ctx))
        .stroke(egui::Stroke::new(1.0, style::ai_border(&ctx)))
        .corner_radius(8.0)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let backend = match ai {
                Ok(b) => b,
                Err(msg) => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "{}  {msg}",
                                egui_icons::icons::ICON_INFO.codepoint
                            ))
                            .size(12.0)
                            .color(muted),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if style::ai_icon_button(
                                ui,
                                egui_icons::icons::ICON_CLOSE.codepoint,
                                "Close",
                            )
                            .clicked()
                            {
                                state.ai.bar_open = false;
                            }
                        });
                    });
                    return;
                }
            };
            let label = ai_backend_label(backend);
            if !render_ai_consent(ui, label) {
                return;
            }

            let busy = state.ai.is_busy();
            let mut run = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    egui::RichText::new(egui_icons::icons::ICON_AUTO_AWESOME.codepoint)
                        .size(16.0)
                        .color(style::theme_accent(&ctx)),
                );
                for task in [HttpAiTask::BuildRequest, HttpAiTask::GenerateBody] {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::selectable(
                                state.ai.task == task,
                                egui::RichText::new(task.label()).size(12.0),
                            ),
                        )
                        .clicked()
                    {
                        state.ai.task = task;
                    }
                }

                let right_w = 110.0;
                let hint = match state.ai.task {
                    HttpAiTask::GenerateBody => {
                        "e.g. create a user with 3 roles and a nested address"
                    }
                    _ => "e.g. get page 2 of permissions sorted by name",
                };
                let resp = style::render_text_field(
                    ui,
                    egui::TextEdit::singleline(&mut state.ai.prompt)
                        .id_salt("http_ai_prompt")
                        .hint_text(egui::RichText::new(hint).color(muted)),
                    (ui.available_width() - right_w).max(120.0),
                    None,
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    run = true;
                }

                if busy {
                    ui.add(egui::Spinner::new().size(16.0));
                    ui.label(egui::RichText::new("Thinking…").size(12.0).color(muted));
                } else {
                    let can_run = !state.ai.prompt.trim().is_empty();
                    if ui
                        .add_enabled(can_run, style::btn_field_action_primary(ui, "Generate"))
                        .clicked()
                    {
                        run = true;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::ai_icon_button(ui, egui_icons::icons::ICON_CLOSE.codepoint, "Close")
                        .clicked()
                    {
                        state.ai.bar_open = false;
                    }
                });
            });

            ui.add_space(2.0);
            match &state.ai.error {
                Some(err) if !busy => {
                    ui.label(
                        egui::RichText::new(err)
                            .size(11.5)
                            .color(style::theme_danger(&ctx)),
                    );
                }
                _ => {
                    ui.label(
                        egui::RichText::new(format!(
                            "via {label} · secrets are redacted before sending"
                        ))
                        .size(11.0)
                        .color(muted),
                    );
                }
            }

            if run && !busy && !state.ai.prompt.trim().is_empty() {
                let task = state.ai.task;
                start_ai_task(state, task, backend);
            }
        });
}

// ─── Layout: panel request/response dengan pembagi yang bisa digeser ─────────

fn render_split_panels(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut Toasts,
    ai: &AiBackend,
    net: &crate::http_send::HttpNet,
) {
    let ctx = ui.ctx().clone();
    let area = ui.available_rect_before_wrap();
    // Panel sempit otomatis ditumpuk supaya editor tidak terlalu kurus.
    let vertical = state.layout_vertical || area.width() < 760.0;
    let handle = 12.0;
    let ratio = state.split_ratio.clamp(0.2, 0.8);

    let (first, handle_rect, second) = if vertical {
        let h1 = ((area.height() - handle) * ratio).round();
        let first = egui::Rect::from_min_size(area.min, egui::vec2(area.width(), h1));
        let handle_rect = egui::Rect::from_min_size(
            egui::pos2(area.left(), first.bottom()),
            egui::vec2(area.width(), handle),
        );
        let second =
            egui::Rect::from_min_max(egui::pos2(area.left(), handle_rect.bottom()), area.max);
        (first, handle_rect, second)
    } else {
        let w1 = ((area.width() - handle) * ratio).round();
        let first = egui::Rect::from_min_size(area.min, egui::vec2(w1, area.height()));
        let handle_rect = egui::Rect::from_min_size(
            egui::pos2(first.right(), area.top()),
            egui::vec2(handle, area.height()),
        );
        let second =
            egui::Rect::from_min_max(egui::pos2(handle_rect.right(), area.top()), area.max);
        (first, handle_rect, second)
    };

    let resp = ui
        .interact(
            handle_rect,
            ui.id().with("http_split_handle"),
            egui::Sense::click_and_drag(),
        )
        .on_hover_cursor(if vertical {
            egui::CursorIcon::ResizeVertical
        } else {
            egui::CursorIcon::ResizeHorizontal
        })
        .on_hover_text("Drag to resize · double-click to reset");
    if resp.dragged()
        && let Some(p) = resp.interact_pointer_pos()
    {
        let r = if vertical {
            (p.y - area.top()) / area.height().max(1.0)
        } else {
            (p.x - area.left()) / area.width().max(1.0)
        };
        state.split_ratio = r.clamp(0.2, 0.8);
    }
    if resp.double_clicked() {
        state.split_ratio = 0.5;
    }

    let active = resp.hovered() || resp.dragged();
    let line_color = if active {
        crate::window_egui::style::theme_accent(&ctx).gamma_multiply(0.8)
    } else {
        crate::window_egui::style::nav_border(&ctx)
    };
    let stroke = egui::Stroke::new(if active { 2.0 } else { 1.0 }, line_color);
    if vertical {
        ui.painter()
            .hline(handle_rect.x_range(), handle_rect.center().y, stroke);
    } else {
        ui.painter()
            .vline(handle_rect.center().x, handle_rect.y_range(), stroke);
    }

    let mut req_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("http_request_panel")
            .max_rect(first)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    req_ui.shrink_clip_rect(first);
    render_request_panel(&mut req_ui, state, toasts);

    let mut resp_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("http_response_panel")
            .max_rect(second)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    resp_ui.shrink_clip_rect(second);
    if state.kind.is_stream() {
        crate::window_egui::http_stream_ui::render_stream_panel(&mut resp_ui, state, net, toasts);
    } else {
        render_response_panel(&mut resp_ui, state, toasts, ai);
    }

    ui.allocate_rect(area, egui::Sense::hover());
}

// ─── URL bar ────────────────────────────────────────────────────────────────

fn render_url_bar(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
    connection_id: Option<i64>,
    env_store: &mut crate::http_env::HttpEnvStore,
    env_scope: &crate::http_env::HttpEnvScopeInfo,
    net: &crate::http_send::HttpNet,
) -> bool {
    use crate::window_egui::style;

    let mut workspaces_saved = false;
    let ctx = ui.ctx().clone();

    let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(
        ui.ctx(),
        crate::config::UiModePreference::Auto,
    );
    let bar_h = if metrics.is_touch { 40.0 } else { 34.0 };
    let method_w = if metrics.is_touch { 108.0 } else { 96.0 };
    let env_w = if metrics.is_touch { 104.0 } else { 92.0 };
    // Send, Save, Code sengaja berukuran sama.
    let btn_w = if metrics.is_touch { 96.0 } else { 84.0 };
    let font_sz = if metrics.is_touch { 14.5 } else { 13.0 };
    let gap = 6.0;
    let muted = style::nav_text_muted(&ctx);
    let is_prod_active = state
        .resolved_env
        .as_ref()
        .is_some_and(|r| r.is_production());

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;

        // ── Field gabungan: [METHOD ▾ | ENV ▾ | URL] ──
        // Empat tombol berukuran sama: Send, Save, Code, AI.
        let field_w = (ui.available_width() - btn_w * 4.0 - gap * 4.0).max(260.0);
        let (field_rect, _) =
            ui.allocate_exact_size(egui::vec2(field_w, bar_h), egui::Sense::hover());
        let visuals = ui.visuals().clone();
        let painter = ui.painter().clone();
        painter.rect_filled(field_rect, 6.0, visuals.text_edit_bg_color());

        let method_rect = egui::Rect::from_min_size(field_rect.min, egui::vec2(method_w, bar_h));
        let method_resp = ui
            .interact(
                method_rect,
                ui.id().with("http_method_picker"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("HTTP method or request kind");
        if method_resp.hovered() {
            painter.rect_filled(
                method_rect.shrink(3.0),
                4.0,
                style::nav_raised(&ctx).gamma_multiply(0.6),
            );
        }
        let method_color = if state.kind.is_stream() {
            style::tone_color(&ctx, style::Tone::Info)
        } else {
            style::http_method_color(&ctx, &state.method)
        };
        painter.text(
            method_rect.left_center() + egui::vec2(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            state.kind.badge(&state.method),
            egui::FontId::monospace(font_sz),
            method_color,
        );
        painter.text(
            method_rect.right_center() - egui::vec2(8.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            egui_icons::icons::ICON_EXPAND_MORE.codepoint,
            egui::FontId::proportional(16.0),
            muted,
        );
        painter.vline(
            method_rect.right(),
            egui::Rangef::new(method_rect.top() + 7.0, method_rect.bottom() - 7.0),
            egui::Stroke::new(1.0, style::nav_border(&ctx)),
        );

        egui::Popup::menu(&method_resp)
            .width(method_w + 30.0)
            .show(|ui| {
                for method in ALL_METHODS {
                    let label = egui::RichText::new(method.label())
                        .family(egui::FontFamily::Monospace)
                        .size(font_sz)
                        .color(style::http_method_color(ui.ctx(), &method));
                    let current = state.kind == RequestKind::Http && state.method == method;
                    if ui.selectable_label(current, label).clicked() {
                        state.method = method;
                        state.kind = RequestKind::Http;
                    }
                }
                ui.separator();
                for (kind, name) in [
                    (RequestKind::WebSocket, "WebSocket"),
                    (RequestKind::Sse, "Server-Sent Events"),
                ] {
                    let label = egui::RichText::new(name)
                        .size(font_sz)
                        .color(style::tone_color(ui.ctx(), style::Tone::Info));
                    if ui.selectable_label(state.kind == kind, label).clicked() {
                        state.kind = kind;
                        // SSE selalu GET.
                        if kind == RequestKind::Sse {
                            state.method = HttpMethod::GET;
                        }
                    }
                }
            });

        // ── Segmen pemilih Environment: [● DEV ▾] / [Env ▾] ──
        let env_rect = egui::Rect::from_min_size(
            egui::pos2(method_rect.right(), field_rect.top()),
            egui::vec2(env_w, bar_h),
        );
        let env_tooltip = match &state.resolved_env {
            Some(res) => {
                let host = res.normalized_host();
                if host.is_empty() {
                    format!(
                        "{} ({}) — host not set yet\nClick to configure host",
                        res.env.name, res.scope_label
                    )
                } else {
                    format!(
                        "{} ({}) — {}\nClick to switch or edit environment hosts",
                        res.env.name, res.scope_label, host
                    )
                }
            }
            None => "API Environment (Off)\nClick to set Development / Production host".to_string(),
        };
        let env_resp = ui
            .interact(
                env_rect,
                ui.id().with("http_env_picker"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(env_tooltip);

        if let Some(res) = &state.resolved_env {
            let env_color = res.env.color();
            let tint = if env_resp.hovered() { 0.22 } else { 0.14 };
            painter.rect_filled(env_rect.shrink(3.0), 4.0, env_color.gamma_multiply(tint));
            painter.circle_filled(
                env_rect.left_center() + egui::vec2(12.0, 0.0),
                3.8,
                env_color,
            );
            painter.text(
                env_rect.left_center() + egui::vec2(21.0, 0.0),
                egui::Align2::LEFT_CENTER,
                res.env.short_badge(),
                egui::FontId::proportional(font_sz - 1.0),
                env_color,
            );
        } else {
            if env_resp.hovered() {
                painter.rect_filled(
                    env_rect.shrink(3.0),
                    4.0,
                    style::nav_raised(&ctx).gamma_multiply(0.6),
                );
            }
            painter.text(
                env_rect.left_center() + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                format!("{} Env", egui_icons::icons::ICON_DNS.codepoint),
                egui::FontId::proportional(font_sz - 0.5),
                muted,
            );
        }
        painter.text(
            env_rect.right_center() - egui::vec2(6.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            egui_icons::icons::ICON_EXPAND_MORE.codepoint,
            egui::FontId::proportional(15.0),
            muted,
        );
        painter.vline(
            env_rect.right(),
            egui::Rangef::new(env_rect.top() + 7.0, env_rect.bottom() - 7.0),
            egui::Stroke::new(1.0, style::nav_border(&ctx)),
        );

        egui::Popup::menu(&env_resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(ENV_POPOVER_WIDTH)
            .show(|ui| {
                render_env_popover(ui, state, env_store, env_scope, toasts);
            });

        // ── Tombol Variables di ujung kanan field ──
        let vars_w = 30.0;
        let vars_rect = egui::Rect::from_min_max(
            egui::pos2(field_rect.right() - vars_w, field_rect.top()),
            field_rect.max,
        );
        let vars_resp = ui
            .interact(
                vars_rect,
                ui.id().with("http_vars_button"),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text("Variables");
        if vars_resp.hovered() {
            painter.rect_filled(
                vars_rect.shrink(4.0),
                4.0,
                style::nav_raised(&ctx).gamma_multiply(0.6),
            );
        }
        painter.text(
            vars_rect.center(),
            egui::Align2::CENTER_CENTER,
            egui_icons::icons::ICON_DATA_OBJECT.codepoint,
            egui::FontId::proportional(15.0),
            if state.session_vars.is_empty() {
                muted
            } else {
                style::tone_color(&ctx, style::Tone::Info)
            },
        );
        if std::mem::take(&mut state.open_vars_popover) {
            egui::Popup::open_id(&ctx, egui::Popup::default_response_id(&vars_resp));
        }
        egui::Popup::menu(&vars_resp)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(VARS_POPOVER_WIDTH)
            .show(|ui| {
                render_vars_popover(ui, state);
            });

        let url_rect = egui::Rect::from_min_max(
            egui::pos2(env_rect.right() + 10.0, field_rect.top()),
            egui::pos2(vars_rect.left() - 4.0, field_rect.bottom()),
        );
        // Pakai child UI agar kursor layout tidak mundur ke url_rect; `ui.put`
        // memajukan kursor dari url_rect.right sehingga tombol Send menimpa field.
        let mut url_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(url_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let url_resp = url_ui.add_sized(
            url_rect.size(),
            egui::TextEdit::singleline(&mut state.url)
                .id_salt("http_url_field")
                .frame(egui::Frame::NONE)
                .font(egui::FontId::monospace(font_sz))
                .vertical_align(egui::Align::Center)
                .desired_width(f32::INFINITY)
                .hint_text(
                    egui::RichText::new(match state.kind {
                        RequestKind::Http => {
                            "https://api.example.com/endpoint, /path, or paste cURL"
                        }
                        RequestKind::WebSocket => "ws://localhost:8080/socket",
                        RequestKind::Sse => "https://api.example.com/events",
                    })
                    .color(muted),
                ),
        );

        let border = if is_prod_active {
            let prod_red = crate::connection_env::Environment::Production.color();
            if url_resp.has_focus() {
                prod_red
            } else {
                prod_red.gamma_multiply(0.75)
            }
        } else if url_resp.has_focus() {
            visuals.widgets.active.bg_stroke.color
        } else if ui.rect_contains_pointer(field_rect) {
            visuals.widgets.hovered.bg_stroke.color
        } else {
            visuals.widgets.inactive.bg_stroke.color
        };
        painter.rect_stroke(
            field_rect,
            6.0,
            egui::Stroke::new(if is_prod_active { 1.5 } else { 1.0 }, border),
            egui::StrokeKind::Inside,
        );

        // Pasting a full curl command directly into the URL field auto-converts
        // it into the request form (method/headers/body/auth/params), instead
        // of leaving the raw curl text sitting in the URL field.
        if url_resp.changed() && crate::curl_import::looks_like_curl(&state.url) {
            let raw = state.url.clone();
            match crate::curl_import::apply_to_state(state, &raw) {
                Ok(warnings) => {
                    toasts.success("Imported request from cURL");
                    for w in warnings {
                        toasts.warning(w);
                    }
                }
                Err(e) => {
                    toasts.error(format!("cURL import failed: {e}"));
                }
            }
        }

        // ── SEND / CANCEL ──
        if state.kind.is_stream() {
            crate::window_egui::http_stream_ui::render_connect_button(
                ui,
                state,
                net,
                egui::vec2(btn_w, bar_h),
                font_sz,
                mod_key(),
            );
        } else if state.is_loading {
            let cancel_btn = egui::Button::new(
                egui::RichText::new(format!(
                    "{}  Cancel",
                    egui_icons::icons::ICON_STOP.codepoint
                ))
                .size(font_sz)
                .color(style::nav_text_strong(&ctx)),
            )
            .fill(style::nav_raised(&ctx))
            .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx)))
            .corner_radius(6.0);
            if ui
                .add_sized([btn_w, bar_h], cancel_btn)
                .on_hover_text("Cancel the running request")
                .clicked()
            {
                cancel_request(state, toasts);
            }
        } else {
            let send_btn = egui::Button::new(
                egui::RichText::new(format!("{}  Send", egui_icons::icons::ICON_SEND.codepoint))
                    .color(egui::Color32::WHITE)
                    .strong()
                    .size(font_sz),
            )
            .fill(style::theme_accent(&ctx))
            .corner_radius(6.0);
            let can = can_send(state);
            let send_resp = ui
                .add_enabled_ui(can, |ui| ui.add_sized([btn_w, bar_h], send_btn))
                .inner
                .on_hover_text(format!("Send request ({}Enter)", mod_key()));
            if send_resp.clicked() {
                trigger_send(state, net);
            }
        }

        // ── SAVE ──
        let secondary = |label: String| {
            egui::Button::new(
                egui::RichText::new(label)
                    .size(font_sz)
                    .color(style::nav_text_strong(&ctx)),
            )
            .fill(style::nav_raised(&ctx))
            .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx)))
            .corner_radius(6.0)
        };
        if ui
            .add_sized(
                [btn_w, bar_h],
                secondary(format!("{}  Save", egui_icons::icons::ICON_SAVE.codepoint)),
            )
            .on_hover_text(format!("Save / update request ({}S)", mod_key()))
            .clicked()
            && save_or_update_http_tab(connection_id, state, toasts)
        {
            workspaces_saved = true;
        }

        // ── CODE ──
        if ui
            .add_sized(
                [btn_w, bar_h],
                secondary(format!(
                    "{}  Code",
                    egui_icons::icons::MDI_CODE_BRACES.codepoint
                )),
            )
            .on_hover_text("Copy request as code (cURL, Python, Go, …)")
            .clicked()
        {
            state.show_code_dialog = true;
        }

        // ── AI ──
        let ai_label = format!("{}  AI", egui_icons::icons::ICON_AUTO_AWESOME.codepoint);
        let ai_btn = if state.ai.bar_open {
            secondary(ai_label).stroke(egui::Stroke::new(1.0, style::theme_accent(&ctx)))
        } else {
            secondary(ai_label)
        };
        if ui
            .add_sized([btn_w, bar_h], ai_btn)
            .on_hover_text("Build the request or generate a body with AI (agy, Claude Code, …)")
            .clicked()
        {
            state.ai.bar_open = !state.ai.bar_open;
        }

        // Allow pressing Enter in the URL field to send
        if url_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && can_send(state)
        {
            trigger_send(state, net);
        }
    });

    workspaces_saved
}

/// Hitung URL akhir setelah substitusi variabel dan penerapan host environment.
fn effective_resolved_url(state: &HttpClientState) -> String {
    let substituted = if state.env_vars.is_empty() {
        state.url.trim().to_string()
    } else {
        crate::http_tests::substitute_known(state.url.trim(), &state.env_vars)
    };
    match state.resolved_env.as_ref() {
        Some(res) => crate::http_env::apply_host_to_url(&substituted, &res.env.host),
        None => substituted,
    }
}

/// Lebar tetap popover environment API.
const ENV_POPOVER_WIDTH: f32 = 410.0;
const VARS_POPOVER_WIDTH: f32 = 360.0;

/// Popover Variables: variabel sesi collection ini, environment project, dan
/// variabel dinamis. Klik nama menyalin `{{nama}}`; nilai rahasia tersamar.
/// Perubahan ditulis lewat `pending_vars_clear`/`pending_vars_remove` dan
/// diproses pemanggil yang memegang `Tabular::http_runtime_vars`.
fn render_vars_popover(ui: &mut egui::Ui, state: &mut HttpClientState) {
    use crate::window_egui::style::{self, Tone, tokens};
    use egui_icons::icons as ic;

    let muted = style::tone_color(ui.ctx(), Tone::Muted);
    ui.set_width(VARS_POPOVER_WIDTH);
    let name_button = |ui: &mut egui::Ui, name: &str| {
        let text = format!("{{{{{name}}}}}");
        let resp = ui
            .add(
                egui::Button::new(
                    egui::RichText::new(&text)
                        .family(egui::FontFamily::Monospace)
                        .size(tokens::TEXT_SMALL),
                )
                .frame(false),
            )
            .on_hover_text("Copy");
        if resp.clicked() {
            ui.ctx().copy_text(text);
        }
    };
    let value_label = |ui: &mut egui::Ui, name: &str, value: &str| {
        let shown = crate::http_tests::display_var_value(name, value);
        let shown = crate::repo_scan::truncate_chars(&shown, 32);
        ui.label(
            egui::RichText::new(shown)
                .size(tokens::TEXT_SMALL)
                .color(muted),
        );
    };

    egui::ScrollArea::vertical()
        .id_salt("http_vars_popover")
        .max_height(360.0)
        .show(ui, |ui| {
            style::section_header(
                ui,
                ic::ICON_DATA_OBJECT.codepoint,
                "Session (this collection)",
                Some("Saved by request scripts. Kept in memory until Tabular closes."),
            );
            if state.session_vars.is_empty() {
                ui.label(
                    egui::RichText::new("No session variables yet.")
                        .size(tokens::TEXT_SMALL)
                        .color(muted),
                );
            } else {
                let mut remove = None;
                egui::Grid::new("http_vars_session")
                    .num_columns(3)
                    .spacing([tokens::SPACE_SM, tokens::SPACE_XS])
                    .show(ui, |ui| {
                        for (name, value) in &state.session_vars {
                            name_button(ui, name);
                            value_label(ui, name, value);
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new(ic::ICON_DELETE.codepoint)
                                            .size(tokens::TEXT_BODY),
                                    )
                                    .frame(false),
                                )
                                .on_hover_text("Remove this session variable")
                                .clicked()
                            {
                                remove = Some(name.clone());
                            }
                            ui.end_row();
                        }
                    });
                if let Some(name) = remove {
                    state.session_vars.retain(|(n, _)| *n != name);
                    state.pending_vars_remove.push(name);
                }
                if ui.small_button("Clear Session Variables").clicked() {
                    state.session_vars.clear();
                    state.pending_vars_clear = true;
                }
            }
            ui.add_space(tokens::SPACE_MD);

            style::section_header(
                ui,
                ic::ICON_DNS.codepoint,
                "Environment",
                Some("Project environment variables. Edit them in the project settings."),
            );
            if state.environment_vars.is_empty() {
                ui.label(
                    egui::RichText::new("No environment variables.")
                        .size(tokens::TEXT_SMALL)
                        .color(muted),
                );
            } else {
                egui::Grid::new("http_vars_env")
                    .num_columns(2)
                    .spacing([tokens::SPACE_SM, tokens::SPACE_XS])
                    .show(ui, |ui| {
                        for (name, value) in &state.environment_vars {
                            name_button(ui, name);
                            value_label(ui, name, value);
                            ui.end_row();
                        }
                    });
            }
            ui.add_space(tokens::SPACE_MD);

            style::section_header(
                ui,
                ic::ICON_FUNCTIONS.codepoint,
                "Dynamic",
                Some("A fresh value on every send."),
            );
            egui::Grid::new("http_vars_dynamic")
                .num_columns(2)
                .spacing([tokens::SPACE_SM, tokens::SPACE_XS])
                .show(ui, |ui| {
                    for (name, desc) in crate::http_vars::DYNAMIC_VARS {
                        name_button(ui, name);
                        ui.label(
                            egui::RichText::new(*desc)
                                .size(tokens::TEXT_SMALL)
                                .color(muted),
                        );
                        ui.end_row();
                    }
                });
        });
}

/// Popover cepat untuk memilih & mengedit host environment (Folder / Workspace / Global).
fn render_env_popover(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    env_store: &mut crate::http_env::HttpEnvStore,
    env_scope: &crate::http_env::HttpEnvScopeInfo,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    use crate::connection_env::Environment;
    use crate::http_env::EnvScopeKind;
    use crate::window_egui::style;

    let ctx = ui.ctx().clone();
    let muted = style::nav_text_muted(&ctx);
    let strong = style::nav_text_strong(&ctx);
    let available = env_scope.available_scopes();

    // Tentukan scope yang sedang diedit di popover.
    let selected_scope = match state.env_popover_scope {
        Some(s) if available.contains(&s) => s,
        _ => state
            .resolved_env
            .as_ref()
            .map(|r| r.scope)
            .filter(|s| available.contains(s))
            .unwrap_or_else(|| *available.first().unwrap_or(&EnvScopeKind::Global)),
    };
    state.env_popover_scope = Some(selected_scope);

    let mut dirty = false;

    // Kunci lebar popover. `Popup::width` hanya lebar minimum; isi yang memakai
    // `available_width()` (header kanan-ke-kiri, input host) membuat Area melebar
    // tiap frame sampai selebar layar.
    ui.set_width(ENV_POPOVER_WIDTH);

    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("API Environment")
                .strong()
                .color(strong),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new("Click a badge to switch; edits save automatically")
                    .small()
                    .color(muted),
            );
        });
    });

    // Tab switcher scope (hanya tampil bila tab punya Workspace/Folder).
    if available.len() > 1 {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for &scope_kind in &available {
                let is_sel = scope_kind == selected_scope;
                let active_in_scope = env_store.scope_active_env(scope_kind, env_scope);
                let name = env_scope.scope_display_name(scope_kind);
                let text = match scope_kind {
                    EnvScopeKind::Global => "Global".to_string(),
                    _ => format!("{}: {}", scope_kind.label(), name),
                };
                let fill = if is_sel {
                    style::theme_accent(&ctx).gamma_multiply(0.18)
                } else {
                    style::nav_raised(&ctx)
                };
                let stroke = if is_sel {
                    egui::Stroke::new(1.0, style::theme_accent(&ctx))
                } else {
                    egui::Stroke::new(1.0, style::nav_border(&ctx))
                };
                let label = if let Some(active) = active_in_scope {
                    let mut job = egui::text::LayoutJob::default();
                    job.append(
                        "● ",
                        0.0,
                        egui::TextFormat::simple(egui::FontId::proportional(11.0), active.color()),
                    );
                    job.append(
                        &text,
                        0.0,
                        egui::TextFormat::simple(
                            egui::FontId::proportional(12.0),
                            if is_sel { strong } else { muted },
                        ),
                    );
                    egui::WidgetText::LayoutJob(std::sync::Arc::new(job))
                } else {
                    egui::RichText::new(text)
                        .size(12.0)
                        .color(if is_sel { strong } else { muted })
                        .into()
                };
                let btn = egui::Button::new(label)
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(5.0);
                if ui.add(btn).clicked() {
                    state.env_popover_scope = Some(scope_kind);
                    state.env_adding_custom = false;
                }
            }
        });
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // Cari info fallback bila scope ini Off tapi scope induknya aktif.
    let inherited_hint = state
        .resolved_env
        .as_ref()
        .filter(|r| r.scope != selected_scope)
        .map(|r| format!("inherits {} from {}", r.env.short_badge(), r.scope_label));

    let current_origin = crate::http_env::extract_origin(&state.url);

    if let Some(cfg) = env_store.scope_config_mut(selected_scope, env_scope) {
        // Baris 0: Off (gunakan URL apa adanya / warisi scope atas).
        let is_off = cfg.active_env_id.is_none();
        ui.horizontal(|ui| {
            let check = if is_off {
                egui_icons::icons::ICON_CHECK.codepoint
            } else {
                "  "
            };
            let off_label = if selected_scope == EnvScopeKind::Global {
                format!("{check}  Off (use URL as-is)")
            } else {
                format!(
                    "{check}  Off for this {}",
                    selected_scope.label().to_lowercase()
                )
            };
            if ui
                .selectable_label(is_off, egui::RichText::new(off_label).size(12.5))
                .clicked()
                && !is_off
            {
                cfg.active_env_id = None;
                dirty = true;
            }
            if is_off && let Some(hint) = &inherited_hint {
                ui.label(
                    egui::RichText::new(format!("({hint})"))
                        .small()
                        .color(muted),
                );
            }
        });

        ui.add_space(4.0);

        let env_count = cfg.environments.len();
        let mut to_activate: Option<String> = None;
        let mut to_remove: Option<String> = None;

        for env in &mut cfg.environments {
            let is_active = cfg.active_env_id.as_deref() == Some(env.id.as_str());
            let env_color = env.color();
            let hint = match env.environment() {
                Some(Environment::Development | Environment::Local) => "http://localhost:8080",
                _ => "https://api.example.com",
            };

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Tombol badge nama environment: 1 klik untuk mengaktifkan.
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    "● ",
                    0.0,
                    egui::TextFormat::simple(egui::FontId::proportional(11.0), env_color),
                );
                job.append(
                    &env.name,
                    0.0,
                    egui::TextFormat::simple(
                        egui::FontId::proportional(12.5),
                        if is_active { env_color } else { strong },
                    ),
                );
                let fill = if is_active {
                    env_color.gamma_multiply(0.18)
                } else {
                    style::nav_raised(&ctx)
                };
                let stroke = if is_active {
                    egui::Stroke::new(1.0, env_color)
                } else {
                    egui::Stroke::new(1.0, style::nav_border(&ctx))
                };
                let pick_btn = egui::Button::new(job)
                    .fill(fill)
                    .stroke(stroke)
                    .corner_radius(5.0);
                if ui
                    .add_sized([114.0, 26.0], pick_btn)
                    .on_hover_text(format!("Switch to {}", env.name))
                    .clicked()
                {
                    to_activate = Some(env.id.clone());
                }

                // Input host inline — langsung tersimpan saat diketik.
                let show_use_current = env.host.trim().is_empty() && current_origin.is_some();
                let show_delete = env_count > 1;
                let right_buttons_w = (if show_use_current { 28.0 } else { 0.0 })
                    + (if show_delete { 26.0 } else { 0.0 });
                let input_w = (ui.available_width() - right_buttons_w).max(120.0);

                let resp = ui.add_sized(
                    [input_w, 26.0],
                    egui::TextEdit::singleline(&mut env.host)
                        .id_salt(("http_env_host", &env.id))
                        .font(egui::FontId::monospace(12.0))
                        .hint_text(egui::RichText::new(hint).color(muted)),
                );
                if resp.changed() {
                    dirty = true;
                }

                // Tombol 1-klik ambil host dari URL yang sedang dibuka.
                if show_use_current
                    && let Some(origin) = &current_origin
                    && ui
                        .add_sized(
                            [24.0, 24.0],
                            egui::Button::new(
                                egui::RichText::new(egui_icons::icons::ICON_LINK.codepoint)
                                    .size(14.0)
                                    .color(muted),
                            )
                            .frame(false),
                        )
                        .on_hover_text(format!("Use current host ({origin})"))
                        .clicked()
                {
                    env.host = origin.clone();
                    dirty = true;
                }

                if show_delete
                    && ui
                        .add_sized(
                            [22.0, 24.0],
                            egui::Button::new(
                                egui::RichText::new(egui_icons::icons::ICON_CLOSE.codepoint)
                                    .size(13.0)
                                    .color(muted),
                            )
                            .frame(false),
                        )
                        .on_hover_text(format!("Remove {}", env.name))
                        .clicked()
                {
                    to_remove = Some(env.id.clone());
                }
            });
            ui.add_space(3.0);
        }

        if let Some(id) = to_activate {
            cfg.active_env_id = Some(id);
            dirty = true;
        }
        if let Some(id) = to_remove {
            cfg.remove_env(&id);
            dirty = true;
        }

        // Footer quick-add (+ Staging, + Local, + Custom).
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        let has_staging = cfg
            .environments
            .iter()
            .any(|e| e.environment() == Some(Environment::Staging));
        let has_local = cfg
            .environments
            .iter()
            .any(|e| e.environment() == Some(Environment::Local));

        if state.env_adding_custom {
            ui.horizontal(|ui| {
                let resp = ui.add_sized(
                    [ui.available_width() - 108.0, 24.0],
                    egui::TextEdit::singleline(&mut state.env_new_name)
                        .id_salt("http_env_custom_name")
                        .hint_text("Environment name (e.g. QA, UAT)"),
                );
                let submit = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let name_ok = !state.env_new_name.trim().is_empty();
                if (submit || ui.add_enabled(name_ok, egui::Button::new("Add")).clicked())
                    && name_ok
                {
                    let new_name = state.env_new_name.trim().to_string();
                    let kind = crate::connection_env::detect_from_name(&new_name);
                    let id = cfg.add_env(&new_name, "", kind);
                    cfg.active_env_id = Some(id);
                    state.env_new_name.clear();
                    state.env_adding_custom = false;
                    dirty = true;
                }
                if ui.button("Cancel").clicked() {
                    state.env_new_name.clear();
                    state.env_adding_custom = false;
                }
            });
        } else {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if !has_staging
                    && ui
                        .small_button(format!("{} Staging", egui_icons::icons::ICON_ADD.codepoint))
                        .clicked()
                {
                    cfg.add_env("Staging", "", Some(Environment::Staging));
                    dirty = true;
                }
                if !has_local
                    && ui
                        .small_button(format!("{} Local", egui_icons::icons::ICON_ADD.codepoint))
                        .clicked()
                {
                    cfg.add_env("Local", "http://localhost:8080", Some(Environment::Local));
                    dirty = true;
                }
                if ui
                    .small_button(format!("{} Custom", egui_icons::icons::ICON_ADD.codepoint))
                    .clicked()
                {
                    state.env_adding_custom = true;
                    state.env_new_name.clear();
                }
            });
        }
    }

    if dirty {
        if let Err(e) = env_store.save() {
            toasts.error(format!("Could not save API environments: {e}"));
        }
        state.resolved_env = env_store.resolve(env_scope);
    }
}

/// Strip preview 1 baris di bawah URL bar saat environment host sedang aktif.
fn render_env_url_preview(
    ui: &mut egui::Ui,
    state: &HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    let Some(res) = &state.resolved_env else {
        return;
    };
    let ctx = ui.ctx().clone();
    let env_color = res.env.color();
    let host = res.normalized_host();

    if host.is_empty() {
        ui.add_space(4.0);
        egui::Frame::NONE
            .fill(env_color.gamma_multiply(0.08))
            .stroke(egui::Stroke::new(1.0, env_color.gamma_multiply(0.35)))
            .corner_radius(5.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(egui_icons::icons::ICON_WARNING.codepoint)
                            .color(env_color),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{} ({}) host is not set yet — click the {} badge above to enter a host.",
                            res.env.name,
                            res.scope_label,
                            res.env.short_badge()
                        ))
                        .small()
                        .color(crate::window_egui::style::nav_text_muted(&ctx)),
                    );
                });
            });
        return;
    }

    let effective = effective_resolved_url(state);
    if effective.is_empty() || effective == state.url.trim() {
        return;
    }

    ui.add_space(4.0);
    egui::Frame::NONE
        .fill(env_color.gamma_multiply(0.09))
        .stroke(egui::Stroke::new(1.0, env_color.gamma_multiply(0.35)))
        .corner_radius(5.0)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("{} · {}", res.env.short_badge(), res.scope_label))
                        .small()
                        .strong()
                        .color(env_color),
                );
                ui.label(
                    egui::RichText::new(egui_icons::icons::ICON_ARROW_FORWARD.codepoint)
                        .small()
                        .color(crate::window_egui::style::nav_text_muted(&ctx)),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&effective)
                            .monospace()
                            .size(12.0)
                            .color(crate::window_egui::style::nav_text_strong(&ctx)),
                    )
                    .truncate(),
                )
                .on_hover_text(&effective);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(egui_icons::icons::ICON_CONTENT_COPY.codepoint)
                                    .size(13.0)
                                    .color(crate::window_egui::style::nav_text_muted(&ctx)),
                            )
                            .frame(false),
                        )
                        .on_hover_text("Copy resolved URL")
                        .clicked()
                    {
                        ui.ctx().copy_text(effective.clone());
                        toasts.success("Copied resolved URL");
                    }
                });
            });
        });
}

/// Dialog konfirmasi saat mengirim request tulis (POST/PUT/PATCH/DELETE) ke Production.
fn render_prod_confirm_dialog(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    net: &crate::http_send::HttpNet,
) {
    if !state.pending_prod_confirm {
        return;
    }
    let resolved_url = effective_resolved_url(state);
    let env_desc = state
        .resolved_env
        .as_ref()
        .map(|r| format!("{} ({})", r.env.name, r.scope_label))
        .unwrap_or_else(|| "Production".to_string());
    let body = format!(
        "{} {}\n\nEnvironment: {}",
        state.kind.badge(&state.method),
        resolved_url,
        env_desc
    );
    let stream = state.kind.is_stream();
    let (id, title, confirm) = if stream {
        (
            "http_prod_stream_confirm",
            "Connect to Production?",
            "Connect to Production",
        )
    } else {
        (
            "http_prod_write_confirm",
            "Send write request to Production?",
            "Send to Production",
        )
    };
    match crate::window_egui::style::confirm_dialog(ui.ctx(), id, title, &body, confirm) {
        crate::window_egui::style::ConfirmChoice::Confirmed => {
            state.pending_prod_confirm = false;
            if stream {
                // Berlaku selama koneksi ini; pesan berikutnya tidak bertanya lagi.
                state.stream.prod_confirmed = true;
                crate::window_egui::http_stream_ui::connect(state, net, false);
            } else {
                execute_request(state, net);
            }
        }
        crate::window_egui::style::ConfirmChoice::Cancelled => {
            state.pending_prod_confirm = false;
        }
        crate::window_egui::style::ConfirmChoice::Pending => {}
    }
}

/// Kirim request atau tampilkan konfirmasi dulu bila write request mengarah ke Production.
pub(crate) fn trigger_send(state: &mut HttpClientState, net: &crate::http_send::HttpNet) {
    let is_prod = state
        .resolved_env
        .as_ref()
        .is_some_and(|r| r.is_production());
    if state.kind.is_stream() {
        // Koneksi yang sudah terbuka diputus lewat tombol Disconnect.
        if state.stream.is_live() {
            return;
        }
        if is_prod && !state.stream.prod_confirmed {
            state.pending_prod_confirm = true;
        } else {
            crate::window_egui::http_stream_ui::connect(state, net, false);
        }
        return;
    }
    if is_prod && crate::http_env::is_write_method(&state.method) {
        state.pending_prod_confirm = true;
    } else {
        execute_request(state, net);
    }
}

/// Render the floating save-to-collection dialog.
/// Returns `true` the frame that a request was successfully persisted to disk
/// (so the caller can reload `app.yaak_workspaces` from disk into memory).
fn render_save_dialog(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
    connection_id: Option<i64>,
) -> bool {
    if !state.show_save_dialog {
        state.save_dialog_loaded = false;
        return false;
    }

    let mut close = false;
    let mut save = false;

    // Collection dibaca dari disk sekali saat dialog dibuka (collection baru
    // atau hasil import ikut terlihat), bukan tiap frame: memuat ulang
    // me-resolve secret dan mengulang peringatan setiap frame.
    load_save_dialog_workspaces(state, crate::http_collection::load_workspaces);

    // Ensure active_workspace_id is set to a valid workspace
    let active_ws_valid = state
        .collection_panel
        .active_workspace_id
        .as_ref()
        .is_some_and(|id| state.workspaces.iter().any(|w| &w.id == id));
    if !active_ws_valid {
        if let Some(first) = state.workspaces.first() {
            state.collection_panel.active_workspace_id = Some(first.id.clone());
        }
    }

    crate::window_egui::style::render_modal_backdrop(
        ui.ctx(),
        "modal_save_request_backdrop",
        state.show_save_dialog,
    );

    egui::Window::new("Save Request to Collection")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ui.ctx()))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
        .show(ui.ctx(), |ui| {
            crate::window_egui::style::render_modal_header(
                ui,
                "Save Request to Collection",
                &mut close,
            );
            ui.add_space(8.0);

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Request Name:").strong());
                    crate::window_egui::style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut state.save_dialog_name)
                            .hint_text("e.g. Get User Profile"),
                        f32::INFINITY,
                        None,
                    );
                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        ui.label("Collection:");
                        if state.workspaces.is_empty() {
                            ui.label(egui::RichText::new("Default Collection").weak());
                        } else {
                            let current_ws = state
                                .collection_panel
                                .active_workspace_id
                                .clone()
                                .or_else(|| state.workspaces.first().map(|w| w.id.clone()))
                                .unwrap_or_else(|| "default".to_string());

                            let selected_name = state
                                .workspaces
                                .iter()
                                .find(|w| w.id == current_ws)
                                .map(|w| w.name.as_str())
                                .unwrap_or("Collection");

                            egui::ComboBox::from_id_salt("save_dialog_ws_combo")
                                .selected_text(selected_name)
                                .show_ui(ui, |ui| {
                                    for ws in &state.workspaces {
                                        ui.selectable_value(
                                            &mut state.collection_panel.active_workspace_id,
                                            Some(ws.id.clone()),
                                            &ws.name,
                                        );
                                    }
                                });
                        }
                    });
                });
            });

            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_btn = egui::Button::new(
                        egui::RichText::new("Save")
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(crate::window_egui::style::theme_accent(ui.ctx()));

                    if ui.add(save_btn).clicked() {
                        save = true;
                        close = true;
                    }
                });
            });
        });

    if save {
        let ws_id = state
            .collection_panel
            .active_workspace_id
            .clone()
            .or_else(|| state.workspaces.first().map(|w| w.id.clone()))
            .unwrap_or_else(|| "default".to_string());

        let req_name = if state.save_dialog_name.trim().is_empty() {
            let endpoint = crate::http_collection::extract_endpoint_url(&state.url);
            if endpoint == "/" || endpoint.is_empty() {
                "New Request".to_string()
            } else {
                endpoint
            }
        } else {
            state.save_dialog_name.trim().to_string()
        };

        let new_req_id = format!("sr_{}", chrono::Utc::now().timestamp_millis());
        let new_req = crate::http_collection::SavedRequest {
            body_file: state.body_file.clone(),
            form_files: state.form_files.clone(),
            graphql: state.graphql.clone(),
            kind: state.kind,
            id: new_req_id,
            workspace_id: ws_id.clone(),
            folder_id: None,
            name: req_name.clone(),
            url: state.url.clone(),
            method: state.method.clone(),
            params: state.params.clone(),
            headers: state.headers.clone(),
            body_type: state.body_type.clone(),
            body_text: state.body_text.clone(),
            form_data: state.form_data.clone(),
            auth_type: state.auth_type.clone(),
            bearer_token: state.bearer_token.clone(),
            basic_user: state.basic_user.clone(),
            basic_pass: state.basic_pass.clone(),
            api_key_name: state.api_key_name.clone(),
            api_key_value: state.api_key_value.clone(),
            api_key_in_header: state.api_key_in_header,
            auth: state.auth.clone(),
            description: String::new(),
            tables: Vec::new(),
            source: None,
            route: None,
            script: state.script.clone(),
            examples: Vec::new(),
        };

        let mut workspaces = crate::http_collection::load_workspaces();
        if let Some(ws) = workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.requests.push(new_req.clone());
        } else {
            let new_ws = crate::http_collection::HttpWorkspace {
                openapi_source: None,
                auth: None,
                id: ws_id.clone(),
                name: "Collection".to_string(),
                requests: vec![new_req.clone()],
                folders: Vec::new(),
                environments: Vec::new(),
            };
            workspaces.push(new_ws);
        }
        if let Err(e) = crate::http_collection::save_workspaces(&workspaces) {
            toasts.error(e);
        }
        state.workspaces = workspaces;
        state.saved_request_id = Some(new_req.id.clone());
        state.saved_workspace_id = Some(ws_id.clone());
        state.saved_folder_id = None;
        state.save_dialog_name = req_name.clone();
        state.collection_panel.active_workspace_id = Some(ws_id);

        if let Some(conn_id) = connection_id {
            save_http_state(conn_id, state);
        }

        toasts.success(format!("Request '{}' saved", req_name));
    }

    if close {
        state.show_save_dialog = false;
        state.save_dialog_loaded = false;
    }

    save
}

/// Dialog "Save as Example": simpan respons yang tampil sebagai contoh request
/// collection asal tab ini. Mengembalikan true bila collection tersimpan.
fn render_save_example_dialog(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) -> bool {
    use crate::window_egui::style::{self, tokens};
    let Some(mut name) = state.save_example_dialog.take() else {
        return false;
    };
    let mut close = false;
    let mut save = false;
    style::render_modal_backdrop(ui.ctx(), "modal_save_example_backdrop", true);
    egui::Window::new("Save Response as Example")
        .title_bar(false)
        .frame(style::modal_window_frame(ui.ctx()))
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(380.0)
        .show(ui.ctx(), |ui| {
            style::render_modal_header(ui, "Save Response as Example", &mut close);
            ui.add_space(tokens::SPACE_SM);
            style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("Example name:").strong());
                    style::render_text_field(
                        ui,
                        egui::TextEdit::singleline(&mut name).hint_text("e.g. 200 OK"),
                        f32::INFINITY,
                        None,
                    );
                    ui.add_space(tokens::SPACE_SM);
                    ui.checkbox(&mut state.save_example_default, "Use as default")
                        .on_hover_text(
                            "The mock server answers with the default example unless the \
                             request picks another one",
                        );
                    ui.label(
                        egui::RichText::new(
                            "Cookies, Authorization and secret-looking headers are not saved.",
                        )
                        .size(tokens::TEXT_SMALL)
                        .color(style::theme_muted_text(ui.ctx())),
                    );
                });
            });
            ui.add_space(tokens::SPACE_MD);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let save_btn = egui::Button::new(
                    egui::RichText::new("Save")
                        .color(egui::Color32::WHITE)
                        .strong(),
                )
                .fill(style::theme_accent(ui.ctx()));
                if ui.add(save_btn).clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });

    if save {
        let (Some(ws_id), Some(req_id)) = (
            state.saved_workspace_id.clone(),
            state.saved_request_id.clone(),
        ) else {
            toasts.error("This tab is not linked to a collection request");
            return false;
        };
        let label = if name.trim().is_empty() {
            format!(
                "{} {}",
                state.response_status.unwrap_or(0),
                state.response_status_text
            )
        } else {
            name.clone()
        };
        let ex = crate::http_collection::example_from_response(
            &label,
            state.response_status.unwrap_or(0),
            &state.response_headers,
            &state.response_body,
        );
        // Dibaca dari disk saat klik (bukan tiap frame) agar tidak menimpa
        // perubahan collection dari jalur lain.
        let mut workspaces = crate::http_collection::load_workspaces();
        let result = crate::http_collection::add_example(
            &mut workspaces,
            &ws_id,
            &req_id,
            ex,
            state.save_example_default,
        )
        .and_then(|()| crate::http_collection::save_workspaces(&workspaces));
        return match result {
            Ok(()) => {
                state.workspaces = workspaces;
                toasts.success(format!("Example '{}' saved", label.trim()));
                true
            }
            Err(e) => {
                // Gagal simpan: dialog tetap terbuka supaya bisa dicoba lagi.
                toasts.error(e);
                state.save_example_dialog = Some(name);
                false
            }
        };
    }
    if !close {
        state.save_example_dialog = Some(name);
    }
    false
}

/// Render the floating "Copy as Code" dialog: pick a target language and get
/// a live-generated, ready-to-run snippet reproducing the current request.
fn render_code_dialog(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    if !state.show_code_dialog {
        return;
    }

    let mut close_requested = false;
    let mut copy_clicked = false;

    crate::window_egui::style::render_modal_backdrop(
        ui.ctx(),
        "modal_code_dialog_backdrop",
        state.show_code_dialog,
    );

    egui::Window::new("Copy as Code")
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ui.ctx()))
        .collapsible(false)
        .resizable(true)
        .default_size(egui::vec2(580.0, 460.0))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ui.ctx(), |ui| {
            crate::window_egui::style::render_modal_header(
                ui,
                "Copy as Code",
                &mut close_requested,
            );
            ui.add_space(8.0);

            let secrets = if state.code_dialog_include_secrets {
                crate::http_code_export::SecretMode::Inline
            } else {
                crate::http_code_export::SecretMode::Placeholders
            };
            let mut code = cached_export_code(ui.ctx(), state, secrets);

            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for lang in CodeLang::all() {
                        let label = lang.label();
                        ui.selectable_value(&mut state.code_dialog_lang, lang, label);
                    }
                });
                ui.checkbox(
                    &mut state.code_dialog_include_secrets,
                    "Include secrets (tokens, passwords and keys in plain text)",
                );
            });

            ui.add_space(8.0);

            let dark = ui.visuals().dark_mode;
            let lang_for_highlight = state.code_dialog_lang.clone();
            let mut layouter = move |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                let s = buf.as_str();
                let font_id = ui.style().text_styles[&egui::TextStyle::Monospace].clone();
                let mut job = highlight_code(s, &lang_for_highlight, dark, font_id);
                job.wrap.max_width = wrap_width;
                ui.fonts_mut(|f| f.layout_job(job))
            };

            let avail_h = (ui.available_height() - 44.0).max(180.0);
            crate::window_egui::style::modal_card_frame(ui.ctx()).show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("http_code_preview_scroll")
                    .max_height(avail_h)
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut code)
                                .code_editor()
                                .desired_width(f32::INFINITY)
                                .layouter(&mut layouter),
                        );
                    });
            });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let copy_label = format!(
                        "{} Copy to Clipboard",
                        egui_icons::icons::ICON_CONTENT_COPY.codepoint
                    );
                    let copy_btn = egui::Button::new(
                        egui::RichText::new(copy_label)
                            .color(egui::Color32::WHITE)
                            .strong(),
                    )
                    .fill(crate::window_egui::style::theme_accent(ui.ctx()));

                    if ui.add(copy_btn).clicked() {
                        ui.ctx().copy_text(code.clone());
                        copy_clicked = true;
                    }
                });
            });
        });

    if copy_clicked {
        toasts.success(format!("Copied as {}", state.code_dialog_lang.label()));
    }

    if close_requested {
        state.show_code_dialog = false;
        // Tanda tangan (AWS, OAuth 1.0) dibuat ulang saat dialog dibuka lagi.
        ui.ctx().data_mut(|d| {
            d.remove::<(u64, String)>(egui::Id::new("http_code_export_cache"));
        });
    }
}

/// Kode ekspor untuk isi request saat ini. Disimpan per isi agar tanda
/// tangan dan nonce tidak berubah tiap frame.
fn cached_export_code(
    ctx: &egui::Context,
    state: &HttpClientState,
    secrets: crate::http_code_export::SecretMode,
) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!(
        "{:?}|{:?}|{}|{:?}|{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{:?}",
        state.code_dialog_lang,
        secrets,
        state.url,
        state.method,
        state.headers,
        state.params,
        state.body_text,
        state.body_type,
        state.form_data,
        state.form_files,
        state.body_file,
        state.auth_type,
        state.bearer_token,
        state.basic_user,
        state.basic_pass,
        state.api_key_name,
        state.api_key_value,
        state.api_key_in_header,
        state.auth,
    )
    .hash(&mut h);
    if let Some(live) = &state.live_parent_auth {
        format!("{live:?}").hash(&mut h);
    }
    let key = h.finish();
    let id = egui::Id::new("http_code_export_cache");
    if let Some((k, code)) = ctx.data(|d| d.get_temp::<(u64, String)>(id))
        && k == key
    {
        return code;
    }
    let code = crate::http_code_export::generate(&state.code_dialog_lang, state, secrets);
    ctx.data_mut(|d| {
        d.insert_temp(id, (key, code.clone()));
    });
    code
}

/// Save or update an HTTP client tab.
/// - If associated with an existing collection request (`state.saved_request_id`), updates the request in collection.
///   (Also updates HTTP connection state draft if `connection_id` is present).
/// - Else if associated with an HTTP connection (`connection_id`), saves connection state to disk.
/// - Else (unsaved request), triggers the "Save Request to Collection" dialog.
///   (Also updates HTTP connection state draft if `connection_id` is present).
///
/// Returns `true` if workspace collection or connection state was modified.
pub fn save_or_update_http_tab(
    connection_id: Option<i64>,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) -> bool {
    if state.test_step.is_some() {
        save_test_step(state, toasts);
        return false;
    }
    if let Some(req_id) = state.saved_request_id.clone() {
        let mut workspaces = crate::http_collection::load_workspaces();
        let mut updated = false;

        fn update_saved_req(
            req: &mut crate::http_collection::SavedRequest,
            state: &HttpClientState,
        ) {
            crate::http_collection::update_request_from_state(req, state);
            if !state.save_dialog_name.trim().is_empty() {
                req.name = state.save_dialog_name.trim().to_string();
            }
        }

        fn update_in_folders(
            folders: &mut [crate::http_collection::HttpFolder],
            req_id: &str,
            state: &HttpClientState,
        ) -> bool {
            for folder in folders.iter_mut() {
                if let Some(req) = folder.requests.iter_mut().find(|r| r.id == req_id) {
                    update_saved_req(req, state);
                    return true;
                }
                if update_in_folders(&mut folder.children, req_id, state) {
                    return true;
                }
            }
            false
        }

        for ws in workspaces.iter_mut() {
            if let Some(req) = ws.requests.iter_mut().find(|r| r.id == req_id) {
                update_saved_req(req, state);
                updated = true;
                break;
            }
            if update_in_folders(&mut ws.folders, &req_id, state) {
                updated = true;
                break;
            }
        }

        if updated {
            if let Err(e) = crate::http_collection::save_workspaces(&workspaces) {
                toasts.error(e);
            }
            state.workspaces = workspaces;
            if let Some(conn_id) = connection_id {
                save_http_state(conn_id, state);
            }
            let display_name = if state.save_dialog_name.trim().is_empty() {
                "request"
            } else {
                state.save_dialog_name.trim()
            };
            toasts.success(format!("Saved '{}'", display_name));
            true
        } else {
            // Request missing from workspaces, fallback to save dialog
            state.show_save_dialog = true;
            if state.save_dialog_name.trim().is_empty() {
                let default_name = crate::http_collection::extract_endpoint_url(&state.url);
                state.save_dialog_name = if default_name == "/" || default_name.is_empty() {
                    "New Request".to_string()
                } else {
                    default_name
                };
            }
            if let Some(conn_id) = connection_id {
                save_http_state(conn_id, state);
            }
            false
        }
    } else if let Some(conn_id) = connection_id {
        save_http_state(conn_id, state);
        toasts.success("HTTP connection state saved");
        true
    } else {
        // Unsaved request: open save dialog so user can name it and choose collection
        state.show_save_dialog = true;
        if state.save_dialog_name.trim().is_empty() {
            let default_name = crate::http_collection::extract_endpoint_url(&state.url);
            state.save_dialog_name = if default_name == "/" || default_name.is_empty() {
                "New Request".to_string()
            } else {
                default_name
            };
        }
        if let Some(conn_id) = connection_id {
            save_http_state(conn_id, state);
        }
        false
    }
}

// ─── Request panel (tabs + content) ─────────────────────────────────────────

fn render_request_panel(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    use crate::http_client_widgets::{self as w, TabItem};

    // Tab per jenis request: WebSocket punya Message (bukan Body), SSE tanpa
    // body; Scripts hanya untuk HTTP.
    let mut items: Vec<TabItem<'_>> = Vec::new();
    let mut kinds: Vec<HttpRequestTab> = Vec::new();
    match state.kind {
        RequestKind::Http => {
            items.push(TabItem {
                label: "Body",
                badge: None,
                dot: state.body_type != HttpBodyType::NoBody,
            });
            kinds.push(HttpRequestTab::Body);
        }
        RequestKind::WebSocket => {
            items.push(TabItem {
                label: "Message",
                badge: None,
                dot: !state.stream.composer.trim().is_empty(),
            });
            kinds.push(HttpRequestTab::Message);
        }
        RequestKind::Sse => {}
    }
    items.push(TabItem {
        label: "Params",
        badge: Some(w::active_count(&state.params)),
        dot: false,
    });
    kinds.push(HttpRequestTab::Params);
    items.push(TabItem {
        label: "Headers",
        badge: Some(w::active_count(&state.headers)),
        dot: false,
    });
    kinds.push(HttpRequestTab::Headers);
    items.push(TabItem {
        label: "Auth",
        badge: None,
        dot: !matches!(
            state.auth_type,
            HttpAuthType::NoAuth | HttpAuthType::InheritParent
        ),
    });
    kinds.push(HttpRequestTab::Auth);
    if state.kind == RequestKind::Http {
        items.push(TabItem {
            label: "Scripts",
            badge: None,
            dot: !state.script.is_empty(),
        });
        kinds.push(HttpRequestTab::Scripts);
    }
    // Tab aktif yang tidak ada untuk jenis ini: pakai tab pertama.
    let active = match kinds.iter().position(|k| *k == state.active_tab) {
        Some(i) => i,
        None => {
            state.active_tab = kinds[0].clone();
            0
        }
    };

    let vertical = state.layout_vertical;
    let mut toggle_layout = false;
    let clicked = w::render_tab_strip(ui, "http_request_tabs", &items, active, |ui| {
        let (icon, tip) = if vertical {
            (
                egui_icons::icons::ICON_VERTICAL_SPLIT,
                "Show request and response side by side",
            )
        } else {
            (
                egui_icons::icons::ICON_HORIZONTAL_SPLIT,
                "Stack response below the request",
            )
        };
        if crate::window_egui::style::ai_icon_button(ui, icon.codepoint, tip).clicked() {
            toggle_layout = true;
        }
    });
    if toggle_layout {
        state.layout_vertical = !state.layout_vertical;
    }
    if let Some(k) = clicked.and_then(|i| kinds.get(i)) {
        state.active_tab = k.clone();
    }

    ui.add_space(8.0);

    // Body punya editor sendiri (dengan ScrollArea internal), jadi tidak
    // dibungkus ScrollArea luar supaya tidak muncul dua scrollbar.
    if matches!(state.active_tab, HttpRequestTab::Body) {
        render_body_panel(ui, state, toasts);
        return;
    }
    if matches!(state.active_tab, HttpRequestTab::Message) {
        crate::window_egui::http_stream_ui::render_message_tab(ui, state, toasts);
        return;
    }

    egui::ScrollArea::vertical()
        .id_salt("http_request_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| match state.active_tab {
            HttpRequestTab::Params => w::render_kv_table(
                ui,
                &mut state.params,
                "http_params",
                &w::KvOptions {
                    suggestions: &[],
                    mask_sensitive: true,
                    key_hint: "parameter",
                    value_hint: "value",
                },
            ),
            HttpRequestTab::Headers => w::render_kv_table(
                ui,
                &mut state.headers,
                "http_headers",
                &w::KvOptions {
                    suggestions: w::COMMON_HEADERS,
                    mask_sensitive: true,
                    key_hint: "Header-Name",
                    value_hint: "value",
                },
            ),
            HttpRequestTab::Auth => render_auth_panel(ui, state),
            HttpRequestTab::Scripts => render_scripts_panel(ui, state),
            HttpRequestTab::Body | HttpRequestTab::Message => {}
        });
}

// ─── Body panel ─────────────────────────────────────────────────────────────

/// Pasangan (tipe body, key segmen, ikon, label) untuk pemilih tipe body.
fn body_type_segments() -> [(HttpBodyType, &'static str, &'static str, &'static str); 8] {
    use egui_icons::icons as i;
    [
        (
            HttpBodyType::NoBody,
            "none",
            i::ICON_BLOCK.codepoint,
            "None",
        ),
        (
            HttpBodyType::Json,
            "json",
            i::MDI_CODE_JSON.codepoint,
            "JSON",
        ),
        (
            HttpBodyType::UrlEncoded,
            "form",
            i::ICON_FORMAT_LIST_BULLETED.codepoint,
            "Form",
        ),
        (
            HttpBodyType::MultiPart,
            "multipart",
            i::ICON_ATTACH_FILE.codepoint,
            "Multipart",
        ),
        (
            HttpBodyType::GraphQL,
            "graphql",
            i::MDI_GRAPHQL.codepoint,
            "GraphQL",
        ),
        (HttpBodyType::Xml, "xml", i::MDI_XML.codepoint, "XML"),
        (
            HttpBodyType::OtherText,
            "raw",
            i::ICON_TEXT_SNIPPET.codepoint,
            "Raw",
        ),
        (
            HttpBodyType::BinaryFile,
            "binary",
            i::ICON_UPLOAD_FILE.codepoint,
            "Binary",
        ),
    ]
}

/// Content-Type yang dikirim `execute_request` untuk tipe body teks.
fn body_mime_label(body_type: &HttpBodyType) -> &'static str {
    match body_type {
        HttpBodyType::Json | HttpBodyType::GraphQL => "application/json",
        HttpBodyType::Xml => "application/xml",
        HttpBodyType::UrlEncoded => "application/x-www-form-urlencoded",
        HttpBodyType::MultiPart => "multipart/form-data",
        HttpBodyType::OtherText => "text/plain",
        HttpBodyType::BinaryFile => "application/octet-stream",
        HttpBodyType::NoBody => "",
    }
}

/// Pesan error parse JSON (dengan baris/kolom), `None` bila valid atau kosong.
/// Body di atas 512 KB tidak divalidasi supaya UI tetap ringan.
pub(crate) fn json_error(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 512 * 1024 {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(trimmed)
        .err()
        .map(|e| e.to_string())
}

fn render_body_panel(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    use crate::http_client_widgets::{self as w, CodeView, Syntax};
    use crate::window_egui::style;

    let ctx = ui.ctx().clone();
    let segments_src = body_type_segments();
    let segments: Vec<style::NavSegment<'_>> = segments_src
        .iter()
        .map(|(_, key, icon, label)| style::NavSegment { key, icon, label })
        .collect();
    let selected = segments_src
        .iter()
        .find(|(t, ..)| *t == state.body_type)
        .map(|(_, key, ..)| *key)
        .unwrap_or("none");
    if let Some(key) = style::render_segmented_nav(ui, "http_body_type", &segments, selected, 32.0)
        && let Some((t, ..)) = segments_src.iter().find(|(_, k, ..)| *k == key)
    {
        state.body_type = t.clone();
    }

    ui.add_space(8.0);

    match state.body_type {
        HttpBodyType::NoBody => {
            ui.add_space(36.0);
            crate::window_egui::style::empty_state(
                ui,
                egui_icons::icons::ICON_DATA_OBJECT.codepoint,
                "This request has no body",
                "Pick a body type above to send JSON, form data, GraphQL, XML or raw text.",
            );
            ui.add_space(12.0);
            ui.vertical_centered(|ui| {
                if ui
                    .add(
                        style::btn_secondary(format!(
                            "{}  Add JSON body",
                            egui_icons::icons::ICON_ADD.codepoint
                        ))
                        .min_size(egui::vec2(0.0, 30.0)),
                    )
                    .clicked()
                {
                    state.body_type = HttpBodyType::Json;
                    if state.body_text.trim().is_empty() {
                        state.body_text = "{\n  \n}".to_string();
                    }
                }
            });
        }
        HttpBodyType::UrlEncoded | HttpBodyType::MultiPart => {
            egui::ScrollArea::vertical()
                .id_salt("http_form_scroll")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    w::render_kv_table(
                        ui,
                        &mut state.form_data,
                        "http_form_data",
                        &w::KvOptions {
                            suggestions: &[],
                            mask_sensitive: true,
                            key_hint: "field",
                            value_hint: "value",
                        },
                    );
                    if state.body_type == HttpBodyType::MultiPart {
                        ui.add_space(10.0);
                        render_multipart_files(ui, &mut state.form_files, &state.upload_sizes);
                    }
                });
        }
        HttpBodyType::BinaryFile => {
            render_binary_file(ui, &mut state.body_file, &state.upload_sizes)
        }
        HttpBodyType::GraphQL => {
            crate::window_egui::graphql_ui::render_graphql_body(ui, state, toasts)
        }
        HttpBodyType::Json | HttpBodyType::Xml | HttpBodyType::OtherText => {
            let (syntax, hint) = match state.body_type {
                HttpBodyType::Json => (Syntax::Json, "{\n  \"key\": \"value\"\n}"),
                HttpBodyType::Xml => (Syntax::Xml, "<root>\n  <item>value</item>\n</root>"),
                _ => (Syntax::Plain, "Raw request body"),
            };
            let is_json = matches!(state.body_type, HttpBodyType::Json | HttpBodyType::GraphQL);
            let can_beautify = is_json || matches!(state.body_type, HttpBodyType::Xml);

            // ── Toolbar editor ──
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(body_mime_label(&state.body_type))
                        .size(11.5)
                        .family(egui::FontFamily::Monospace)
                        .color(style::nav_text_muted(&ctx)),
                );
                if is_json && !state.body_text.trim().is_empty() {
                    ui.add_space(6.0);
                    match json_error(&state.body_text) {
                        None => {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} Valid JSON",
                                    egui_icons::icons::ICON_CHECK_CIRCLE.codepoint
                                ))
                                .size(11.5)
                                .color(style::theme_success(&ctx)),
                            );
                        }
                        Some(err) => {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} Invalid JSON",
                                    egui_icons::icons::ICON_ERROR.codepoint
                                ))
                                .size(11.5)
                                .color(style::theme_danger(&ctx)),
                            )
                            .on_hover_text(err);
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if style::ai_icon_button(
                        ui,
                        egui_icons::icons::ICON_DELETE.codepoint,
                        "Clear body",
                    )
                    .clicked()
                    {
                        state.body_text.clear();
                    }
                    if style::ai_icon_button(
                        ui,
                        egui_icons::icons::ICON_CONTENT_COPY.codepoint,
                        "Copy body",
                    )
                    .clicked()
                    {
                        ui.ctx().copy_text(state.body_text.clone());
                        toasts.success("Request body copied");
                    }
                    if can_beautify
                        && style::ai_icon_button(
                            ui,
                            egui_icons::icons::ICON_AUTO_FIX_HIGH.codepoint,
                            "Beautify (format) body",
                        )
                        .clicked()
                    {
                        beautify_request_body(state, toasts);
                    }
                });
            });
            ui.add_space(4.0);

            w::render_code_view(
                ui,
                &mut state.body_text,
                CodeView {
                    id_salt: "http_request_body_editor",
                    syntax,
                    wrap: true,
                    hint,
                    search: "",
                },
            );
        }
    }
}

fn beautify_request_body(
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    match state.body_type {
        HttpBodyType::Json | HttpBodyType::GraphQL => match beautify_json(&state.body_text) {
            Some(pretty) => state.body_text = pretty,
            None => toasts.warning("Body is not valid JSON, nothing to format"),
        },
        HttpBodyType::Xml => {
            let pretty = beautify_xml(&state.body_text);
            if !pretty.is_empty() {
                state.body_text = pretty;
            }
        }
        _ => {}
    }
}

// ─── File upload ─────────────────────────────────────────────────────────────

/// Pilih satu file lewat dialog sistem.
fn pick_upload_file() -> Option<std::path::PathBuf> {
    crate::rfd::FileDialog::new()
        .set_title("Choose a file to upload")
        .pick_file()
}

/// "12.3 KB" dari ukuran byte.
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit < UNITS.len() - 1 {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{size:.1} {}", UNITS[unit])
    }
}

/// Muat collection untuk dialog Save bila belum dimuat sejak dialog dibuka.
fn load_save_dialog_workspaces(
    state: &mut HttpClientState,
    load: impl FnOnce() -> Vec<crate::http_collection::HttpWorkspace>,
) {
    if state.save_dialog_loaded {
        return;
    }
    state.save_dialog_loaded = true;
    let mut workspaces = load();
    if workspaces.is_empty() {
        let default_ws = crate::http_collection::create_workspace(&mut workspaces, "Collection");
        state.collection_panel.active_workspace_id = Some(default_ws.id);
    }
    state.workspaces = workspaces;
}

/// Ukuran file upload per path. `std::fs::metadata` dijalankan sekali per
/// path di thread latar; render hanya membaca cache. Path yang dipilih ulang
/// dilupakan dulu supaya ukurannya dibaca lagi.
#[derive(Clone, Default)]
pub struct UploadSizes {
    inner: Arc<Mutex<std::collections::HashMap<std::path::PathBuf, UploadSize>>>,
}

/// Ukuran satu file upload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UploadSize {
    /// Masih dibaca di thread latar.
    Pending,
    Bytes(u64),
    /// File tidak ada atau tidak terbaca.
    Missing,
}

impl std::fmt::Debug for UploadSizes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UploadSizes")
    }
}

impl UploadSizes {
    /// Ukuran dari cache; path baru dibaca di thread latar lalu `repaint`
    /// dipanggil saat hasilnya ada.
    pub fn get(&self, path: &std::path::Path, repaint: impl Fn() + Send + 'static) -> UploadSize {
        let Ok(mut map) = self.inner.lock() else {
            return UploadSize::Missing;
        };
        if let Some(size) = map.get(path) {
            return *size;
        }
        map.insert(path.to_path_buf(), UploadSize::Pending);
        drop(map);
        let inner = self.inner.clone();
        let owned = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("http-upload-stat".into())
            .spawn(move || {
                let size = match std::fs::metadata(&owned) {
                    Ok(m) if m.is_file() => UploadSize::Bytes(m.len()),
                    _ => UploadSize::Missing,
                };
                if let Ok(mut map) = inner.lock() {
                    map.insert(owned, size);
                }
                repaint();
            });
        if let Err(e) = spawned {
            log::warn!("[HTTP] could not read the upload file size: {e}");
            if let Ok(mut map) = self.inner.lock() {
                map.insert(path.to_path_buf(), UploadSize::Missing);
            }
            return UploadSize::Missing;
        }
        UploadSize::Pending
    }

    /// Lupakan ukuran path (dipanggil saat file dipilih ulang).
    pub fn forget(&self, path: &std::path::Path) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(path);
        }
    }
}

/// Nama file dan ukurannya dari cache (tanpa akses disk).
fn upload_file_summary(
    sizes: &UploadSizes,
    ctx: &egui::Context,
    path: &std::path::Path,
) -> (String, UploadSize) {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let repaint_ctx = ctx.clone();
    let size = sizes.get(path, move || repaint_ctx.request_repaint());
    (name, size)
}

/// Body "Binary": satu file yang dikirim apa adanya.
fn render_binary_file(
    ui: &mut egui::Ui,
    body_file: &mut Option<std::path::PathBuf>,
    sizes: &UploadSizes,
) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    let Some(path) = body_file.clone() else {
        ui.add_space(36.0);
        crate::window_egui::style::empty_state(
            ui,
            egui_icons::icons::ICON_UPLOAD_FILE.codepoint,
            "No file chosen",
            "The file is sent as the request body, unchanged. Content-Type defaults to application/octet-stream unless you set it under Headers.",
        );
        ui.add_space(8.0);
        ui.vertical_centered(|ui| {
            if ui.button("Choose File…").clicked()
                && let Some(p) = pick_upload_file()
            {
                sizes.forget(&p);
                *body_file = Some(p);
            }
        });
        return;
    };
    ui.add_space(12.0);
    let (name, size) = upload_file_summary(sizes, &ctx, &path);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(egui_icons::icons::ICON_UPLOAD_FILE.codepoint)
                .size(18.0)
                .color(style::nav_text_muted(&ctx)),
        );
        ui.label(egui::RichText::new(&name).strong());
        match size {
            UploadSize::Bytes(bytes) => {
                ui.label(egui::RichText::new(human_size(bytes)).color(style::nav_text_muted(&ctx)));
            }
            UploadSize::Pending => {
                ui.label(egui::RichText::new("Reading size…").color(style::nav_text_muted(&ctx)));
            }
            UploadSize::Missing => {
                ui.colored_label(ui.visuals().error_fg_color, "File not found or unreadable");
            }
        }
    });
    ui.label(
        egui::RichText::new(path.display().to_string())
            .size(11.0)
            .color(style::nav_text_muted(&ctx)),
    );
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if ui.button("Choose Another File…").clicked()
            && let Some(p) = pick_upload_file()
        {
            sizes.forget(&p);
            *body_file = Some(p);
        }
        if ui.button("Clear").clicked() {
            *body_file = None;
        }
    });
}

/// Bagian file multipart: (nama field, path, aktif).
fn render_multipart_files(
    ui: &mut egui::Ui,
    files: &mut Vec<(String, std::path::PathBuf, bool)>,
    sizes: &UploadSizes,
) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    ui.label(
        egui::RichText::new("Files")
            .size(12.0)
            .color(style::nav_text_muted(&ctx)),
    );
    ui.add_space(4.0);
    let mut remove = None;
    for (i, (field, path, on)) in files.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.checkbox(on, "");
            style::render_text_field(
                ui,
                egui::TextEdit::singleline(field)
                    .id_salt(("http_form_file_field", i))
                    .hint_text("field"),
                160.0,
                None,
            );
            let (name, size) = upload_file_summary(sizes, &ctx, path);
            match size {
                UploadSize::Bytes(bytes) => {
                    ui.label(format!("{name} ({})", human_size(bytes)));
                }
                UploadSize::Pending => {
                    ui.label(name);
                }
                UploadSize::Missing => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("{name} (not found)"));
                }
            }
            if ui
                .small_button("Change…")
                .on_hover_text(path.display().to_string())
                .clicked()
                && let Some(p) = pick_upload_file()
            {
                sizes.forget(&p);
                *path = p;
            }
            if ui
                .small_button(egui_icons::icons::ICON_DELETE.codepoint)
                .on_hover_text("Remove file")
                .clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        files.remove(i);
    }
    if ui
        .button(format!(
            "{} Add File…",
            egui_icons::icons::ICON_UPLOAD_FILE.codepoint
        ))
        .clicked()
        && let Some(p) = pick_upload_file()
    {
        sizes.forget(&p);
        let field = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        files.push((field, p, true));
    }
}

// ─── Auth panel ─────────────────────────────────────────────────────────────

/// Urutan jenis auth di dropdown.
const AUTH_TYPES: [HttpAuthType; 12] = [
    HttpAuthType::NoAuth,
    HttpAuthType::InheritParent,
    HttpAuthType::BearerToken,
    HttpAuthType::InternalToken,
    HttpAuthType::BasicAuth,
    HttpAuthType::DigestAuth,
    HttpAuthType::ApiKey,
    HttpAuthType::JwtBearer,
    HttpAuthType::OAuth1,
    HttpAuthType::OAuth2,
    HttpAuthType::AwsSignature,
    HttpAuthType::NtlmAuth,
];

fn auth_label(auth: &HttpAuthType) -> &'static str {
    match auth {
        HttpAuthType::NoAuth => "No Auth",
        HttpAuthType::InheritParent => "Inherit from Parent",
        HttpAuthType::BearerToken => "Bearer Token",
        HttpAuthType::InternalToken => "X-Internal-Token",
        HttpAuthType::BasicAuth => "Basic Auth",
        HttpAuthType::DigestAuth => "Digest Auth",
        HttpAuthType::ApiKey => "API Key",
        HttpAuthType::JwtBearer => "JWT Bearer",
        HttpAuthType::OAuth1 => "OAuth 1.0",
        HttpAuthType::OAuth2 => "OAuth 2.0",
        HttpAuthType::AwsSignature => "AWS Signature",
        HttpAuthType::NtlmAuth => "NTLM Auth",
    }
}

fn auth_description(auth: &HttpAuthType) -> &'static str {
    match auth {
        HttpAuthType::NoAuth => "The request is sent without authentication.",
        HttpAuthType::InheritParent => {
            "Uses the auth of the nearest parent folder or collection that sets one."
        }
        HttpAuthType::BearerToken => "Sent as the header  Authorization: Bearer <token>",
        HttpAuthType::InternalToken => {
            "Service-to-service token sent as the header  X-Internal-Token: <token>. \
             The header name can be changed."
        }
        HttpAuthType::BasicAuth => {
            "Username and password are sent Base64-encoded in the Authorization header."
        }
        HttpAuthType::DigestAuth => {
            "Sends the request, reads the server's Digest challenge from the 401 response, \
             then resends it with a hashed response (MD5 or SHA-256)."
        }
        HttpAuthType::ApiKey => "The key is sent as a custom header or as a query parameter.",
        HttpAuthType::JwtBearer => {
            "Signs the JSON payload with an HMAC secret on every send. \
             Leave the secret empty to send a ready-made token instead."
        }
        HttpAuthType::OAuth1 => {
            "Signs the request (RFC 5849) and sends the OAuth parameters in the \
             Authorization header."
        }
        HttpAuthType::OAuth2 => {
            "Uses the access token if set and refreshes it with the refresh token when it \
             expires. Otherwise a token is requested from the token URL, or you sign in with \
             the browser (Authorization Code)."
        }
        HttpAuthType::AwsSignature => {
            "Signs the request with AWS Signature Version 4 (API Gateway, S3, Lambda URLs, ...)."
        }
        HttpAuthType::NtlmAuth => {
            "NTLMv2 handshake on one connection, for Windows / IIS endpoints. \
             The username may be written as DOMAIN\\user."
        }
    }
}

/// Field secret dengan tombol mata untuk menampilkan/menyembunyikan isinya.
fn secret_field(ui: &mut egui::Ui, id: &str, value: &mut String, hint: &str, width: f32) {
    // Dicakup ke Ui pemanggil agar dua panel split tidak berbagi state.
    let reveal_id = ui.id().with((id, "reveal"));
    let revealed = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(reveal_id))
        .unwrap_or(false);
    ui.horizontal(|ui| {
        crate::window_egui::style::render_text_field(
            ui,
            egui::TextEdit::singleline(value)
                .id_salt(id)
                .hint_text(hint)
                .password(!revealed),
            width - 32.0,
            None,
        );
        let icon = if revealed {
            egui_icons::icons::ICON_VISIBILITY_OFF
        } else {
            egui_icons::icons::ICON_VISIBILITY
        };
        if crate::window_egui::style::ai_icon_button(
            ui,
            icon.codepoint,
            if revealed { "Hide" } else { "Show" },
        )
        .clicked()
        {
            ui.ctx().data_mut(|d| d.insert_temp(reveal_id, !revealed));
        }
    });
}

/// Label kecil + field teks biasa.
fn auth_text_field(ui: &mut egui::Ui, title: &str, value: &mut String, hint: &str, width: f32) {
    let muted = crate::window_egui::style::nav_text_muted(ui.ctx());
    ui.label(egui::RichText::new(title).size(12.0).color(muted));
    ui.add_space(4.0);
    crate::window_egui::style::render_text_field(
        ui,
        egui::TextEdit::singleline(value).hint_text(hint),
        width - 32.0,
        None,
    );
    ui.add_space(10.0);
}

/// Label kecil + field rahasia dengan tombol tampil/sembunyi.
fn auth_secret_field(
    ui: &mut egui::Ui,
    title: &str,
    id: &str,
    value: &mut String,
    hint: &str,
    width: f32,
) {
    let muted = crate::window_egui::style::nav_text_muted(ui.ctx());
    ui.label(egui::RichText::new(title).size(12.0).color(muted));
    ui.add_space(4.0);
    secret_field(ui, id, value, hint, width);
    ui.add_space(10.0);
}

/// Aksi tombol OAuth 2.0 di editor auth; dijalankan di luar render
/// (`http_oauth_jobs`), karena butuh thread latar dan penyimpanan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AuthEditorAction {
    GetToken,
    CancelSignIn,
    RefreshNow,
    ClearTokens,
}

/// Status sign-in yang ditampilkan editor.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct OAuthFlowStatus<'a> {
    pub running: bool,
    pub last_error: Option<&'a str>,
}

/// "Token expires in 42 min", "Token expired", "No token".
pub(crate) fn token_status(a: &crate::http_auth::HttpAuthExtra, now: i64) -> String {
    if a.oauth2_access_token.trim().is_empty() {
        return "No token".into();
    }
    if a.oauth2_expires_at <= 0 {
        return "Token set (expiry unknown)".into();
    }
    let left = a.oauth2_expires_at - now;
    if left <= 0 {
        "Token expired".into()
    } else if left < 60 {
        format!("Token expires in {left} s")
    } else if left < 2 * 3600 {
        format!("Token expires in {} min", left / 60)
    } else {
        format!("Token expires in {} h", left / 3600)
    }
}

/// Field grant authorization code beserta tombol sign-in dan status token.
fn render_oauth_code_fields(
    ui: &mut egui::Ui,
    a: &mut crate::http_auth::HttpAuthExtra,
    flow: Option<OAuthFlowStatus<'_>>,
    w: f32,
) -> Option<AuthEditorAction> {
    use crate::window_egui::style;
    let muted = style::nav_text_muted(ui.ctx());
    let mut action = None;
    auth_text_field(
        ui,
        "Auth URL",
        &mut a.oauth2_auth_url,
        "https://auth.example.com/authorize",
        w,
    );
    auth_text_field(
        ui,
        "Token URL",
        &mut a.oauth2_token_url,
        "https://auth.example.com/oauth/token",
        w,
    );
    auth_text_field(ui, "Client ID", &mut a.oauth2_client_id, "client id", w);
    auth_secret_field(
        ui,
        "Client Secret (optional with PKCE)",
        "http_auth_oauth2_cs",
        &mut a.oauth2_client_secret,
        "client secret",
        w,
    );
    auth_text_field(ui, "Scope", &mut a.oauth2_scope, "openid profile", w);
    auth_text_field(
        ui,
        "Callback URL",
        &mut a.oauth2_callback_url,
        crate::http_auth::DEFAULT_CALLBACK_URL,
        w,
    );
    ui.label(
        egui::RichText::new("Register this exact redirect URI with the provider")
            .size(11.5)
            .color(muted),
    );
    ui.add_space(6.0);
    let mut pkce = !a.oauth2_disable_pkce;
    if ui.checkbox(&mut pkce, "Use PKCE (S256)").changed() {
        a.oauth2_disable_pkce = !pkce;
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.radio_value(
            &mut a.oauth2_client_auth_in_body,
            false,
            "Client secret in Basic header",
        );
        ui.radio_value(&mut a.oauth2_client_auth_in_body, true, "In request body");
    });
    ui.add_space(10.0);

    let now = chrono::Utc::now().timestamp();
    ui.label(
        egui::RichText::new(token_status(a, now))
            .size(12.0)
            .color(muted),
    );
    ui.add_space(4.0);
    let flow = flow.unwrap_or_default();
    ui.horizontal_wrapped(|ui| {
        #[cfg(not(target_os = "ios"))]
        if flow.running {
            ui.label(egui::RichText::new("Waiting for the browser…").color(muted));
            if ui
                .button(format!(
                    "{} Cancel",
                    egui_icons::icons::ICON_CANCEL.codepoint
                ))
                .clicked()
            {
                action = Some(AuthEditorAction::CancelSignIn);
            }
        } else if ui
            .button(format!(
                "{} Get New Access Token",
                egui_icons::icons::ICON_LOGIN.codepoint
            ))
            .clicked()
        {
            action = Some(AuthEditorAction::GetToken);
        }
        if !flow.running
            && !a.oauth2_refresh_token.trim().is_empty()
            && ui
                .button(format!(
                    "{} Refresh Now",
                    egui_icons::icons::ICON_SYNC.codepoint
                ))
                .clicked()
        {
            action = Some(AuthEditorAction::RefreshNow);
        }
        let has_tokens = !a.oauth2_access_token.is_empty() || !a.oauth2_refresh_token.is_empty();
        if has_tokens && ui.button("Clear Tokens").clicked() {
            action = Some(AuthEditorAction::ClearTokens);
        }
    });
    #[cfg(target_os = "ios")]
    ui.label(
        egui::RichText::new(crate::window_egui::http_oauth_jobs::IOS_HINT)
            .size(11.5)
            .color(muted),
    );
    if let Some(e) = flow.last_error {
        ui.add_space(4.0);
        ui.colored_label(style::tone_color(ui.ctx(), style::Tone::Danger), e);
    }
    ui.add_space(10.0);
    action
}

/// Batas ukuran file private key yang dibaca lewat "Load from File…".
const JWT_KEY_MAX_BYTES: u64 = 64 * 1024;

/// Field private key PEM untuk JWT RS*/ES*: tersembunyi secara default,
/// multiline saat ditampilkan, plus tombol muat dari file.
fn jwt_private_key_field(ui: &mut egui::Ui, value: &mut String, width: f32) {
    use crate::window_egui::style;
    let muted = style::nav_text_muted(ui.ctx());
    ui.label(
        egui::RichText::new("Private key (PEM)")
            .size(12.0)
            .color(muted),
    );
    ui.add_space(4.0);
    let reveal_id = ui.id().with(("http_auth_jwt_key", "reveal"));
    let error_id = ui.id().with(("http_auth_jwt_key", "load_error"));
    let revealed = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(reveal_id))
        .unwrap_or(false);
    if revealed {
        style::render_text_field(
            ui,
            egui::TextEdit::multiline(value)
                .id_salt("http_auth_jwt_key")
                .desired_rows(6)
                .code_editor()
                .hint_text("-----BEGIN PRIVATE KEY-----"),
            width - 32.0,
            None,
        );
    } else {
        let summary = if value.trim().is_empty() {
            "No key (empty = send the token below as-is)".to_string()
        } else {
            format!("Key hidden ({} characters)", value.chars().count())
        };
        ui.label(egui::RichText::new(summary).color(muted));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let icon = if revealed {
            egui_icons::icons::ICON_VISIBILITY_OFF
        } else {
            egui_icons::icons::ICON_VISIBILITY
        };
        if style::ai_icon_button(ui, icon.codepoint, if revealed { "Hide" } else { "Show" })
            .clicked()
        {
            ui.ctx().data_mut(|d| {
                d.insert_temp(reveal_id, !revealed);
            });
        }
        let load = ui.button(format!(
            "{} Load from File…",
            egui_icons::icons::ICON_UPLOAD_FILE.codepoint
        ));
        if load.clicked()
            && let Some(path) = crate::rfd::FileDialog::new()
                .set_title("Choose a private key (PEM)")
                .pick_file()
        {
            let result = read_small_text_file(&path, JWT_KEY_MAX_BYTES);
            match result {
                Ok(text) => {
                    *value = text;
                    ui.ctx().data_mut(|d| {
                        d.remove::<String>(error_id);
                    });
                }
                Err(e) => {
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(error_id, e);
                    });
                }
            }
        }
    });
    if let Some(e) = ui.ctx().data(|d| d.get_temp::<String>(error_id)) {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    ui.add_space(10.0);
}

/// Baca file teks kecil yang dipilih user; menolak file di atas `max` byte.
fn read_small_text_file(path: &std::path::Path, max: u64) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| format!("Could not open the file: {e}"))?;
    let mut buf = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("Could not read the file: {e}"))?;
    if buf.len() as u64 > max {
        return Err(format!("The file is larger than {} KB", max / 1024));
    }
    String::from_utf8(buf).map_err(|_| "The file is not a text (PEM) file".to_string())
}

/// Validasi tanda tangan JWT untuk ditampilkan di editor. Hasilnya disimpan
/// per isi field supaya RSA tidak ditandatangani ulang tiap frame.
fn jwt_check_cached(ui: &egui::Ui, a: &crate::http_auth::HttpAuthExtra) -> Option<String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (
        a.jwt_algorithm.label(),
        &a.jwt_secret,
        a.jwt_secret_base64,
        &a.jwt_payload,
        &a.jwt_kid,
    )
        .hash(&mut h);
    let key = h.finish();
    // Satu entri per editor: (hash isi, hasil); tidak menumpuk saat mengetik.
    let id = ui.id().with("http_auth_jwt_check");
    if let Some((k, cached)) = ui.ctx().data(|d| d.get_temp::<(u64, Option<String>)>(id))
        && k == key
    {
        return cached;
    }
    let result = crate::http_auth::sign::jwt_sign(
        a.jwt_algorithm,
        &a.jwt_secret,
        a.jwt_secret_base64,
        &a.jwt_payload,
        &a.jwt_kid,
    )
    .err();
    ui.ctx().data_mut(|d| {
        d.insert_temp(id, (key, result.clone()));
    });
    result
}

/// Label kecil + dropdown pilihan enum.
fn auth_combo<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    title: &str,
    id: &str,
    value: &mut T,
    options: &[T],
    label: fn(T) -> &'static str,
) {
    let muted = crate::window_egui::style::nav_text_muted(ui.ctx());
    ui.label(egui::RichText::new(title).size(12.0).color(muted));
    ui.add_space(4.0);
    egui::ComboBox::from_id_salt(id)
        .width(220.0)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            for opt in options {
                ui.selectable_value(value, *opt, label(*opt));
            }
        });
    ui.add_space(10.0);
}

/// Auth tab request: editor auth atas salinan field auth state, plus sumber
/// auth yang diwarisi bila "Inherit from Parent" dipilih.
fn render_auth_panel(ui: &mut egui::Ui, state: &mut HttpClientState) {
    let mut draft = crate::http_collection::ParentAuth {
        auth_type: state.auth_type.clone(),
        bearer_token: state.bearer_token.clone(),
        basic_user: state.basic_user.clone(),
        basic_pass: state.basic_pass.clone(),
        api_key_name: state.api_key_name.clone(),
        api_key_value: state.api_key_value.clone(),
        api_key_in_header: state.api_key_in_header,
        auth: state.auth.clone(),
    };
    let hint = inherited_auth_hint(state);
    let flow = crate::window_egui::http_oauth_jobs::flow_status(state.oauth_flow.as_ref());
    if flow.running {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    if let Some(action) = render_auth_editor(ui, &mut draft, true, Some(&hint), Some(flow)) {
        state.oauth_action = Some(action);
    }
    state.auth_type = draft.auth_type;
    state.bearer_token = draft.bearer_token;
    state.basic_user = draft.basic_user;
    state.basic_pass = draft.basic_pass;
    state.api_key_name = draft.api_key_name;
    state.api_key_value = draft.api_key_value;
    state.api_key_in_header = draft.api_key_in_header;
    state.auth = draft.auth;
}

/// Kalimat sumber auth yang diwarisi request di tab ini.
fn inherited_auth_hint(state: &HttpClientState) -> String {
    let inherited = match &state.live_parent_auth {
        Some(live) => live
            .as_ref()
            .map(|(src, a)| (src.clone(), a.auth_type.clone())),
        None => crate::http_send::state_parent_auth(state, &state.workspaces)
            .map(|(src, a)| (src, a.auth_type.clone())),
    };
    match inherited {
        Some((source, auth_type)) => format!(
            "Inherits {} from \"{}\". Change it with Edit Auth… on that folder or collection.",
            auth_label(&auth_type),
            source
        ),
        None if crate::http_send::state_auth_scope(state, &[]).is_none() => {
            "Save this request in a collection to inherit the auth of its folder or collection."
                .to_string()
        }
        None => "No auth inherited: no parent folder or collection sets one. \
                 Use Edit Auth… on a folder or collection to add it."
            .to_string(),
    }
}

/// Editor auth yang dipakai tab request dan dialog Edit Auth folder/collection.
/// `allow_inherit` = tampilkan "Inherit from Parent"; `inherit_hint` = kalimat
/// yang ditampilkan saat pilihan itu aktif.
pub(crate) fn render_auth_editor(
    ui: &mut egui::Ui,
    state: &mut crate::http_collection::ParentAuth,
    allow_inherit: bool,
    inherit_hint: Option<&str>,
    flow: Option<OAuthFlowStatus<'_>>,
) -> Option<AuthEditorAction> {
    use crate::http_auth::{JwtAlgorithm, OAuth1Method, OAuth2Grant};
    use crate::window_egui::style;
    let mut action = None;
    let ctx = ui.ctx().clone();
    let muted = style::nav_text_muted(&ctx);
    let w = ui.available_width().min(460.0);
    let label = |text: &str| egui::RichText::new(text).size(12.0).color(muted);

    ui.horizontal(|ui| {
        ui.label(label("Type"));
        ui.add_space(8.0);
        egui::ComboBox::from_id_salt("http_auth_type")
            .width(220.0)
            .selected_text(auth_label(&state.auth_type))
            .show_ui(ui, |ui| {
                for auth in AUTH_TYPES {
                    if !allow_inherit && auth == HttpAuthType::InheritParent {
                        continue;
                    }
                    let text = auth_label(&auth);
                    ui.selectable_value(&mut state.auth_type, auth, text);
                }
            });
    });
    ui.add_space(6.0);
    ui.label(label(auth_description(&state.auth_type)).size(11.5));
    if state.auth_type == HttpAuthType::InheritParent
        && let Some(hint) = inherit_hint
    {
        ui.add_space(4.0);
        ui.label(label(hint).size(11.5));
    }
    ui.add_space(12.0);

    let a = &mut state.auth;
    match state.auth_type {
        HttpAuthType::BearerToken => {
            auth_secret_field(
                ui,
                "Token",
                "http_auth_bearer",
                &mut state.bearer_token,
                "Bearer token",
                w,
            );
        }
        HttpAuthType::InternalToken => {
            auth_text_field(
                ui,
                "Header name",
                &mut a.internal_header,
                crate::http_auth::DEFAULT_INTERNAL_HEADER,
                w,
            );
            auth_secret_field(
                ui,
                "Token",
                "http_auth_internal",
                &mut a.internal_token,
                "internal service token or {{INTERNAL_TOKEN}}",
                w,
            );
        }
        HttpAuthType::BasicAuth | HttpAuthType::DigestAuth | HttpAuthType::NtlmAuth => {
            let user_hint = if state.auth_type == HttpAuthType::NtlmAuth {
                "username or DOMAIN\\username"
            } else {
                "username"
            };
            auth_text_field(ui, "Username", &mut state.basic_user, user_hint, w);
            auth_secret_field(
                ui,
                "Password",
                "http_auth_basic_pass",
                &mut state.basic_pass,
                "password",
                w,
            );
            if state.auth_type == HttpAuthType::NtlmAuth {
                auth_text_field(ui, "Domain", &mut a.ntlm_domain, "optional", w);
                auth_text_field(ui, "Workstation", &mut a.ntlm_workstation, "optional", w);
            }
        }
        HttpAuthType::ApiKey => {
            auth_text_field(ui, "Key name", &mut state.api_key_name, "X-API-Key", w);
            auth_secret_field(
                ui,
                "Key value",
                "http_auth_api_key",
                &mut state.api_key_value,
                "your-api-key",
                w,
            );
            ui.label(label("Add to"));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.radio_value(&mut state.api_key_in_header, true, "Header");
                ui.radio_value(&mut state.api_key_in_header, false, "Query param");
            });
        }
        HttpAuthType::JwtBearer => {
            auth_combo(
                ui,
                "Algorithm",
                "http_auth_jwt_alg",
                &mut a.jwt_algorithm,
                &JwtAlgorithm::ALL,
                JwtAlgorithm::label,
            );
            if a.jwt_algorithm.is_asymmetric() {
                jwt_private_key_field(ui, &mut a.jwt_secret, w);
            } else {
                auth_secret_field(
                    ui,
                    "Secret",
                    "http_auth_jwt_secret",
                    &mut a.jwt_secret,
                    "HMAC secret (empty = send the token below as-is)",
                    w,
                );
                ui.checkbox(&mut a.jwt_secret_base64, "Secret is Base64 encoded");
                ui.add_space(10.0);
            }
            auth_text_field(ui, "Key ID (kid)", &mut a.jwt_kid, "optional", w);
            ui.label(label("Payload (JSON)"));
            ui.add_space(4.0);
            style::render_text_field(
                ui,
                egui::TextEdit::multiline(&mut a.jwt_payload)
                    .desired_rows(4)
                    .code_editor()
                    .hint_text("{\"sub\": \"1234\", \"role\": \"admin\"}"),
                w - 32.0,
                None,
            );
            ui.add_space(10.0);
            auth_text_field(ui, "Header prefix", &mut a.jwt_prefix, "Bearer", w);
            if a.jwt_secret.is_empty() {
                auth_secret_field(
                    ui,
                    "Token",
                    "http_auth_bearer",
                    &mut state.bearer_token,
                    "ready-made JWT",
                    w,
                );
            } else if let Some(e) = jwt_check_cached(ui, a) {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
        HttpAuthType::OAuth1 => {
            auth_combo(
                ui,
                "Signature method",
                "http_auth_oauth1_method",
                &mut a.oauth1_method,
                &OAuth1Method::ALL,
                OAuth1Method::label,
            );
            auth_text_field(
                ui,
                "Consumer key",
                &mut a.oauth1_consumer_key,
                "consumer key",
                w,
            );
            auth_secret_field(
                ui,
                "Consumer secret",
                "http_auth_oauth1_cs",
                &mut a.oauth1_consumer_secret,
                "consumer secret",
                w,
            );
            auth_text_field(ui, "Access token", &mut a.oauth1_token, "optional", w);
            auth_secret_field(
                ui,
                "Token secret",
                "http_auth_oauth1_ts",
                &mut a.oauth1_token_secret,
                "optional",
                w,
            );
            auth_text_field(ui, "Realm", &mut a.oauth1_realm, "optional", w);
        }
        HttpAuthType::OAuth2 => {
            auth_secret_field(
                ui,
                "Access token",
                "http_auth_oauth2_token",
                &mut a.oauth2_access_token,
                "leave empty to request one from the token URL",
                w,
            );
            auth_text_field(ui, "Header prefix", &mut a.oauth2_prefix, "Bearer", w);
            auth_combo(
                ui,
                "Grant type",
                "http_auth_oauth2_grant",
                &mut a.oauth2_grant,
                &OAuth2Grant::ALL,
                OAuth2Grant::label,
            );
            if a.oauth2_grant == OAuth2Grant::AuthorizationCode {
                action = render_oauth_code_fields(ui, a, flow, w);
            } else if a.oauth2_grant != OAuth2Grant::Manual {
                auth_text_field(
                    ui,
                    "Token URL",
                    &mut a.oauth2_token_url,
                    "https://auth.example.com/oauth/token",
                    w,
                );
                auth_text_field(ui, "Client ID", &mut a.oauth2_client_id, "client id", w);
                auth_secret_field(
                    ui,
                    "Client secret",
                    "http_auth_oauth2_cs",
                    &mut a.oauth2_client_secret,
                    "client secret",
                    w,
                );
                if a.oauth2_grant == OAuth2Grant::Password {
                    auth_text_field(ui, "Username", &mut a.oauth2_username, "username", w);
                    auth_secret_field(
                        ui,
                        "Password",
                        "http_auth_oauth2_pass",
                        &mut a.oauth2_password,
                        "password",
                        w,
                    );
                }
                auth_text_field(ui, "Scope", &mut a.oauth2_scope, "read write", w);
                ui.label(label("Client authentication"));
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut a.oauth2_client_auth_in_body,
                        false,
                        "Basic auth header",
                    );
                    ui.radio_value(&mut a.oauth2_client_auth_in_body, true, "In request body");
                });
                ui.add_space(10.0);
                if ui.button("Clear cached tokens").clicked() {
                    crate::http_auth::oauth2::clear_cache();
                }
            }
        }
        HttpAuthType::AwsSignature => {
            auth_text_field(ui, "Access key", &mut a.aws_access_key, "AKIA...", w);
            auth_secret_field(
                ui,
                "Secret key",
                "http_auth_aws_secret",
                &mut a.aws_secret_key,
                "secret access key",
                w,
            );
            auth_text_field(ui, "Region", &mut a.aws_region, "us-east-1", w);
            auth_text_field(ui, "Service name", &mut a.aws_service, "execute-api", w);
            auth_secret_field(
                ui,
                "Session token",
                "http_auth_aws_session",
                &mut a.aws_session_token,
                "optional (temporary credentials)",
                w,
            );
        }
        HttpAuthType::NoAuth | HttpAuthType::InheritParent => {}
    }
    action
}

// ─── Response panel ──────────────────────────────────────────────────────────

fn cancel_request(
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    // Menjatuhkan receiver cukup: thread latar selesai sendiri dan hasilnya
    // dibuang karena `send` ke channel yang sudah ditutup gagal diam-diam.
    state.is_loading = false;
    state.response_receiver = None;
    state.request_started = None;
    log::info!("[HTTP] request cancelled by user");
    toasts.info("Request cancelled");
}

/// Deteksi bahasa body response dari Content-Type, dengan fallback sniffing
/// untuk server yang mengirim JSON tanpa header yang benar.
fn response_syntax(headers: &[(String, String)], body: &str) -> crate::http_client_widgets::Syntax {
    use crate::http_client_widgets::Syntax;
    let ct = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.to_ascii_lowercase())
        .unwrap_or_default();
    if ct.contains("json") {
        return Syntax::Json;
    }
    if ct.contains("xml") || ct.contains("html") {
        return Syntax::Xml;
    }
    let t = body.trim_start();
    if t.starts_with('{') || t.starts_with('[') {
        Syntax::Json
    } else if t.starts_with('<') {
        Syntax::Xml
    } else {
        Syntax::Plain
    }
}

fn render_response_panel(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut Toasts,
    ai: &AiBackend,
) {
    if state.is_loading {
        render_response_loading(ui, state, toasts);
        return;
    }
    // Entri riwayat yang sedang dilihat menggantikan respons terbaru di meta,
    // Body, Headers dan Raw.
    let history_entry = viewed_history_entry(state);
    if history_entry.is_none()
        && (state.response_error.is_some() || state.response_status.is_none())
    {
        render_no_response(ui, state, ai);
        return;
    }

    use crate::http_client_widgets::{self as w, CodeView, Syntax, TabItem};
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    let muted = style::theme_muted_text(&ctx);
    let syntax = match &history_entry {
        Some(e) => response_syntax(&e.headers, &e.body),
        None => response_syntax(&state.response_headers, &state.response_body),
    };
    let meta = shown_meta(state, history_entry.as_deref());

    // ── Meta: status · waktu · ukuran · aksi ──
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let status_text = format!("{} {}", meta.status_label, meta.status_text);
        crate::window_egui::style::pill(
            ui,
            None,
            status_text.trim(),
            w::status_color(&ctx, meta.status),
        );
        if let Some(ms) = meta.time_ms {
            let timing = if history_entry.is_none() {
                state.response_timing.as_ref()
            } else {
                None
            };
            crate::window_egui::style::pill(
                ui,
                Some(egui_icons::icons::ICON_TIMER.codepoint),
                &w::format_duration(ms),
                muted,
            )
            .on_hover_ui(|ui| match timing {
                Some(timing) => render_timing_breakdown(ui, timing),
                None => {
                    ui.label("Total time");
                }
            });
        }
        if let Some(bytes) = meta.size {
            crate::window_egui::style::pill(
                ui,
                Some(egui_icons::icons::ICON_DATA_OBJECT.codepoint),
                &w::format_bytes(bytes),
                muted,
            )
            .on_hover_text("Response body size");
        }
        if let Some((label, hover)) = meta.truncated {
            crate::window_egui::style::pill(
                ui,
                Some(egui_icons::icons::ICON_WARNING.codepoint),
                label,
                style::tone_color(&ctx, style::Tone::Warning),
            )
            .on_hover_text(hover);
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let shown_body = history_entry.as_ref().map(|e| e.body.as_str());
            // Simpan respons terbaru sebagai contoh request collection (bahan
            // mock server); tidak saat melihat entri riwayat.
            if history_entry.is_none()
                && state.saved_request_id.is_some()
                && state.test_step.is_none()
                && style::ai_icon_button(
                    ui,
                    egui_icons::icons::ICON_SAVE.codepoint,
                    "Save response as example",
                )
                .clicked()
            {
                let status = state.response_status.unwrap_or(0);
                state.save_example_dialog = Some(
                    format!("{} {}", status, state.response_status_text)
                        .trim()
                        .to_string(),
                );
                state.save_example_default = false;
            }
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            if style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_DOWNLOAD.codepoint,
                "Save response body to file",
            )
            .clicked()
            {
                save_response_to_file(state, syntax, toasts, shown_body);
            }
            if style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_CONTENT_COPY.codepoint,
                "Copy response body",
            )
            .clicked()
            {
                ui.ctx().copy_text(
                    shown_body
                        .map(str::to_string)
                        .unwrap_or_else(|| state.response_body.clone()),
                );
                toasts.success("Response body copied");
            }
            if history_entry.is_none()
                && matches!(syntax, Syntax::Json | Syntax::Xml)
                && style::ai_icon_button(
                    ui,
                    egui_icons::icons::ICON_AUTO_FIX_HIGH.codepoint,
                    "Beautify response body",
                )
                .clicked()
            {
                if syntax == Syntax::Json {
                    if let Some(pretty) = beautify_json(&state.response_body) {
                        state.response_body = pretty;
                    }
                } else {
                    let pretty = beautify_xml(&state.response_body);
                    if !pretty.is_empty() {
                        state.response_body = pretty;
                    }
                }
            }
        });
    });
    ui.add_space(6.0);

    // ── Tab ──
    let checks_failed = state.last_script.as_ref().map_or(0, |o| o.failed());
    let items = [
        TabItem {
            label: "Body",
            badge: None,
            dot: false,
        },
        TabItem {
            label: "Headers",
            badge: Some(state.response_headers.len()),
            dot: false,
        },
        TabItem {
            label: "Raw",
            badge: None,
            dot: false,
        },
        TabItem {
            label: "AI",
            badge: None,
            dot: state.ai.explanation.is_some(),
        },
        TabItem {
            label: "Cookies",
            badge: Some(crate::http_cookies::response_cookies(&state.response_headers).len()),
            dot: false,
        },
        TabItem {
            label: "Checks",
            badge: Some(checks_failed),
            dot: checks_failed > 0,
        },
        TabItem {
            label: "History",
            badge: state.history.as_ref().map(|h| h.len()),
            dot: false,
        },
    ];
    let active = match state.response_tab {
        HttpResponseTab::Body => 0,
        HttpResponseTab::Headers => 1,
        HttpResponseTab::Raw => 2,
        HttpResponseTab::Ai => 3,
        HttpResponseTab::Cookies => 4,
        HttpResponseTab::Checks => 5,
        HttpResponseTab::History => 6,
    };
    let show_body_tools = matches!(state.response_tab, HttpResponseTab::Body);
    let match_count = if show_body_tools && !state.response_search.is_empty() {
        let body = match &history_entry {
            Some(e) => e.body.as_str(),
            None => state.response_body.as_str(),
        };
        Some(w::match_ranges(body, &state.response_search).len())
    } else {
        None
    };
    let search = &mut state.response_search;
    let wrap = &mut state.response_wrap;
    let clicked = w::render_tab_strip(ui, "http_response_tabs", &items, active, |ui| {
        if !show_body_tools {
            return;
        }
        if crate::window_egui::style::icon_toggle(
            ui,
            egui_icons::icons::ICON_WRAP_TEXT.codepoint,
            "Wrap long lines",
            *wrap,
        )
        .clicked()
        {
            *wrap = !*wrap;
        }
        style::render_search_field(ui, search, "Find in body", 180.0);
        if let Some(n) = match_count {
            ui.label(
                egui::RichText::new(match n {
                    1 => "1 match".to_string(),
                    n => format!("{n} matches"),
                })
                .size(11.5)
                .color(muted),
            );
        }
    });
    if let Some(i) = clicked {
        state.response_tab = match i {
            0 => HttpResponseTab::Body,
            1 => HttpResponseTab::Headers,
            2 => HttpResponseTab::Raw,
            3 => HttpResponseTab::Ai,
            4 => HttpResponseTab::Cookies,
            5 => HttpResponseTab::Checks,
            _ => HttpResponseTab::History,
        };
    }
    ui.add_space(8.0);

    if let Some(entry) = &history_entry
        && matches!(
            state.response_tab,
            HttpResponseTab::Body | HttpResponseTab::Headers | HttpResponseTab::Raw
        )
    {
        render_history_banner(ui, state, entry);
    }

    match state.response_tab {
        HttpResponseTab::Body => {
            if let Some(entry) = &history_entry {
                let mut body: &str = entry.body.as_str();
                w::render_code_view(
                    ui,
                    &mut body,
                    CodeView {
                        id_salt: "http_response_history_body_view",
                        syntax: response_syntax(&entry.headers, &entry.body),
                        wrap: state.response_wrap,
                        hint: "",
                        search: &state.response_search,
                    },
                );
                return;
            }
            render_body_view_switch(ui, state);
            match state.response_view {
                ResponseView::Tree if state.response_json.is_some() => {
                    render_response_tree(ui, state, toasts);
                    return;
                }
                ResponseView::Preview
                    if state.preview.kind != crate::http_preview::PreviewKind::None =>
                {
                    crate::window_egui::http_preview_ui::render_preview(ui, state);
                    return;
                }
                _ => {}
            }
            if state.response_body.is_empty() {
                ui.add_space(24.0);
                crate::window_egui::style::empty_state(
                    ui,
                    egui_icons::icons::ICON_NOTES.codepoint,
                    "Empty response body",
                    "The server returned no content.",
                );
                return;
            }
            let mut body: &str = state.response_body.as_str();
            w::render_code_view(
                ui,
                &mut body,
                CodeView {
                    id_salt: "http_response_body_view",
                    syntax,
                    wrap: state.response_wrap,
                    hint: "",
                    search: &state.response_search,
                },
            );
        }
        HttpResponseTab::Headers => match &history_entry {
            Some(entry) => render_response_headers(ui, &entry.headers, toasts),
            None => render_response_headers(ui, &state.response_headers, toasts),
        },
        HttpResponseTab::Raw => {
            let raw: Arc<str> = match &history_entry {
                // Teks Raw entri riwayat disimpan sekali, bukan dibangun tiap frame.
                Some(e) => match &state.history_raw_cache {
                    Some((at, text)) if *at == e.at_ms => text.clone(),
                    _ => {
                        let text: Arc<str> = raw_text(e.status, "", &e.headers, &e.body).into();
                        state.history_raw_cache = Some((e.at_ms, text.clone()));
                        text
                    }
                },
                None => raw_response_text(state).into(),
            };
            let mut raw_ref: &str = &raw;
            w::render_code_view(
                ui,
                &mut raw_ref,
                CodeView {
                    id_salt: "http_response_raw_view",
                    syntax: Syntax::Plain,
                    wrap: state.response_wrap,
                    hint: "",
                    search: "",
                },
            );
        }
        HttpResponseTab::Ai => render_ai_explanation(ui, state, ai),
        HttpResponseTab::Cookies => render_response_cookies(ui, state),
        HttpResponseTab::Checks => render_response_checks(ui, state),
        HttpResponseTab::History => render_response_history(ui, state),
    }
}

/// Tab request "Scripts": before send, simpan dari respons, checks. Di tab
/// langkah suite hanya catatan, karena editor langkah memegang aturannya.
fn render_scripts_panel(ui: &mut egui::Ui, state: &mut HttpClientState) {
    use crate::window_egui::style::{self, tokens};
    use egui_icons::icons as ic;

    if state.test_step.is_some() {
        ui.add_space(tokens::SPACE_XL);
        style::empty_state(
            ui,
            ic::ICON_RULE.codepoint,
            "Scripts are edited in the suite",
            "This request is a test step; edit its extract and checks in the suite.",
        );
        return;
    }
    if state.script.unsupported.is_some() {
        ui.add_space(tokens::SPACE_XL);
        style::empty_state(
            ui,
            ic::ICON_RULE.codepoint,
            "Script from a newer version",
            "This script was made by a newer version of Tabular. It is kept unchanged and does not run here.",
        );
        return;
    }
    let results = state
        .last_script
        .as_ref()
        .map(|o| o.assertions.clone())
        .unwrap_or_default();
    let before = state.script.clone();
    render_script_editors(ui, &mut state.script, &results);
    forget_stale_results(state, &before);
}

/// Hasil check terakhir tidak lagi sejajar dengan baris setelah script
/// diubah (baris dihapus, ditambah, diedit), jadi dibuang.
fn forget_stale_results(state: &mut HttpClientState, before: &crate::http_script::RequestScript) {
    if state.script != *before {
        state.last_script = None;
    }
}

/// Tiga editor tab Scripts: before send, simpan dari respons, checks.
fn render_script_editors(
    ui: &mut egui::Ui,
    script: &mut crate::http_script::RequestScript,
    results: &[crate::http_tests::AssertResult],
) {
    use crate::window_egui::http_rules_ui::{self as rules, RowHints};
    use crate::window_egui::style::{self, tokens};
    use egui_icons::icons as ic;

    style::section_header(
        ui,
        ic::ICON_FUNCTIONS.codepoint,
        "Before send",
        Some("Set variables right before the request is sent. Later rows may use earlier ones."),
    );
    rules::set_var_rows(
        ui,
        "http_script_before",
        &mut script.before,
        RowHints {
            first: "order_id",
            second: "{{$uuid}}, {{$timestamp}}, text with {{vars}}",
            help: "Dynamic values: {{$uuid}}, {{$timestamp}}, {{$timestampMs}}, \
                   {{$isoTimestamp}}, {{$randomInt}}, {{$randomString}}, {{$randomEmail}}. \
                   Each value is created once per send.",
        },
    );
    if ui
        .small_button(format!("{} Add variable", ic::ICON_ADD.codepoint))
        .clicked()
    {
        script.before.push(crate::http_script::SetVar {
            var: String::new(),
            value: "{{$uuid}}".into(),
            enabled: true,
        });
    }
    ui.add_space(tokens::SPACE_LG);

    style::section_header(
        ui,
        ic::ICON_DATA_OBJECT.codepoint,
        "Save from response",
        Some("Saved values become session variables for every request in this collection."),
    );
    rules::extract_rows(
        ui,
        "http_script_extract",
        &mut script.extract,
        RowHints {
            first: "token",
            second: "json:$.token, header:Location, cookie:session, status",
            help: rules::RESPONSE_FIELD_HELP,
        },
    );
    if ui
        .small_button(format!("{} Add value", ic::ICON_ADD.codepoint))
        .clicked()
    {
        script.extract.push(crate::http_tests::Extract {
            var: String::new(),
            from: "json:$.token".into(),
        });
    }
    ui.add_space(tokens::SPACE_LG);

    style::section_header(
        ui,
        ic::ICON_RULE.codepoint,
        "Checks",
        Some("Checked on every response; results appear in the Checks response tab."),
    );
    // Hasil terakhir sejajar dengan baris check bila tidak ada baris kosong
    // yang dilewati runner; extract yang hilang ada di belakang daftar hasil.
    let n = script.assertions.len();
    let aligned = (n > 0
        && results.len() >= n
        && script
            .assertions
            .iter()
            .all(|a| !a.target.trim().is_empty()))
    .then(|| &results[..n]);
    rules::assertion_rows(
        ui,
        "http_script_checks",
        &mut script.assertions,
        aligned,
        RowHints {
            first: "status",
            second: "200",
            help: rules::RESPONSE_FIELD_HELP,
        },
    );
    if ui
        .small_button(format!("{} Add check", ic::ICON_ADD.codepoint))
        .clicked()
    {
        script.assertions.push(crate::http_tests::Assertion {
            target: "status".into(),
            op: crate::http_tests::AssertOp::Equals,
            value: "200".into(),
        });
    }
}

/// Batas panjang teks di tab Checks; body respons utuh tidak digambar tiap frame.
const CHECK_TEXT_MAX: usize = 200;

/// Teks satu baris tab Checks: (assertion, nilai aktual tersamar), dipotong.
fn check_row_texts(r: &crate::http_tests::AssertResult) -> (String, String) {
    let text = crate::repo_scan::truncate_chars(&r.assertion.describe(), CHECK_TEXT_MAX);
    let actual = match &r.actual {
        Some(v) => crate::repo_scan::truncate_chars(
            &crate::http_tests::display_var_value(&r.assertion.target, v),
            CHECK_TEXT_MAX,
        ),
        None => "(missing)".into(),
    };
    (text, actual)
}

/// Nilai variabel tersimpan untuk tab Checks: tersamar dan dipotong.
fn saved_var_text(name: &str, value: &str) -> String {
    crate::repo_scan::truncate_chars(
        &crate::http_tests::display_var_value(name, value),
        CHECK_TEXT_MAX,
    )
}

/// Tab respons "Checks": hasil checks dan variabel yang disimpan dari
/// script request untuk respons terakhir.
fn render_response_checks(ui: &mut egui::Ui, state: &HttpClientState) {
    use crate::window_egui::http_rules_ui as rules;
    use crate::window_egui::style::{self, Tone, tokens};
    use egui_icons::icons as ic;

    let Some(outcome) = state.last_script.as_ref() else {
        ui.add_space(tokens::SPACE_2XL);
        style::empty_state(
            ui,
            ic::ICON_RULE.codepoint,
            "No checks",
            "Add checks in the Scripts tab to verify each response.",
        );
        return;
    };
    let (passed, failed) = rules::results_summary(outcome);
    let ctx = ui.ctx().clone();
    egui::ScrollArea::vertical()
        .id_salt("http_response_checks")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let (tone, text) = if failed == 0 {
                (Tone::Success, format!("{passed} passed"))
            } else {
                (Tone::Danger, format!("{failed} failed, {passed} passed"))
            };
            ui.label(
                egui::RichText::new(text)
                    .size(tokens::TEXT_TITLE)
                    .strong()
                    .color(style::tone_color(&ctx, tone)),
            );
            ui.add_space(tokens::SPACE_SM);
            for r in &outcome.assertions {
                ui.horizontal(|ui| {
                    let (glyph, tone) = if r.passed {
                        (ic::ICON_CHECK_CIRCLE.codepoint, Tone::Success)
                    } else {
                        (ic::ICON_ERROR.codepoint, Tone::Danger)
                    };
                    ui.label(
                        egui::RichText::new(glyph)
                            .size(tokens::TEXT_BODY)
                            .color(style::tone_color(&ctx, tone)),
                    );
                    let (text, actual) = check_row_texts(r);
                    ui.label(
                        egui::RichText::new(text)
                            .family(egui::FontFamily::Monospace)
                            .size(tokens::TEXT_SMALL),
                    );
                    ui.label(
                        egui::RichText::new(format!("actual: {actual}"))
                            .size(tokens::TEXT_SMALL)
                            .color(style::tone_color(&ctx, Tone::Muted)),
                    );
                });
            }
            if outcome.assertions.is_empty() {
                ui.label(
                    egui::RichText::new("Add checks in the Scripts tab to verify each response.")
                        .size(tokens::TEXT_SMALL)
                        .color(style::tone_color(&ctx, Tone::Muted)),
                );
            }
            if !outcome.set.is_empty() {
                ui.add_space(tokens::SPACE_LG);
                style::section_header(
                    ui,
                    ic::ICON_DATA_OBJECT.codepoint,
                    "Saved variables",
                    Some("Session variables for this collection, kept until the app closes."),
                );
                egui::Grid::new("http_checks_saved_vars")
                    .num_columns(2)
                    .spacing([tokens::SPACE_MD, tokens::SPACE_XS])
                    .show(ui, |ui| {
                        for (name, value) in &outcome.set {
                            ui.label(
                                egui::RichText::new(format!("{{{{{name}}}}}"))
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_SMALL),
                            );
                            ui.label(
                                egui::RichText::new(saved_var_text(name, value))
                                    .size(tokens::TEXT_SMALL),
                            );
                            ui.end_row();
                        }
                    });
            }
        });
}

/// Tab "Cookies": cookie dari header `Set-Cookie` respons ini. Nilai
/// tersamar sampai pengguna membukanya.
fn render_response_cookies(ui: &mut egui::Ui, state: &mut HttpClientState) {
    use crate::window_egui::style::{self, tokens};
    let rows = crate::http_cookies::response_cookies(&state.response_headers);
    if rows.is_empty() {
        ui.add_space(tokens::SPACE_2XL);
        style::empty_state(
            ui,
            egui_icons::icons::ICON_COOKIE.codepoint,
            "No cookies in this response",
            "The server sent no Set-Cookie header.",
        );
    } else {
        ui.horizontal(|ui| {
            if style::icon_toggle(
                ui,
                egui_icons::icons::ICON_VISIBILITY.codepoint,
                "Show cookie values",
                state.cookies_revealed,
            )
            .clicked()
            {
                state.cookies_revealed = !state.cookies_revealed;
            }
        });
        egui::ScrollArea::both()
            .id_salt("http_response_cookies_scroll")
            .max_height((ui.available_height() - 40.0).max(80.0))
            .show(ui, |ui| {
                egui::Grid::new("http_response_cookies_grid")
                    .num_columns(7)
                    .striped(true)
                    .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                    .show(ui, |ui| {
                        for title in [
                            "Name", "Value", "Domain", "Path", "Expires", "Secure", "HttpOnly",
                        ] {
                            ui.label(egui::RichText::new(title).size(tokens::TEXT_SMALL).strong());
                        }
                        ui.end_row();
                        let yes_no = |b: bool| if b { "Yes" } else { "No" };
                        for r in &rows {
                            ui.label(
                                egui::RichText::new(&r.name).family(egui::FontFamily::Monospace),
                            );
                            let value = if state.cookies_revealed {
                                r.value.clone()
                            } else {
                                crate::http_cookies::masked_value(&r.value).to_string()
                            };
                            ui.label(
                                egui::RichText::new(value).family(egui::FontFamily::Monospace),
                            );
                            ui.label(if r.domain.is_empty() {
                                "(this host)"
                            } else {
                                &r.domain
                            });
                            ui.label(if r.path.is_empty() { "/" } else { &r.path });
                            ui.label(r.expires.as_deref().unwrap_or("Session"));
                            ui.label(yes_no(r.secure));
                            ui.label(yes_no(r.http_only));
                            ui.end_row();
                        }
                    });
            });
    }
    ui.add_space(tokens::SPACE_SM);
    if ui
        .button(format!(
            "{} Open Cookie Jar",
            egui_icons::icons::ICON_COOKIE.codepoint
        ))
        .clicked()
    {
        state.open_cookie_jar = true;
    }
}

/// Tab "AI" di panel response: tombol Explain, status, dan jawaban Markdown.
fn render_ai_explanation(ui: &mut egui::Ui, state: &mut HttpClientState, ai: &AiBackend) {
    use crate::http_ai::HttpAiTask;
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    let muted = style::nav_text_muted(&ctx);

    let backend = match ai {
        Ok(b) => b,
        Err(msg) => {
            ui.add_space(24.0);
            crate::window_egui::style::empty_state(
                ui,
                egui_icons::icons::ICON_AUTO_AWESOME.codepoint,
                "AI is not configured",
                msg,
            );
            return;
        }
    };
    let label = ai_backend_label(backend);
    if !render_ai_consent(ui, label) {
        return;
    }

    let explaining = state
        .ai
        .pending
        .as_ref()
        .is_some_and(|(t, _)| *t == HttpAiTask::ExplainResponse);
    let busy = state.ai.is_busy();

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("Explained by {label}"))
                .size(11.5)
                .color(muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if state.ai.explanation.is_some() {
                "Explain again"
            } else {
                "Explain this response"
            };
            if ui
                .add_enabled(
                    !busy,
                    style::btn_secondary(format!(
                        "{}  {text}",
                        egui_icons::icons::ICON_AUTO_AWESOME.codepoint
                    )),
                )
                .clicked()
            {
                start_ai_task(state, HttpAiTask::ExplainResponse, backend);
            }
        });
    });
    ui.add_space(8.0);

    if explaining {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| {
            ui.add(egui::Spinner::new().size(20.0));
            ui.add_space(8.0);
            ui.label(egui::RichText::new(format!("Asking {label}…")).color(muted));
        });
        return;
    }
    if let Some(err) = &state.ai.error {
        style::ai_notice_frame(style::theme_danger(&ctx)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(egui::RichText::new(err).size(12.0));
        });
        return;
    }
    match &state.ai.explanation {
        Some(text) => {
            egui::ScrollArea::vertical()
                .id_salt("http_ai_explanation_scroll")
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    let mut cache = egui_commonmark::CommonMarkCache::default();
                    egui_commonmark::CommonMarkViewer::new().show(ui, &mut cache, text);
                });
        }
        None => {
            ui.add_space(24.0);
            crate::window_egui::style::empty_state(
                ui,
                egui_icons::icons::ICON_AUTO_AWESOME.codepoint,
                "Get a plain-English explanation",
                "What the status means, what the body contains, and how to fix errors.",
            );
        }
    }
}

// ─── Riwayat respons, pohon JSON ─────────────────────────────────────────────

/// Satu baris daftar riwayat.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HistoryRow {
    pub when: String,
    pub status: String,
    pub tone: crate::window_egui::style::Tone,
    pub time: String,
    pub size: String,
}

/// Waktu relatif: "just now", "5 min ago", "today 14:03", "yesterday 14:03",
/// atau tanggal lengkap (zona waktu lokal).
pub(crate) fn relative_when(at_ms: i64, now_ms: i64) -> String {
    use chrono::{Local, TimeZone};
    let age = now_ms.saturating_sub(at_ms);
    if age < 60_000 {
        return "just now".to_string();
    }
    if age < 60 * 60_000 {
        return format!("{} min ago", age / 60_000);
    }
    let (Some(at), Some(now)) = (
        Local.timestamp_millis_opt(at_ms).single(),
        Local.timestamp_millis_opt(now_ms).single(),
    ) else {
        return String::new();
    };
    let days = (now.date_naive() - at.date_naive()).num_days();
    let hm = at.format("%H:%M");
    match days {
        0 => format!("today {hm}"),
        1 => format!("yesterday {hm}"),
        _ => at.format("%Y-%m-%d %H:%M").to_string(),
    }
}

/// Baris tampilan untuk daftar riwayat.
pub(crate) fn history_rows<E: std::borrow::Borrow<crate::http_history::HistoryEntry>>(
    entries: &[E],
    now_ms: i64,
) -> Vec<HistoryRow> {
    use crate::window_egui::style::Tone;
    entries
        .iter()
        .map(|e| {
            let e: &crate::http_history::HistoryEntry = e.borrow();
            let (status, tone) = match (&e.error, e.status) {
                (Some(_), _) => ("Error".to_string(), Tone::Danger),
                (None, s) if s >= 500 => (s.to_string(), Tone::Danger),
                (None, s) if s >= 300 => (s.to_string(), Tone::Warning),
                (None, s) if s >= 200 => (s.to_string(), Tone::Success),
                (None, s) => (s.to_string(), Tone::Muted),
            };
            HistoryRow {
                when: relative_when(e.at_ms, now_ms),
                status,
                tone,
                time: crate::http_client_widgets::format_duration(e.time_ms),
                size: crate::http_client_widgets::format_bytes(e.size_bytes),
            }
        })
        .collect()
}

/// Banner di atas Body/Headers/Raw saat entri riwayat yang ditampilkan.
fn render_history_banner(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    entry: &crate::http_history::HistoryEntry,
) {
    use crate::window_egui::style::{self, Tone, tokens};
    let ctx = ui.ctx().clone();
    let when = relative_when(entry.at_ms, chrono::Utc::now().timestamp_millis());
    style::ai_notice_frame(style::tone_color(&ctx, Tone::Info)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{}  Showing a response from {when}",
                    egui_icons::icons::ICON_HISTORY.codepoint
                ))
                .size(tokens::TEXT_SMALL),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Back to Latest").clicked() {
                    state.viewing_history = None;
                }
            });
        });
        if let Some(err) = &entry.error {
            ui.label(
                egui::RichText::new(format!("Request failed: {err}"))
                    .size(tokens::TEXT_SMALL)
                    .color(style::tone_color(&ctx, Tone::Danger)),
            );
        }
        if entry.body_truncated {
            ui.label(
                egui::RichText::new("Body truncated at 1 MB in history")
                    .size(tokens::TEXT_SMALL)
                    .color(style::tone_color(&ctx, Tone::Warning)),
            );
        }
    });
    ui.add_space(tokens::SPACE_SM);
}

/// Entri riwayat yang sedang dilihat (index tidak valid → kembali ke terbaru).
fn viewed_history_entry(
    state: &mut HttpClientState,
) -> Option<Arc<crate::http_history::HistoryEntry>> {
    let entry = state
        .viewing_history
        .and_then(|i| state.history.as_ref()?.get(i).cloned());
    if entry.is_none() {
        state.viewing_history = None;
    }
    entry
}

/// Status, waktu, ukuran, dan catatan potong yang ditampilkan di baris meta:
/// dari entri riwayat yang dilihat, atau dari respons terbaru.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShownMeta {
    pub status: u16,
    pub status_label: String,
    pub status_text: String,
    pub time_ms: Option<u128>,
    pub size: Option<usize>,
    /// (label pill, teks hover) bila body dipotong.
    pub truncated: Option<(&'static str, &'static str)>,
}

pub(crate) fn shown_meta(
    state: &HttpClientState,
    entry: Option<&crate::http_history::HistoryEntry>,
) -> ShownMeta {
    match entry {
        Some(e) => ShownMeta {
            status: e.status,
            status_label: if e.error.is_some() {
                "Error".to_string()
            } else {
                e.status.to_string()
            },
            status_text: String::new(),
            time_ms: Some(e.time_ms),
            size: Some(e.size_bytes),
            truncated: e.body_truncated.then_some((
                "Truncated at 1 MB",
                "History keeps the first 1 MB of each response body",
            )),
        },
        None => {
            let status = state.response_status.unwrap_or(0);
            ShownMeta {
                status,
                status_label: status.to_string(),
                status_text: state.response_status_text.clone(),
                time_ms: state.response_time_ms,
                size: state.response_size_bytes,
                truncated: state.response_truncated.then_some((
                    "Truncated at 50 MB",
                    "The server sent more data; only the first 50 MB was read",
                )),
            }
        }
    }
}

/// Tab History tersedia di panel walau belum ada respons atau kiriman
/// terakhir gagal (bukan untuk tab langkah suite).
pub(crate) fn offers_history(state: &HttpClientState) -> bool {
    state.test_step.is_none()
}

/// Panel tanpa respons yang bisa ditampilkan (error atau belum kirim): tab
/// "Response | History" supaya riwayat tetap bisa dibuka.
fn render_no_response(ui: &mut egui::Ui, state: &mut HttpClientState, ai: &AiBackend) {
    if offers_history(state) {
        use crate::http_client_widgets::{self as w, TabItem};
        let items = [
            TabItem {
                label: "Response",
                badge: None,
                dot: state.response_error.is_some(),
            },
            TabItem {
                label: "History",
                badge: state.history.as_ref().map(|h| h.len()),
                dot: false,
            },
        ];
        let active = usize::from(state.response_tab == HttpResponseTab::History);
        if let Some(i) = w::render_tab_strip(ui, "http_response_tabs_empty", &items, active, |_| {})
        {
            state.response_tab = if i == 1 {
                HttpResponseTab::History
            } else {
                HttpResponseTab::Body
            };
        }
        ui.add_space(8.0);
        if state.response_tab == HttpResponseTab::History {
            render_response_history(ui, state);
            return;
        }
    }
    if let Some(err) = state.response_error.clone() {
        render_response_error(ui, state, &err, ai);
    } else {
        render_response_empty(ui);
    }
}

/// Pilihan tampilan body: Text | Tree (JSON) | Preview (gambar/SVG/HTML).
fn render_body_view_switch(ui: &mut egui::Ui, state: &mut HttpClientState) {
    use crate::window_egui::style::tokens;
    let has_tree = state.response_json.is_some();
    let has_preview = state.preview.kind != crate::http_preview::PreviewKind::None;
    if !has_tree && !has_preview {
        state.response_view = ResponseView::Text;
        return;
    }
    let mut views = vec![(ResponseView::Text, "Text")];
    if has_tree {
        views.push((ResponseView::Tree, "Tree"));
    }
    if has_preview {
        views.push((ResponseView::Preview, "Preview"));
    }
    let labels: Vec<&str> = views.iter().map(|(_, l)| *l).collect();
    let selected = views
        .iter()
        .position(|(v, _)| *v == state.response_view)
        .unwrap_or(0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_SM;
        if let Some(i) = crate::window_egui::preferences::segmented(ui, &labels, selected) {
            state.response_view = views[i].0;
        }
        if state.response_view == ResponseView::Tree && has_tree {
            if crate::window_egui::style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_UNFOLD_MORE.codepoint,
                "Expand All",
            )
            .clicked()
                && let Some(v) = &state.response_json
            {
                // Dibatasi anggaran baris per frame di widget pohon.
                state.json_tree.expanded = crate::data_table::json_tree::expandable_paths(v);
            }
            if crate::window_egui::style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_UNFOLD_LESS.codepoint,
                "Collapse All",
            )
            .clicked()
            {
                state.json_tree.expanded.clear();
            }
            crate::window_egui::style::render_search_field(
                ui,
                &mut state.json_tree.search,
                "Search keys / values",
                180.0,
            );
        }
    });
    ui.add_space(tokens::SPACE_SM);
}

/// Body JSON sebagai pohon yang bisa dilipat.
fn render_response_tree(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    let Some(value) = state.response_json.clone() else {
        return;
    };
    if let Some(text) = crate::data_table::json_tree::render_json_tree(
        ui,
        "http_response_json_tree",
        &value,
        &mut state.json_tree,
    ) {
        ui.ctx().copy_text(text);
        toasts.success("Copied");
    }
}

/// Dialog konfirmasi "Clear History" (dari daftar atau dari status error).
fn render_history_clear_confirm(ctx: &egui::Context, state: &mut HttpClientState) {
    use crate::models::structs::HistoryAction;
    use crate::window_egui::style;
    if state.history_clear_confirm {
        match style::confirm_dialog_with(
            ctx,
            "http_history_clear",
            &style::ConfirmSpec {
                title: "Clear response history for this request?",
                body: "All saved responses of this request are deleted.",
                action_label: "Clear History",
                tone: style::ConfirmTone::Destructive,
                irreversible: true,
            },
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Confirmed => {
                state.history_clear_confirm = false;
                state.history_action = Some(HistoryAction::Clear);
            }
            style::ConfirmChoice::Cancelled => state.history_clear_confirm = false,
        }
    }
}

/// Tab History: daftar respons terakhir, centang untuk dibandingkan.
fn render_response_history(ui: &mut egui::Ui, state: &mut HttpClientState) {
    use crate::http_history::HistoryEntry;
    use crate::models::structs::HistoryAction;
    use crate::window_egui::style::{self, Tone, tokens};
    let ctx = ui.ctx().clone();
    render_history_clear_confirm(&ctx, state);
    if state.test_step.is_some() {
        ui.add_space(tokens::SPACE_XL);
        style::empty_state(
            ui,
            egui_icons::icons::ICON_HISTORY.codepoint,
            "Response history",
            "Step tabs do not record history.",
        );
        return;
    }
    if let Some(err) = state.history_error.clone() {
        // Berkas riwayat rusak: jangan buntu, tawarkan hapus atau pindahkan.
        ui.add_space(tokens::SPACE_MD);
        style::ai_notice_frame(style::tone_color(&ctx, Tone::Danger)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("The response history of this request cannot be read.")
                    .strong(),
            );
            ui.label(egui::RichText::new(&err).size(tokens::TEXT_SMALL));
            ui.label(
                egui::RichText::new("New responses are not recorded until this is resolved.")
                    .size(tokens::TEXT_SMALL),
            );
            ui.horizontal(|ui| {
                if ui
                    .button(format!(
                        "{}  Clear History",
                        egui_icons::icons::ICON_DELETE_SWEEP.codepoint
                    ))
                    .clicked()
                {
                    state.history_clear_confirm = true;
                }
                if ui
                    .button("Move Aside")
                    .on_hover_text("Rename the file to .corrupt and start a new history")
                    .clicked()
                {
                    state.history_action = Some(HistoryAction::MoveAside);
                }
            });
        });
        return;
    }
    let Some(entries) = state.history.clone() else {
        ui.add_space(tokens::SPACE_XL);
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Loading history…");
        });
        return;
    };
    if entries.is_empty() {
        ui.add_space(tokens::SPACE_XL);
        let subtitle = if state.saved_request_id.is_some() {
            "No responses yet."
        } else {
            "Responses of unsaved requests are kept until the tab closes."
        };
        style::empty_state(
            ui,
            egui_icons::icons::ICON_HISTORY.codepoint,
            "Response history",
            subtitle,
        );
        return;
    }
    // Centang yang tidak lagi ada di daftar dibuang.
    state
        .history_checked
        .retain(|at| entries.iter().any(|e| e.at_ms == *at));
    let checked: Vec<&Arc<HistoryEntry>> = entries
        .iter()
        .filter(|e| state.history_checked.contains(&e.at_ms))
        .collect();

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_SM;
        let compare_label = format!("{}  Compare", egui_icons::icons::ICON_DIFFERENCE.codepoint);
        let latest_label = format!(
            "{}  Compare with Latest",
            egui_icons::icons::ICON_DIFFERENCE.codepoint
        );
        if checked.len() == 2 {
            if ui
                .button(compare_label)
                .on_hover_text("Compare the two checked responses")
                .clicked()
            {
                // Daftar terbaru di depan: entri kedua yang lebih lama.
                state.history_action = Some(HistoryAction::Compare(
                    checked[1].clone(),
                    checked[0].clone(),
                ));
            }
        } else if checked.len() == 1 {
            // Membandingkan entri terbaru dengan dirinya sendiri tidak berguna.
            let is_latest = Arc::ptr_eq(checked[0], &entries[0]);
            if ui
                .add_enabled(!is_latest, egui::Button::new(latest_label))
                .on_hover_text("Compare the checked response with the latest one")
                .on_disabled_hover_text("This is the latest response")
                .clicked()
            {
                state.history_action = Some(HistoryAction::Compare(
                    checked[0].clone(),
                    entries[0].clone(),
                ));
            }
        } else {
            ui.label(
                egui::RichText::new("Check one or two responses to compare")
                    .size(tokens::TEXT_SMALL)
                    .color(style::theme_muted_text(&ctx)),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button(format!(
                    "{}  Clear History",
                    egui_icons::icons::ICON_DELETE_SWEEP.codepoint
                ))
                .clicked()
            {
                state.history_clear_confirm = true;
            }
        });
    });
    ui.add_space(tokens::SPACE_SM);

    let rows = history_rows(&entries, chrono::Utc::now().timestamp_millis());
    egui::ScrollArea::vertical()
        .id_salt("http_response_history_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            egui::Grid::new("http_response_history_grid")
                .num_columns(5)
                .spacing([tokens::SPACE_MD, tokens::SPACE_SM])
                .striped(true)
                .show(ui, |ui| {
                    for (i, (entry, row)) in entries.iter().zip(rows.iter()).enumerate() {
                        let mut on = state.history_checked.contains(&entry.at_ms);
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                state.history_checked.push(entry.at_ms);
                                // Paling banyak dua yang dicentang.
                                if state.history_checked.len() > 2 {
                                    state.history_checked.remove(0);
                                }
                            } else {
                                state.history_checked.retain(|a| *a != entry.at_ms);
                            }
                        }
                        let viewing = state.viewing_history == Some(i);
                        if ui
                            .selectable_label(viewing, &row.when)
                            .on_hover_text("Show this response in Body, Headers and Raw")
                            .clicked()
                        {
                            state.viewing_history = Some(i);
                            state.response_tab = HttpResponseTab::Body;
                        }
                        style::pill(ui, None, &row.status, style::tone_color(&ctx, row.tone));
                        ui.label(egui::RichText::new(&row.time).size(tokens::TEXT_SMALL));
                        ui.label(egui::RichText::new(&row.size).size(tokens::TEXT_SMALL));
                        ui.end_row();
                    }
                });
        });
}

/// Response lengkap dalam format mirip wire: status line, header, baris
/// kosong, lalu body.
fn raw_response_text(state: &HttpClientState) -> String {
    raw_text(
        state.response_status.unwrap_or(0),
        &state.response_status_text,
        &state.response_headers,
        &state.response_body,
    )
}

fn raw_text(status: u16, status_text: &str, headers: &[(String, String)], body: &str) -> String {
    let mut out = format!("HTTP {} {}\n", status, status_text);
    for (k, v) in headers {
        out.push_str(k);
        out.push_str(": ");
        out.push_str(v);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(body);
    out
}

fn render_response_headers(
    ui: &mut egui::Ui,
    headers: &[(String, String)],
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    if headers.is_empty() {
        ui.add_space(24.0);
        crate::window_egui::style::empty_state(
            ui,
            egui_icons::icons::ICON_LIST.codepoint,
            "No headers received",
            "",
        );
        return;
    }
    let key_color = style::theme_info(&ctx);
    egui::ScrollArea::both()
        .id_salt("http_response_headers_scroll")
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            egui::Grid::new("resp_headers_grid")
                .num_columns(2)
                .spacing([18.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    for (k, v) in headers {
                        ui.label(
                            egui::RichText::new(k)
                                .family(egui::FontFamily::Monospace)
                                .color(key_color),
                        );
                        let resp = ui
                            .add(
                                egui::Label::new(
                                    egui::RichText::new(v).family(egui::FontFamily::Monospace),
                                )
                                .sense(egui::Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text("Click to copy");
                        if resp.clicked() {
                            ui.ctx().copy_text(format!("{k}: {v}"));
                            toasts.success(format!("Copied header {k}"));
                        }
                        ui.end_row();
                    }
                });
        });
}

fn render_response_loading(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    ui.add_space(72.0);
    ui.vertical_centered(|ui| {
        ui.add(egui::Spinner::new().size(24.0));
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("Sending request…")
                .size(14.0)
                .strong()
                .color(style::nav_text_strong(&ctx)),
        );
        if let Some(started) = state.request_started {
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(crate::http_client_widgets::format_duration(
                    started.elapsed().as_millis(),
                ))
                .family(egui::FontFamily::Monospace)
                .color(style::nav_text_muted(&ctx)),
            );
        }
        ui.add_space(14.0);
        if ui
            .add(style::btn_secondary(format!(
                "{}  Cancel",
                egui_icons::icons::ICON_STOP.codepoint
            )))
            .clicked()
        {
            cancel_request(state, toasts);
        }
    });
}

fn render_response_error(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    err: &str,
    ai: &AiBackend,
) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    let danger = style::theme_danger(&ctx);
    ui.add_space(4.0);
    style::theme_alert_frame(&ctx, true).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(egui_icons::icons::ICON_ERROR.codepoint)
                    .size(18.0)
                    .color(danger),
            );
            ui.label(
                egui::RichText::new("Request failed")
                    .size(14.0)
                    .strong()
                    .color(danger),
            );
            if let Some(ms) = state.response_time_ms {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(crate::http_client_widgets::format_duration(ms))
                            .size(11.5)
                            .color(style::nav_text_muted(&ctx)),
                    );
                });
            }
        });
        ui.add_space(6.0);
        ui.add(
            egui::Label::new(egui::RichText::new(err).family(egui::FontFamily::Monospace)).wrap(),
        );
        if let Some(hint) = crate::http_client_widgets::error_hint(err) {
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(format!(
                    "{}  {}",
                    egui_icons::icons::ICON_LIGHTBULB.codepoint,
                    hint
                ))
                .size(12.0)
                .color(style::nav_text_strong(&ctx)),
            );
        }
    });

    // Error jaringan juga bisa dijelaskan AI (tanpa tab, langsung di bawah).
    if ai.is_ok() {
        ui.add_space(12.0);
        render_ai_explanation(ui, state, ai);
    }
}

fn render_response_empty(ui: &mut egui::Ui) {
    use crate::window_egui::style;
    let ctx = ui.ctx().clone();
    ui.add_space((ui.available_height() * 0.22).clamp(24.0, 140.0));
    crate::window_egui::style::empty_state(
        ui,
        egui_icons::icons::ICON_SEND.codepoint,
        "Send a request to see the response",
        "Status, timing, headers and the body will show up here.",
    );
    ui.add_space(18.0);

    let send_keys = if cfg!(target_os = "macos") {
        "⌘ ↵"
    } else {
        "Ctrl ↵"
    };
    let save_keys = if cfg!(target_os = "macos") {
        "⌘ S"
    } else {
        "Ctrl S"
    };
    let rows: [(&str, Option<&str>); 3] = [
        ("Send request", Some(send_keys)),
        ("Save request", Some(save_keys)),
        ("Import cURL: paste it into the URL bar", None),
    ];
    let block_w = 280.0_f32.min(ui.available_width());
    ui.horizontal(|ui| {
        ui.add_space(((ui.available_width() - block_w) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_width(block_w);
            for (label, keys) in rows {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(label)
                            .size(12.0)
                            .color(style::nav_text_muted(&ctx)),
                    );
                    if let Some(keys) = keys {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            style::render_shortcut_badge(ui, keys);
                        });
                    }
                });
                ui.add_space(2.0);
            }
        });
    });
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn save_response_to_file(
    state: &HttpClientState,
    syntax: crate::http_client_widgets::Syntax,
    toasts: &mut crate::window_egui::notifications::ToastManager,
    history_body: Option<&str>,
) {
    use crate::http_client_widgets::Syntax;
    let (name, ext) = match syntax {
        _ if history_body.is_none() && state.response_bytes.is_some() => ("response.bin", "bin"),
        Syntax::Json => ("response.json", "json"),
        Syntax::Xml => ("response.xml", "xml"),
        _ => ("response.txt", "txt"),
    };
    let Some(path) = crate::rfd::FileDialog::new()
        .set_file_name(name)
        .add_filter(ext.to_uppercase(), &[ext])
        .save_file()
    else {
        return;
    };
    // Body biner disimpan dari byte mentah, bukan cuplikan teksnya.
    let data: &[u8] = match (history_body, &state.response_bytes) {
        (Some(body), _) => body.as_bytes(),
        (None, Some(bytes)) => bytes.as_slice(),
        (None, None) => state.response_body.as_bytes(),
    };
    match std::fs::write(&path, data) {
        Ok(()) => toasts.success(format!("Saved to {}", path.display())),
        Err(e) => {
            log::error!(
                "[HTTP] failed to save response to {}: {}",
                path.display(),
                e
            );
            toasts.error(format!("Could not save response: {e}"));
        }
    }
}

// ─── HTTP execution ──────────────────────────────────────────────────────────

/// Kirim di thread latar lewat klien dari pengaturan aktif dan jar cookie
/// koleksi tab ini. Bila "Keep cookies" aktif, jar dimuat dari secret store
/// sebelum kirim pertama dan disimpan lagi sesudahnya (di thread yang sama).
fn execute_request(state: &mut HttpClientState, net: &crate::http_send::HttpNet) {
    state.is_loading = true;
    state.response_status = None;
    state.response_status_text.clear();
    state.response_body.clear();
    state.response_headers.clear();
    state.response_time_ms = None;
    state.response_size_bytes = None;
    state.response_error = None;
    state.request_started = Some(std::time::Instant::now());
    state.last_script = None;
    state.response_json = None;
    state.preview = Default::default();
    state.viewing_history = None;

    // Script "Before send" (bukan untuk tab langkah suite: editor langkah
    // yang memegang extract dan assertion di sana).
    if state.test_step.is_none() {
        let before = crate::http_script::run_before(&state.script, &state.env_vars);
        state.env_vars.extend(before.iter().cloned());
        state.pending_vars.extend(before);
    }

    let (tx, rx) = mpsc::channel::<HttpClientResponse>();
    state.response_receiver = Some(Arc::new(Mutex::new(rx)));

    let env_host = state.resolved_env.as_ref().map(|r| r.env.host.as_str());
    let spec = crate::http_send::RequestSpec::from_state(state)
        .with_vars(&state.env_vars)
        .with_env_host(env_host);
    let (jar_key, ctx) = net.context_for(state.saved_workspace_id.as_deref());
    let jars = net.jars.clone();
    let method = state.method.label().to_string();
    let url = state.url.clone();
    let record = state.test_step.is_none();
    std::thread::spawn(move || {
        let keep = ctx.settings.keep_cookies;
        if keep && let Err(e) = crate::http_cookies::load_stored(&jars, &jar_key) {
            crate::persist_notice::report("http_cookies", crate::persist_notice::Level::Warning, e);
        }
        let mut resp = crate::http_send::send_blocking_with(&ctx, spec);
        prepare_response(&mut resp, &method, &url, record);
        if keep && let Some(jar) = &ctx.jar {
            crate::http_cookies::persist_or_report(&jar_key, jar);
        }
        let _ = tx.send(resp);
    });
}

/// Durasi satu bagian rincian waktu; di bawah 1 ms tetap tampil pecahan.
fn format_timing_part(d: std::time::Duration) -> String {
    if d < std::time::Duration::from_millis(1) {
        format!("{:.2} ms", d.as_secs_f64() * 1000.0)
    } else {
        crate::http_client_widgets::format_duration(d.as_millis())
    }
}

/// Isi tooltip pill waktu: empat baris dengan batang proporsional.
fn render_timing_breakdown(ui: &mut egui::Ui, timing: &crate::http_timing::RequestTiming) {
    use crate::window_egui::style::{self, Tone, tokens};
    let ctx = ui.ctx().clone();
    let bar_color = style::tone_color(&ctx, Tone::Info);
    let muted = style::tone_color(&ctx, Tone::Muted);
    let rows = [
        ("DNS lookup", timing.dns),
        ("Connect + TLS", timing.connect_tls),
        ("Waiting (TTFB)", Some(timing.wait)),
        ("Download", Some(timing.download)),
    ];
    let total = timing.total.as_secs_f32().max(f32::EPSILON);
    let bar_width = 120.0;
    egui::Grid::new("http_timing_breakdown")
        .num_columns(3)
        .spacing([tokens::SPACE_MD, tokens::SPACE_XS])
        .show(ui, |ui| {
            for (label, part) in rows {
                ui.label(egui::RichText::new(label).size(tokens::TEXT_SMALL));
                let (rect, _) = ui.allocate_exact_size(
                    egui::vec2(bar_width, tokens::TEXT_SMALL),
                    egui::Sense::hover(),
                );
                if let Some(d) = part {
                    let frac = (d.as_secs_f32() / total).clamp(0.0, 1.0);
                    let mut bar = rect;
                    bar.set_width((bar_width * frac).max(1.0));
                    ui.painter().rect_filled(bar, tokens::RADIUS_SM, bar_color);
                }
                let text = part.map(format_timing_part).unwrap_or_else(|| "-".into());
                ui.label(egui::RichText::new(text).size(tokens::TEXT_SMALL));
                ui.end_row();
            }
            ui.label(
                egui::RichText::new("Total")
                    .size(tokens::TEXT_SMALL)
                    .strong(),
            );
            ui.label("");
            ui.label(
                egui::RichText::new(format_timing_part(timing.total))
                    .size(tokens::TEXT_SMALL)
                    .strong(),
            );
            ui.end_row();
        });
    ui.add_space(tokens::SPACE_XS);
    ui.label(
        egui::RichText::new("Connect and TLS handshake are measured together")
            .size(tokens::TEXT_CAPTION)
            .color(muted),
    );
}

/// Parse body JSON untuk tampilan pohon (dipanggil di thread kirim). Body di
/// atas `MAX_TREE_BYTES`, bukan JSON, atau respons error → `None`.
fn parse_json_for_tree(resp: &HttpClientResponse) -> Option<Arc<serde_json::Value>> {
    if resp.error.is_some() || resp.body.len() > crate::data_table::json_tree::MAX_TREE_BYTES {
        return None;
    }
    let trimmed = resp.body.trim_start();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return None;
    }
    serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .map(Arc::new)
}

/// Pekerjaan berat setelah respons tiba, di thread kirim: parse JSON untuk
/// pohon dan bangun entri riwayat yang sudah disamarkan (`record` = bukan tab
/// langkah suite).
fn prepare_response(resp: &mut HttpClientResponse, method: &str, url: &str, record: bool) {
    resp.json = parse_json_for_tree(resp);
    if record {
        resp.history_entry = Some(Arc::new(crate::http_history::entry_from(
            method,
            url,
            resp,
            chrono::Utc::now().timestamp_millis(),
        )));
    }
}

fn apply_response(state: &mut HttpClientState, resp: HttpClientResponse) {
    // Token hasil refresh ditulis ke tab atau folder oleh http_oauth_jobs.
    if resp.oauth_update.is_some() {
        state.pending_oauth_update = resp.oauth_update.clone();
    }
    // Entri riwayat sudah dibangun dan disamarkan di thread kirim; tab
    // langkah suite tidak mencatat riwayat.
    if state.test_step.is_none() {
        state.history_pending = resp.history_entry.clone();
    }
    state.viewing_history = None;
    state.history_raw_cache = None;
    let search = std::mem::take(&mut state.json_tree.search);
    state.json_tree = crate::data_table::json_tree::JsonTreeState::root_open();
    state.json_tree.search = search;
    state.response_json = resp.json.clone();
    state.preview = crate::http_preview::PreviewState {
        kind: crate::http_preview::preview_kind(
            &resp.headers,
            resp.body_bytes.as_deref().map(|b| b.as_slice()),
            &resp.body,
        ),
        token: crate::http_preview::next_token(),
        ..Default::default()
    };
    if state.response_json.is_none()
        && state.response_view == crate::data_table::json_tree::ResponseView::Tree
    {
        state.response_view = crate::data_table::json_tree::ResponseView::Text;
    }
    if state.preview.kind == crate::http_preview::PreviewKind::None
        && state.response_view == crate::data_table::json_tree::ResponseView::Preview
    {
        state.response_view = crate::data_table::json_tree::ResponseView::Text;
    }
    state.is_loading = false;
    state.response_receiver = None;
    state.request_started = None;
    // Script dijalankan sebelum body dirapikan supaya `read_target` melihat
    // body asli. Respons error dan script kosong tidak menghasilkan apa pun.
    state.last_script = None;
    if state.test_step.is_none() && !state.script.is_empty() && resp.error.is_none() {
        let outcome = crate::http_script::run_after(&state.script, &resp, &state.env_vars);
        state.env_vars.extend(outcome.set.iter().cloned());
        state.pending_vars.extend(outcome.set.iter().cloned());
        state.last_script = Some(outcome);
    }
    if let Some(err) = resp.error {
        state.response_error = Some(err);
        state.response_status = None;
    } else {
        state.response_error = None;
        state.response_status = Some(resp.status);
        state.response_status_text = resp.status_text;
        state.response_body =
            maybe_beautify_json_response(&resp.headers, &resp.body).unwrap_or(resp.body);
        state.response_headers = resp.headers;
    }
    state.response_time_ms = Some(resp.time_ms);
    state.response_size_bytes = Some(resp.size_bytes);
    state.response_bytes = resp.body_bytes;
    state.response_truncated = resp.truncated;
    state.response_timing = resp.timing;
}

fn maybe_beautify_json_response(headers: &[(String, String)], body: &str) -> Option<String> {
    let content_type_is_json = headers.iter().any(|(k, v)| {
        k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().contains("json")
    });

    if content_type_is_json {
        return beautify_json(body);
    }

    // Fallback for servers that return JSON without a proper content-type header.
    let trimmed = body.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        return beautify_json(trimmed);
    }

    None
}

// ─── Beautify helpers ─────────────────────────────────────────────────────────

/// Pretty-print a JSON string. Returns `None` if parsing fails.
fn beautify_json(input: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(input.trim()).ok()?;
    serde_json::to_string_pretty(&value).ok()
}

/// Pretty-print an XML string with 2-space indentation.
fn beautify_xml(input: &str) -> String {
    // ── tokenise into tags and text nodes ──────────────────────────────
    let mut tokens: Vec<String> = Vec::new();
    let mut remaining = input.trim();

    while !remaining.is_empty() {
        if remaining.starts_with('<') {
            let end = xml_tag_end(remaining);
            tokens.push(remaining[..end].to_string());
            remaining = remaining[end..].trim_start();
        } else {
            let end = remaining.find('<').unwrap_or(remaining.len());
            let text = remaining[..end].trim();
            if !text.is_empty() {
                tokens.push(text.to_string());
            }
            remaining = &remaining[end..];
        }
    }

    // ── rebuild with indentation ───────────────────────────────────────
    let mut output = String::new();
    let mut depth: i32 = 0;
    const IND: &str = "  ";

    for (i, token) in tokens.iter().enumerate() {
        if token.starts_with('<') {
            let tag_upper = token.to_ascii_uppercase();
            let is_close = token.starts_with("</");
            let is_self_close = token.ends_with("/>")
                || token.starts_with("<?")
                || token.starts_with("<!--")
                || tag_upper.starts_with("<!D"); // DOCTYPE

            if is_close {
                depth = (depth - 1).max(0);
                // Keep closing tag on the same line when previous token was text
                let prev_is_text = i > 0 && !tokens[i - 1].starts_with('<');
                if prev_is_text {
                    output.push_str(token);
                } else {
                    if !output.is_empty() {
                        output.push('\n');
                    }
                    for _ in 0..depth {
                        output.push_str(IND);
                    }
                    output.push_str(token);
                }
            } else {
                // Opening / self-closing / PI / comment
                if !output.is_empty() {
                    output.push('\n');
                }
                for _ in 0..depth {
                    output.push_str(IND);
                }
                output.push_str(token);
                if !is_self_close {
                    depth += 1;
                }
            }
        } else {
            // Text content – always appended inline after its opening tag
            output.push_str(token);
        }
    }

    output.trim().to_string()
}

/// Find the byte-offset just past the closing `>` of one XML tag.
fn xml_tag_end(input: &str) -> usize {
    if input.starts_with("<!--") {
        return input.find("-->").map(|p| p + 3).unwrap_or(input.len());
    }
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 1;
    let mut in_quote = false;
    let mut quote_char = b'"';
    while i < len {
        if in_quote {
            if bytes[i] == quote_char {
                in_quote = false;
            }
        } else {
            match bytes[i] {
                b'"' | b'\'' => {
                    in_quote = true;
                    quote_char = bytes[i];
                }
                b'>' => return i + 1,
                _ => {}
            }
        }
        i += 1;
    }
    len
}

// ─── HTTP Body Syntax Highlighting ───────────────────────────────────────────

/// JSON syntax highlighter.
/// Colors: cyan = keys, green = string values, orange = numbers,
///         purple = true/false/null, gray = punctuation.
pub(crate) fn highlight_body_json(
    text: &str,
    dark: bool,
    font_id: egui::FontId,
) -> egui::text::LayoutJob {
    use egui::{Color32, TextFormat, text::LayoutJob};
    let mut job = LayoutJob::default();

    let key_col = Color32::from_rgb(130, 200, 255); // cyan   – keys
    let str_col = Color32::from_rgb(152, 195, 121); // green  – string values
    let num_col = Color32::from_rgb(209, 154, 102); // orange – numbers
    let kw_col = Color32::from_rgb(198, 120, 221); // purple – true/false/null
    let punct_col = Color32::from_rgb(171, 178, 191); // gray   – brackets/commas
    let norm_col = if dark {
        Color32::from_rgb(220, 220, 220)
    } else {
        Color32::from_rgb(30, 30, 30)
    };

    macro_rules! tf {
        ($c:expr) => {
            TextFormat {
                font_id: font_id.clone(),
                color: $c,
                ..Default::default()
            }
        };
    }

    let bs = text.as_bytes();
    let n = bs.len();
    let mut i = 0;

    while i < n {
        match bs[i] {
            // ── double-quoted string ────────────────────────────────────
            b'"' => {
                let start = i;
                i += 1;
                while i < n {
                    if bs[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bs[i] == b'"' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                // look-ahead: if next non-ws char is ':', this is an object key
                let mut k = i;
                while k < n && bs[k].is_ascii_whitespace() {
                    k += 1;
                }
                let color = if k < n && bs[k] == b':' {
                    key_col
                } else {
                    str_col
                };
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(color));
                }
            }
            // ── positive number ─────────────────────────────────────────
            b'0'..=b'9' => {
                let start = i;
                while i < n
                    && (bs[i].is_ascii_digit() || bs[i] == b'.' || bs[i] == b'e' || bs[i] == b'E')
                {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(num_col));
                }
            }
            // ── negative number ─────────────────────────────────────────
            b'-' if i + 1 < n && bs[i + 1].is_ascii_digit() => {
                let start = i;
                i += 1;
                while i < n
                    && (bs[i].is_ascii_digit() || bs[i] == b'.' || bs[i] == b'e' || bs[i] == b'E')
                {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(num_col));
                }
            }
            // ── keyword (true / false / null) ───────────────────────────
            b'a'..=b'z' | b'A'..=b'Z' => {
                let start = i;
                while i < n && bs[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                let word = text.get(start..i).unwrap_or("");
                let col = if matches!(word, "true" | "false" | "null") {
                    kw_col
                } else {
                    norm_col
                };
                job.append(word, 0.0, tf!(col));
            }
            // ── structural punctuation ──────────────────────────────────
            b'{' | b'}' | b'[' | b']' | b':' | b',' => {
                if let Some(s) = text.get(i..i + 1) {
                    job.append(s, 0.0, tf!(punct_col));
                }
                i += 1;
            }
            // ── whitespace / other ──────────────────────────────────────
            _ => {
                let start = i;
                i += 1;
                while i < n && matches!(bs[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(norm_col));
                }
            }
        }
    }
    job
}

/// XML syntax highlighter.
/// Colors: blue = tag names, light-blue = attr names, green = attr values,
///         gray = punctuation, muted-green = comments, yellow = CDATA,
///         purple = processing instructions.
pub(crate) fn highlight_body_xml(
    text: &str,
    dark: bool,
    font_id: egui::FontId,
) -> egui::text::LayoutJob {
    use egui::{Color32, TextFormat, text::LayoutJob};
    let mut job = LayoutJob::default();

    let tag_col = Color32::from_rgb(86, 156, 214); // blue        – tag names
    let attr_key_col = Color32::from_rgb(146, 202, 245); // light blue  – attr names
    let attr_val_col = Color32::from_rgb(152, 195, 121); // green       – attr values
    let punct_col = Color32::from_rgb(171, 178, 191); // gray        – <, >, /, =
    let comment_col = Color32::from_rgb(106, 153, 85); // muted green – comments
    let cdata_col = Color32::from_rgb(220, 220, 170); // pale yellow – CDATA
    let pi_col = Color32::from_rgb(198, 120, 221); // purple      – <?...?>
    let norm_col = if dark {
        Color32::from_rgb(220, 220, 220)
    } else {
        Color32::from_rgb(30, 30, 30)
    };

    macro_rules! tf {
        ($c:expr) => {
            TextFormat {
                font_id: font_id.clone(),
                color: $c,
                ..Default::default()
            }
        };
    }

    let bs = text.as_bytes();
    let n = bs.len();
    let mut i = 0;

    while i < n {
        if bs[i] != b'<' {
            // ── text content ─────────────────────────────────────────────
            let start = i;
            while i < n && bs[i] != b'<' {
                i += 1;
            }
            if let Some(s) = text.get(start..i)
                && !s.is_empty()
            {
                job.append(s, 0.0, tf!(norm_col));
            }
            continue;
        }

        // ── comment ───────────────────────────────────────────────────
        if text[i..].starts_with("<!--") {
            let start = i;
            i += 4;
            while i < n {
                if text[i..].starts_with("-->") {
                    i += 3;
                    break;
                }
                i += 1;
            }
            if let Some(s) = text.get(start..i) {
                job.append(s, 0.0, tf!(comment_col));
            }
            continue;
        }

        // ── CDATA ────────────────────────────────────────────────────
        if text[i..].starts_with("<![CDATA[") {
            let start = i;
            i += 9;
            while i < n {
                if text[i..].starts_with("]]>") {
                    i += 3;
                    break;
                }
                i += 1;
            }
            if let Some(s) = text.get(start..i) {
                job.append(s, 0.0, tf!(cdata_col));
            }
            continue;
        }

        // ── regular tag ───────────────────────────────────────────────
        job.append("<", 0.0, tf!(punct_col));
        i += 1;

        let is_pi = i < n && bs[i] == b'?';
        let is_closing = i < n && bs[i] == b'/';
        if is_closing || is_pi {
            if let Some(s) = text.get(i..i + 1) {
                job.append(s, 0.0, tf!(punct_col));
            }
            i += 1;
        }

        // tag name
        let name_start = i;
        while i < n
            && !bs[i].is_ascii_whitespace()
            && bs[i] != b'>'
            && bs[i] != b'/'
            && bs[i] != b'?'
        {
            i += 1;
        }
        if let Some(name) = text.get(name_start..i)
            && !name.is_empty()
        {
            job.append(name, 0.0, tf!(if is_pi { pi_col } else { tag_col }));
        }

        // attributes
        while i < n && bs[i] != b'>' {
            if bs[i].is_ascii_whitespace() {
                let s = i;
                while i < n && bs[i].is_ascii_whitespace() {
                    i += 1;
                }
                if let Some(ws) = text.get(s..i) {
                    job.append(ws, 0.0, tf!(norm_col));
                }
            } else if bs[i] == b'/' || bs[i] == b'?' {
                if let Some(s) = text.get(i..i + 1) {
                    job.append(s, 0.0, tf!(punct_col));
                }
                i += 1;
            } else if bs[i] == b'=' {
                job.append("=", 0.0, tf!(punct_col));
                i += 1;
            } else if bs[i] == b'"' || bs[i] == b'\'' {
                let q = bs[i];
                let s = i;
                i += 1;
                while i < n && bs[i] != q {
                    i += 1;
                }
                if i < n {
                    i += 1;
                }
                if let Some(slice) = text.get(s..i) {
                    job.append(slice, 0.0, tf!(attr_val_col));
                }
            } else {
                let s = i;
                while i < n
                    && bs[i] != b'='
                    && bs[i] != b'>'
                    && !bs[i].is_ascii_whitespace()
                    && bs[i] != b'/'
                {
                    i += 1;
                }
                if let Some(name) = text.get(s..i)
                    && !name.is_empty()
                {
                    job.append(name, 0.0, tf!(attr_key_col));
                }
            }
        }

        if i < n && bs[i] == b'>' {
            job.append(">", 0.0, tf!(punct_col));
            i += 1;
        }
    }
    job
}

/// GraphQL syntax highlighter.
/// Colors: purple = keywords, green = strings, muted-green = comments,
///         orange = types (uppercase), cyan = fields, gray = punctuation.
pub(crate) fn highlight_body_graphql(
    text: &str,
    dark: bool,
    font_id: egui::FontId,
) -> egui::text::LayoutJob {
    use egui::{Color32, TextFormat, text::LayoutJob};
    let mut job = LayoutJob::default();

    let kw_col = Color32::from_rgb(198, 120, 221); // purple
    let str_col = Color32::from_rgb(152, 195, 121); // green
    let comment_col = Color32::from_rgb(106, 153, 85); // muted green
    let type_col = Color32::from_rgb(230, 180, 80); // orange  – TYPE names
    let field_col = Color32::from_rgb(130, 200, 255); // cyan    – field names
    let num_col = Color32::from_rgb(209, 154, 102); // orange  – numbers
    let punct_col = Color32::from_rgb(171, 178, 191); // gray
    let norm_col = if dark {
        Color32::from_rgb(220, 220, 220)
    } else {
        Color32::from_rgb(30, 30, 30)
    };

    macro_rules! tf {
        ($c:expr) => {
            TextFormat {
                font_id: font_id.clone(),
                color: $c,
                ..Default::default()
            }
        };
    }

    let bs = text.as_bytes();
    let n = bs.len();
    let mut i = 0;

    while i < n {
        match bs[i] {
            // ── line comment ────────────────────────────────────────────
            b'#' => {
                let start = i;
                while i < n && bs[i] != b'\n' {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(comment_col));
                }
            }
            // ── triple-quoted or regular string ─────────────────────────
            b'"' => {
                let start = i;
                if text[i..].starts_with("\"\"\"") {
                    i += 3;
                    while i < n {
                        if text[i..].starts_with("\"\"\"") {
                            i += 3;
                            break;
                        }
                        i += 1;
                    }
                } else {
                    i += 1;
                    while i < n {
                        if bs[i] == b'\\' {
                            i += 2;
                            continue;
                        }
                        if bs[i] == b'"' {
                            i += 1;
                            break;
                        }
                        i += 1;
                    }
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(str_col));
                }
            }
            // ── number ─────────────────────────────────────────────────
            b'0'..=b'9' => {
                let start = i;
                while i < n && (bs[i].is_ascii_digit() || bs[i] == b'.') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(num_col));
                }
            }
            b'-' if i + 1 < n && bs[i + 1].is_ascii_digit() => {
                let start = i;
                i += 1;
                while i < n && (bs[i].is_ascii_digit() || bs[i] == b'.') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(num_col));
                }
            }
            // ── identifier (keyword / type / field) ─────────────────────
            b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                let start = i;
                while i < n && (bs[i].is_ascii_alphanumeric() || bs[i] == b'_') {
                    i += 1;
                }
                let word = text.get(start..i).unwrap_or("");
                let col = if is_graphql_keyword(word) {
                    kw_col
                } else if word.starts_with(|c: char| c.is_ascii_uppercase()) {
                    type_col
                } else {
                    field_col
                };
                job.append(word, 0.0, tf!(col));
            }
            // ── punctuation ─────────────────────────────────────────────
            b'{' | b'}' | b'(' | b')' | b'[' | b']' | b':' | b',' | b'!' | b'@' | b'$' | b'.' => {
                if let Some(s) = text.get(i..i + 1) {
                    job.append(s, 0.0, tf!(punct_col));
                }
                i += 1;
            }
            // ── whitespace / other ──────────────────────────────────────
            _ => {
                let start = i;
                i += 1;
                while i < n && matches!(bs[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(norm_col));
                }
            }
        }
    }
    job
}

fn is_graphql_keyword(word: &str) -> bool {
    matches!(
        word,
        "query"
            | "mutation"
            | "subscription"
            | "fragment"
            | "on"
            | "type"
            | "interface"
            | "union"
            | "enum"
            | "input"
            | "extend"
            | "schema"
            | "scalar"
            | "directive"
            | "implements"
            | "true"
            | "false"
            | "null"
            | "if"
            | "include"
            | "skip"
            | "repeatable"
    )
}

// ─── "Copy as Code" preview syntax highlighting ──────────────────────────────

/// Generic multi-language syntax highlighter for the "Copy as Code" preview.
/// Not a full parser — same heuristic byte-scanning approach as the
/// JSON/XML/GraphQL body highlighters above, tuned per target language via a
/// small (comment-style, keyword-list) profile.
/// Colors: green = strings, muted-green = comments, orange = numbers,
///         purple = keywords / curl flags, yellow = Capitalized identifiers,
///         cyan = $variables (PHP), gray = punctuation.
pub(crate) fn highlight_code(
    text: &str,
    lang: &CodeLang,
    dark: bool,
    font_id: egui::FontId,
) -> egui::text::LayoutJob {
    use egui::{Color32, TextFormat, text::LayoutJob};
    let mut job = LayoutJob::default();

    let str_col = Color32::from_rgb(152, 195, 121); // green   – strings
    let comment_col = Color32::from_rgb(106, 153, 85); // muted green – comments
    let num_col = Color32::from_rgb(209, 154, 102); // orange  – numbers
    let kw_col = Color32::from_rgb(198, 120, 221); // purple  – keywords / curl flags
    let type_col = Color32::from_rgb(230, 180, 80); // yellow  – Capitalized identifiers
    let var_col = Color32::from_rgb(130, 200, 255); // cyan    – $variables (PHP)
    let punct_col = Color32::from_rgb(171, 178, 191); // gray    – punctuation
    let norm_col = if dark {
        Color32::from_rgb(220, 220, 220)
    } else {
        Color32::from_rgb(30, 30, 30)
    };

    macro_rules! tf {
        ($c:expr) => {
            TextFormat {
                font_id: font_id.clone(),
                color: $c,
                ..Default::default()
            }
        };
    }

    let (line_comment, block_comment, keywords): (Option<&str>, Option<(&str, &str)>, &[&str]) =
        match lang {
            CodeLang::Curl => (Some("#"), None, &[]),
            CodeLang::Python => (
                Some("#"),
                None,
                &[
                    "import", "as", "def", "return", "if", "else", "elif", "for", "while", "in",
                    "True", "False", "None", "and", "or", "not", "print",
                ],
            ),
            CodeLang::JavaScript | CodeLang::NodeJs => (
                Some("//"),
                Some(("/*", "*/")),
                &[
                    "const",
                    "let",
                    "var",
                    "function",
                    "return",
                    "new",
                    "require",
                    "then",
                    "catch",
                    "true",
                    "false",
                    "null",
                    "undefined",
                    "async",
                    "await",
                ],
            ),
            CodeLang::Go => (
                Some("//"),
                Some(("/*", "*/")),
                &[
                    "package", "import", "func", "return", "if", "err", "nil", "var", "true",
                    "false", "defer", "struct", "type",
                ],
            ),
            CodeLang::Php => (
                Some("//"),
                Some(("/*", "*/")),
                &["php", "echo", "if", "else", "true", "false", "null"],
            ),
            CodeLang::Rust => (
                Some("//"),
                Some(("/*", "*/")),
                &[
                    "use", "fn", "let", "mut", "match", "struct", "impl", "return", "if", "else",
                    "true", "false", "Some", "None", "Ok", "Err", "panic",
                ],
            ),
        };

    let bs = text.as_bytes();
    let n = bs.len();
    let mut i = 0;

    while i < n {
        // ── line comment ─────────────────────────────────────────────
        if let Some(lc) = line_comment
            && text[i..].starts_with(lc)
        {
            let start = i;
            while i < n && bs[i] != b'\n' {
                i += 1;
            }
            if let Some(s) = text.get(start..i) {
                job.append(s, 0.0, tf!(comment_col));
            }
            continue;
        }

        // ── block comment ────────────────────────────────────────────
        if let Some((bstart, bend)) = block_comment
            && text[i..].starts_with(bstart)
        {
            let start = i;
            i += bstart.len();
            while i < n && !text[i..].starts_with(bend) {
                i += 1;
            }
            i = (i + bend.len()).min(n);
            if let Some(s) = text.get(start..i) {
                job.append(s, 0.0, tf!(comment_col));
            }
            continue;
        }

        match bs[i] {
            // ── string literal (single/double/backtick) ─────────────────
            b'"' | b'\'' | b'`' => {
                let quote = bs[i];
                let start = i;
                i += 1;
                while i < n {
                    if quote != b'`' && bs[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if bs[i] == quote {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(str_col));
                }
            }
            // ── number ────────────────────────────────────────────────
            b'0'..=b'9' => {
                let start = i;
                while i < n && (bs[i].is_ascii_digit() || bs[i] == b'.') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(num_col));
                }
            }
            // ── curl-style flag (-X, --header, …) ────────────────────────
            b'-' if matches!(lang, CodeLang::Curl)
                && i + 1 < n
                && (bs[i + 1] == b'-' || bs[i + 1].is_ascii_alphabetic()) =>
            {
                let start = i;
                i += 1;
                while i < n && (bs[i].is_ascii_alphanumeric() || bs[i] == b'-' || bs[i] == b'.') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(kw_col));
                }
            }
            // ── identifier / keyword / $variable ─────────────────────────
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' => {
                let start = i;
                i += 1;
                while i < n && (bs[i].is_ascii_alphanumeric() || bs[i] == b'_') {
                    i += 1;
                }
                let word = text.get(start..i).unwrap_or("");
                let col = if word.starts_with('$') {
                    var_col
                } else if keywords.contains(&word) {
                    kw_col
                } else if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                    type_col
                } else {
                    norm_col
                };
                job.append(word, 0.0, tf!(col));
            }
            // ── punctuation ───────────────────────────────────────────────
            b'{' | b'}' | b'[' | b']' | b'(' | b')' | b':' | b',' | b';' | b'=' | b'.' | b'<'
            | b'>' | b'&' | b'|' | b'!' | b'+' | b'*' | b'/' | b'@' | b'#' => {
                if let Some(s) = text.get(i..i + 1) {
                    job.append(s, 0.0, tf!(punct_col));
                }
                i += 1;
            }
            // ── whitespace / other ────────────────────────────────────────
            _ => {
                let start = i;
                i += 1;
                while i < n && matches!(bs[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                if let Some(s) = text.get(start..i) {
                    job.append(s, 0.0, tf!(norm_col));
                }
            }
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_dialog_loads_collections_once_per_opening() {
        let mut state = HttpClientState::default();
        let mut loads = 0;
        let ws = || {
            vec![crate::http_collection::HttpWorkspace {
                openapi_source: None,
                auth: None,
                id: "ws_1".into(),
                name: "Collection".into(),
                requests: Vec::new(),
                folders: Vec::new(),
                environments: Vec::new(),
            }]
        };
        // Beberapa frame dengan dialog terbuka: hanya dimuat sekali.
        for _ in 0..5 {
            load_save_dialog_workspaces(&mut state, || {
                loads += 1;
                ws()
            });
        }
        assert_eq!(loads, 1);
        assert_eq!(state.workspaces.len(), 1);
        // Dialog ditutup lalu dibuka lagi: dimuat ulang sekali.
        state.save_dialog_loaded = false;
        load_save_dialog_workspaces(&mut state, || {
            loads += 1;
            Vec::new()
        });
        load_save_dialog_workspaces(&mut state, || {
            loads += 1;
            Vec::new()
        });
        assert_eq!(loads, 2);
        // Tanpa collection: satu collection bawaan dibuat (sekali).
        assert_eq!(state.workspaces.len(), 1);
        assert_eq!(
            state.collection_panel.active_workspace_id.as_deref(),
            Some(state.workspaces[0].id.as_str())
        );
    }

    #[test]
    fn upload_size_is_read_once_off_the_render_thread() {
        let dir =
            std::env::temp_dir().join(crate::http_collection::unique_id("tabular-upload-size"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("body.bin");
        std::fs::write(&file, [0u8; 1234]).unwrap();
        let sizes = UploadSizes::default();
        let (tx, rx) = mpsc::channel();
        // Panggilan pertama tidak menunggu disk: hasilnya Pending.
        let first_tx = tx.clone();
        assert_eq!(
            sizes.get(&file, move || {
                let _ = first_tx.send(());
            }),
            UploadSize::Pending
        );
        rx.recv_timeout(std::time::Duration::from_secs(5))
            .expect("size read in the background");
        assert_eq!(sizes.get(&file, || {}), UploadSize::Bytes(1234));
        // Frame berikutnya memakai cache: file berubah tidak dibaca ulang.
        std::fs::write(&file, [0u8; 10]).unwrap();
        assert_eq!(sizes.get(&file, || {}), UploadSize::Bytes(1234));
        // Dipilih ulang: ukuran dibaca lagi.
        sizes.forget(&file);
        let again_tx = tx.clone();
        assert_eq!(
            sizes.get(&file, move || {
                let _ = again_tx.send(());
            }),
            UploadSize::Pending
        );
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(sizes.get(&file, || {}), UploadSize::Bytes(10));
        // File tidak ada.
        let missing = dir.join("missing.bin");
        let miss_tx = tx.clone();
        sizes.get(&missing, move || {
            let _ = miss_tx.send(());
        });
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(sizes.get(&missing, || {}), UploadSize::Missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn production_connect_needs_confirmation() {
        let mut state = HttpClientState {
            url: "wss://api.test/socket".into(),
            kind: RequestKind::WebSocket,
            ..Default::default()
        };
        state.resolved_env = Some(crate::http_env::ResolvedApiEnv {
            env: crate::http_env::ApiHostEnv {
                id: "p".into(),
                name: "Production".into(),
                host: "https://api.test".into(),
                kind: Some("production".into()),
            },
            scope: crate::http_env::EnvScopeKind::Global,
            scope_label: "Global".into(),
        });
        trigger_send(&mut state, &crate::http_send::HttpNet::default());
        assert!(state.pending_prod_confirm);
        assert!(state.stream.handle.is_none());
    }
    use crate::http_client_widgets::Syntax;

    #[test]
    fn apply_response_runs_script_and_queues_vars() {
        let mut state = HttpClientState::default();
        state.script.extract.push(crate::http_tests::Extract {
            var: "tok".into(),
            from: "json:$.t".into(),
        });
        let resp = HttpClientResponse {
            status: 200,
            body: r#"{"t":"x"}"#.into(),
            ..Default::default()
        };
        apply_response(&mut state, resp);
        assert_eq!(
            state.pending_vars,
            vec![("tok".to_string(), "x".to_string())]
        );
        assert_eq!(state.env_vars.get("tok").map(String::as_str), Some("x"));
        assert_eq!(state.last_script.as_ref().map(|o| o.failed()), Some(0));
    }

    #[test]
    fn apply_response_queues_history_entry() {
        let mut state = HttpClientState {
            viewing_history: Some(3),
            ..Default::default()
        };
        let mut resp = HttpClientResponse {
            status: 200,
            body: r#"{"access_token":"abc","items":[{"a":1}]}"#.into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            ..Default::default()
        };
        // Thread kirim: parse JSON dan bangun entri yang disamarkan.
        prepare_response(&mut resp, "POST", "https://h/login?token=t", true);
        assert!(resp.json.is_some());
        let e = resp
            .history_entry
            .clone()
            .expect("entry built on send thread");
        assert_eq!(e.method, "POST");
        assert_eq!(e.status, 200);
        assert!(!e.body.contains("abc"));
        assert!(!e.url.contains("token=t"));

        apply_response(&mut state, resp.clone());
        let queued = state.history_pending.take().expect("entry queued");
        assert!(Arc::ptr_eq(&queued, &e));
        assert_eq!(state.viewing_history, None);
        assert!(state.response_json.is_some());
        assert_eq!(state.json_tree.expanded, ["$".to_string()].into());

        // Tab langkah suite tidak mencatat riwayat.
        let mut not_recorded = resp.clone();
        not_recorded.history_entry = None;
        prepare_response(&mut not_recorded, "GET", "https://h/", false);
        assert!(not_recorded.history_entry.is_none());
        let mut step = HttpClientState {
            test_step: Some(Default::default()),
            ..Default::default()
        };
        apply_response(&mut step, resp);
        assert!(step.history_pending.is_none());
    }

    #[test]
    fn parse_json_for_tree_only_for_json_bodies() {
        let r = |body: &str| HttpClientResponse {
            body: body.into(),
            ..Default::default()
        };
        assert!(parse_json_for_tree(&r(" {\"a\":1}")).is_some());
        assert!(parse_json_for_tree(&r("<html>")).is_none());
        assert!(parse_json_for_tree(&r("{broken")).is_none());
        let big = format!(
            "[{}]",
            "1,".repeat(crate::data_table::json_tree::MAX_TREE_BYTES / 2) + "1"
        );
        assert!(parse_json_for_tree(&r(&big)).is_none());
    }

    #[test]
    fn history_rows_tone_and_labels() {
        use crate::window_egui::style::Tone;
        let now = 1_800_000_000_000i64;
        let entry =
            |at_ms: i64, status: u16, error: Option<&str>| crate::http_history::HistoryEntry {
                at_ms,
                method: "GET".into(),
                url: "https://h/".into(),
                status,
                error: error.map(String::from),
                time_ms: 1500,
                size_bytes: 2048,
                headers: Vec::new(),
                body: String::new(),
                body_truncated: false,
            };
        let rows = history_rows(
            &[
                entry(now - 5_000, 200, None),
                entry(now - 5 * 60_000, 302, None),
                entry(now - 10 * 60_000, 404, None),
                entry(now - 24 * 3_600_000, 503, None),
                entry(now - 30 * 60_000, 0, Some("timeout")),
            ],
            now,
        );
        assert_eq!(rows[0].when, "just now");
        assert_eq!(rows[0].tone, Tone::Success);
        assert_eq!(rows[0].status, "200");
        assert_eq!(rows[1].when, "5 min ago");
        assert_eq!(rows[1].tone, Tone::Warning);
        assert_eq!(rows[2].tone, Tone::Warning);
        assert!(rows[3].when.starts_with("yesterday "), "{}", rows[3].when);
        assert_eq!(rows[3].tone, Tone::Danger);
        assert_eq!(rows[4].status, "Error");
        assert_eq!(rows[4].tone, Tone::Danger);
        assert_eq!(
            rows[0].time,
            crate::http_client_widgets::format_duration(1500)
        );
        assert_eq!(rows[0].size, crate::http_client_widgets::format_bytes(2048));
    }

    fn hist_entry(at_ms: i64, status: u16) -> Arc<crate::http_history::HistoryEntry> {
        Arc::new(crate::http_history::HistoryEntry {
            at_ms,
            method: "GET".into(),
            url: "https://h/".into(),
            status,
            error: None,
            time_ms: 77,
            size_bytes: 99,
            headers: Vec::new(),
            body: "old body".into(),
            body_truncated: true,
        })
    }

    #[test]
    fn meta_follows_viewed_history_entry() {
        let mut state = HttpClientState {
            response_status: Some(200),
            response_status_text: "OK".into(),
            response_time_ms: Some(5),
            response_size_bytes: Some(10),
            history: Some(vec![hist_entry(2, 201), hist_entry(1, 500)]),
            viewing_history: Some(1),
            ..Default::default()
        };
        let entry = viewed_history_entry(&mut state).expect("viewed");
        let meta = shown_meta(&state, Some(&entry));
        assert_eq!(meta.status, 500);
        assert_eq!(meta.time_ms, Some(77));
        assert_eq!(meta.size, Some(99));
        assert_eq!(meta.truncated.map(|t| t.0), Some("Truncated at 1 MB"));
        let live = shown_meta(&state, None);
        assert_eq!(
            (live.status, live.time_ms, live.size),
            (200, Some(5), Some(10))
        );
        assert_eq!(live.truncated, None);
        // Index tidak valid → kembali ke respons terbaru.
        state.viewing_history = Some(9);
        assert!(viewed_history_entry(&mut state).is_none());
        assert_eq!(state.viewing_history, None);
    }

    #[test]
    fn history_is_offered_without_a_response() {
        let ctx = egui::Context::default();
        // Belum ada respons, dan kiriman terakhir gagal: strip Response | History.
        for error in [None, Some("timed out".to_string())] {
            let mut state = HttpClientState {
                response_error: error,
                response_tab: HttpResponseTab::History,
                history: Some(vec![hist_entry(1, 200)]),
                ..Default::default()
            };
            assert!(offers_history(&state));
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                render_no_response(ui, &mut state, &Err(String::new()));
            });
            out.textures_delta.clear();
            assert_eq!(state.response_tab, HttpResponseTab::History);
        }
        let step = HttpClientState {
            test_step: Some(Default::default()),
            ..Default::default()
        };
        assert!(!offers_history(&step));
    }

    #[test]
    fn checks_tab_text_is_truncated_and_masked() {
        let long = "x".repeat(5_000);
        let r = crate::http_tests::AssertResult {
            assertion: crate::http_tests::Assertion {
                target: "body".into(),
                op: crate::http_tests::AssertOp::Contains,
                value: long.clone(),
            },
            passed: false,
            actual: Some(long.clone()),
        };
        let (text, actual) = check_row_texts(&r);
        assert!(text.chars().count() <= CHECK_TEXT_MAX + 1, "{}", text.len());
        assert!(
            actual.chars().count() <= CHECK_TEXT_MAX + 1,
            "{}",
            actual.len()
        );
        assert!(saved_var_text("body", &long).chars().count() <= CHECK_TEXT_MAX + 1);
        assert_eq!(saved_var_text("token", "abc"), crate::http_ai::REDACTED);
        let missing = crate::http_tests::AssertResult { actual: None, ..r };
        assert_eq!(check_row_texts(&missing).1, "(missing)");
    }

    #[test]
    fn editing_checks_forgets_last_results() {
        let mut state = HttpClientState::default();
        state.script.assertions.push(crate::http_tests::Assertion {
            target: "status".into(),
            ..Default::default()
        });
        state.last_script = Some(Default::default());
        let before = state.script.clone();
        forget_stale_results(&mut state, &before);
        assert!(
            state.last_script.is_some(),
            "unchanged script keeps results"
        );
        state.script.assertions.clear();
        forget_stale_results(&mut state, &before);
        assert!(state.last_script.is_none());
    }

    #[test]
    fn test_step_tab_skips_request_script() {
        let mut state = HttpClientState {
            test_step: Some(Default::default()),
            ..Default::default()
        };
        state.script.extract.push(crate::http_tests::Extract {
            var: "tok".into(),
            from: "json:$.t".into(),
        });
        let resp = HttpClientResponse {
            status: 200,
            body: r#"{"t":"x"}"#.into(),
            ..Default::default()
        };
        apply_response(&mut state, resp);
        assert!(state.pending_vars.is_empty());
        assert!(state.last_script.is_none());
    }

    #[test]
    fn legacy_state_json_loads_with_layout_defaults() {
        // State yang disimpan sebelum field layout ditambahkan.
        let mut value = serde_json::to_value(HttpClientState::default()).unwrap();
        let obj = value.as_object_mut().unwrap();
        for field in ["split_ratio", "layout_vertical", "response_wrap"] {
            assert!(obj.remove(field).is_some(), "{field} should be serialized");
        }
        let state: HttpClientState = serde_json::from_value(value).unwrap();
        assert_eq!(state.split_ratio, 0.5);
        assert!(!state.layout_vertical);
        assert!(state.response_wrap);
        assert!(state.request_started.is_none());
    }

    #[test]
    fn json_error_reports_position_and_ignores_empty() {
        assert!(json_error("").is_none());
        assert!(json_error("  {\"a\": [1, 2]} ").is_none());
        let err = json_error("{\n  \"a\": ,\n}").unwrap();
        assert!(err.contains("line 2"), "{err}");
    }

    #[test]
    fn response_syntax_uses_content_type_then_sniffs() {
        let ct = |v: &str| vec![("Content-Type".to_string(), v.to_string())];
        assert_eq!(
            response_syntax(&ct("application/problem+json"), "x"),
            Syntax::Json
        );
        assert_eq!(
            response_syntax(&ct("text/html; charset=utf-8"), "x"),
            Syntax::Xml
        );
        assert_eq!(response_syntax(&[], "  [1,2]"), Syntax::Json);
        assert_eq!(response_syntax(&[], "<a/>"), Syntax::Xml);
        assert_eq!(response_syntax(&ct("text/plain"), "hello"), Syntax::Plain);
    }

    #[test]
    fn raw_response_has_status_headers_and_body() {
        let state = HttpClientState {
            response_status: Some(201),
            response_status_text: "Created".into(),
            response_headers: vec![("x-id".into(), "7".into())],
            response_body: "{}".into(),
            ..Default::default()
        };
        assert_eq!(raw_response_text(&state), "HTTP 201 Created\nx-id: 7\n\n{}");
    }

    #[test]
    fn body_segments_cover_every_body_type_once() {
        let segs = body_type_segments();
        for t in [
            HttpBodyType::NoBody,
            HttpBodyType::Json,
            HttpBodyType::UrlEncoded,
            HttpBodyType::MultiPart,
            HttpBodyType::GraphQL,
            HttpBodyType::Xml,
            HttpBodyType::OtherText,
            HttpBodyType::BinaryFile,
        ] {
            assert_eq!(segs.iter().filter(|(s, ..)| *s == t).count(), 1, "{t:?}");
        }
    }
}
