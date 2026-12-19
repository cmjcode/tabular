//! Panel WebSocket dan Server-Sent Events: tombol Connect/Disconnect, log
//! pesan langsung, composer pesan WebSocket, dan perintah menu. Sesi
//! berjalan di `crate::http_stream`; render hanya membaca channel
//! (`drain`). Log hanya di memori, tidak disimpan dan tidak dikirim ke AI.

use eframe::egui;

use crate::http_stream::{
    Direction, MAX_DRAIN_PER_FRAME, StreamCommand, StreamEvent, StreamStatus, drain,
};
use crate::models::structs::{HttpClientState, HttpMethod, HttpRequestTab, RequestKind};
use crate::window_egui::Tabular;
use crate::window_egui::style::{self, Tone, tokens};

type Toasts = crate::window_egui::notifications::ToastManager;

/// Tinggi satu baris log.
const ROW_HEIGHT: f32 = 22.0;
/// Panjang pratinjau satu baris.
const PREVIEW_CHARS: usize = 160;
/// Filter hanya mencari di awal pesan supaya tetap ringan.
const FILTER_SCAN_BYTES: usize = 64 * 1024;

/// Dipanggil tiap frame tab HTTP: putus bila jenis berubah, ambil event.
pub(crate) fn poll(
    state: &mut HttpClientState,
    net: &crate::http_send::HttpNet,
    ctx: &egui::Context,
) {
    state.stream.proxy_enabled = net.settings.proxy.enabled;
    if let Some(kind) = state.stream.handle_kind
        && kind != state.kind
    {
        state.stream.disconnect("Request kind changed");
    }
    if state.stream.handle.is_none() {
        return;
    }
    let n = drain(&mut state.stream);
    if n >= MAX_DRAIN_PER_FRAME {
        // Masih ada antrean: lanjutkan di frame berikutnya.
        ctx.request_repaint();
    } else if state.stream.handle.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// Buka koneksi untuk tab ini (sesudah konfirmasi Production bila perlu).
/// `resume` = SSE Reconnect dengan `Last-Event-ID`.
pub(crate) fn connect(state: &mut HttpClientState, net: &crate::http_send::HttpNet, resume: bool) {
    let kind = state.kind;
    if !kind.is_stream() {
        return;
    }
    let env_host = state.resolved_env.as_ref().map(|r| r.env.host.clone());
    let spec = crate::http_send::RequestSpec::from_state(state)
        .with_vars(&state.env_vars)
        .with_env_host(env_host.as_deref());
    let (_, ctx) = net.context_for(state.saved_workspace_id.as_deref());
    let confirmed = state.stream.prod_confirmed;
    state.stream.disconnect("Reconnecting");
    state.stream.prod_confirmed = confirmed;
    let last_id = resume.then(|| state.stream.last_event_id.clone()).flatten();
    let opened = match kind {
        RequestKind::WebSocket => crate::http_stream::open_websocket(&ctx, spec),
        RequestKind::Sse => crate::http_stream::open_sse(&ctx, spec, last_id),
        RequestKind::Http => return,
    };
    match opened {
        Ok(handle) => {
            state.stream.handle = Some(handle);
            state.stream.handle_kind = Some(kind);
            state.stream.status = StreamStatus::Connecting;
        }
        Err(e) => {
            log::warn!("[HTTP-STREAM] connect failed: {e}");
            state.stream.apply_event(StreamEvent::Error(e));
        }
    }
}

/// Tutup koneksi dengan sopan (frame close); bila sesi sudah tidak
/// menjawab, handle langsung dilepas.
pub(crate) fn disconnect(state: &mut HttpClientState) {
    let s = &mut state.stream;
    let graceful = match &s.handle {
        Some(h) if s.status == StreamStatus::Open => h.send(StreamCommand::Close).is_ok(),
        _ => false,
    };
    if !graceful {
        s.disconnect("Disconnected");
    }
}

/// Kirim isi composer lewat WebSocket yang terbuka.
pub(crate) fn send_composer(state: &mut HttpClientState, toasts: &mut Toasts) {
    let s = &mut state.stream;
    if state.kind != RequestKind::WebSocket || s.status != StreamStatus::Open {
        toasts.warning("Connect the WebSocket before sending a message");
        return;
    }
    let text = crate::http_tests::substitute(&s.composer, &state.env_vars);
    match s
        .handle
        .as_ref()
        .map(|h| h.send(StreamCommand::SendText(text)))
    {
        Some(Ok(())) => {}
        Some(Err(e)) => toasts.error(e),
        None => toasts.warning("Connect the WebSocket before sending a message"),
    }
}

/// Tombol URL bar untuk jenis stream: Connect atau Disconnect.
pub(crate) fn render_connect_button(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    net: &crate::http_send::HttpNet,
    size: egui::Vec2,
    font_sz: f32,
    shortcut: &str,
) {
    let ctx = ui.ctx().clone();
    let live = state.stream.is_live();
    let button = if live {
        egui::Button::new(
            egui::RichText::new(format!(
                "{}  Disconnect",
                egui_icons::icons::ICON_CANCEL.codepoint
            ))
            .size(font_sz)
            .color(style::nav_text_strong(&ctx)),
        )
        .fill(style::nav_raised(&ctx))
        .stroke(egui::Stroke::new(1.0, style::nav_border(&ctx)))
        .corner_radius(f32::from(tokens::RADIUS_MD))
    } else {
        egui::Button::new(
            egui::RichText::new(format!(
                "{}  Connect",
                egui_icons::icons::ICON_LINK.codepoint
            ))
            .color(egui::Color32::WHITE)
            .strong()
            .size(font_sz),
        )
        .fill(style::theme_accent(&ctx))
        .corner_radius(f32::from(tokens::RADIUS_MD))
    };
    let can = live || crate::http_client::can_send(state);
    let tip = if live {
        "Close the connection".to_string()
    } else {
        format!("Open the connection ({shortcut}Enter)")
    };
    let resp = ui
        .add_enabled_ui(can, |ui| ui.add_sized(size, button))
        .inner
        .on_hover_text(tip);
    if resp.clicked() {
        if live {
            disconnect(state);
        } else {
            crate::http_client::trigger_send(state, net);
        }
    }
}

/// Tab "Message": composer WebSocket.
pub(crate) fn render_message_tab(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut Toasts,
) {
    use crate::http_client_widgets::{self as w, CodeView, Syntax};
    let ctx = ui.ctx().clone();
    let open = state.stream.status == StreamStatus::Open;
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.stream.composer_json, false, "Text");
        ui.selectable_value(&mut state.stream.composer_json, true, "JSON");
        if state.stream.composer_json && !state.stream.composer.trim().is_empty() {
            match crate::http_client::json_error(&state.stream.composer) {
                None => {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} Valid JSON",
                            egui_icons::icons::ICON_CHECK_CIRCLE.codepoint
                        ))
                        .size(tokens::TEXT_CAPTION)
                        .color(style::tone_color(&ctx, Tone::Success)),
                    );
                }
                Some(err) => {
                    ui.label(
                        egui::RichText::new(format!(
                            "{} Invalid JSON",
                            egui_icons::icons::ICON_ERROR.codepoint
                        ))
                        .size(tokens::TEXT_CAPTION)
                        .color(style::tone_color(&ctx, Tone::Danger)),
                    )
                    .on_hover_text(err);
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let send =
                egui::Button::new(format!("{} Send", egui_icons::icons::ICON_SEND.codepoint));
            if ui
                .add_enabled(open, send)
                .on_hover_text(format!(
                    "Send this message ({}Enter while typing)",
                    crate::http_client::mod_key()
                ))
                .on_disabled_hover_text("Connect first")
                .clicked()
            {
                send_composer(state, toasts);
            }
        });
    });
    ui.add_space(tokens::SPACE_XS);
    if state.stream.proxy_enabled {
        ui.label(
            egui::RichText::new("Proxy settings do not apply to WebSocket connections.")
                .size(tokens::TEXT_CAPTION)
                .color(style::tone_color(&ctx, Tone::Muted)),
        );
        ui.add_space(tokens::SPACE_XS);
    }
    let syntax = if state.stream.composer_json {
        Syntax::Json
    } else {
        Syntax::Plain
    };
    let resp = w::render_code_view(
        ui,
        &mut state.stream.composer,
        CodeView {
            id_salt: "http_ws_composer",
            syntax,
            wrap: true,
            hint: "Message to send, {{variables}} allowed",
            search: "",
        },
    );
    state.stream.composer_focused = resp.has_focus();
}

/// Teks status dan nada pill.
fn status_pill(status: &StreamStatus) -> (&'static str, String, Tone) {
    match status {
        StreamStatus::Idle => (
            egui_icons::icons::ICON_STREAM.codepoint,
            "Not connected".into(),
            Tone::Muted,
        ),
        StreamStatus::Connecting => (
            egui_icons::icons::ICON_SYNC.codepoint,
            "Connecting…".into(),
            Tone::Info,
        ),
        StreamStatus::Open => (
            egui_icons::icons::ICON_LINK.codepoint,
            "Open".into(),
            Tone::Success,
        ),
        StreamStatus::Closed(reason) => (
            egui_icons::icons::ICON_CANCEL.codepoint,
            format!("Closed: {reason}"),
            Tone::Muted,
        ),
        StreamStatus::Failed(e) => (
            egui_icons::icons::ICON_ERROR.codepoint,
            format!("Failed: {e}"),
            Tone::Danger,
        ),
    }
}

/// Satu baris pratinjau tanpa baris baru, dipotong di batas karakter.
fn preview(text: &str) -> String {
    let mut out: String = text
        .chars()
        .take(PREVIEW_CHARS)
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .collect();
    if text.chars().nth(PREVIEW_CHARS).is_some() {
        out.push('…');
    }
    out
}

/// Ukuran yang mudah dibaca.
fn size_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// `HH:MM:SS.mmm` waktu lokal.
fn time_label(at_ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Local
        .timestamp_millis_opt(at_ms)
        .single()
        .map(|t| t.format("%H:%M:%S%.3f").to_string())
        .unwrap_or_default()
}

/// Teks yang dicari filter untuk satu event.
fn event_text(ev: &StreamEvent) -> String {
    match ev {
        StreamEvent::Message {
            text, event, id, ..
        } => {
            let cut = text.len().min(FILTER_SCAN_BYTES);
            let mut end = cut;
            while end > 0 && !text.is_char_boundary(end) {
                end -= 1;
            }
            format!(
                "{} {} {}",
                event.as_deref().unwrap_or(""),
                id.as_deref().unwrap_or(""),
                &text[..end]
            )
        }
        StreamEvent::Opened { status, .. } => {
            format!(
                "connected {}",
                status.map(|s| s.to_string()).unwrap_or_default()
            )
        }
        StreamEvent::Closed { code, reason } => format!(
            "closed {} {reason}",
            code.map(|c| c.to_string()).unwrap_or_default()
        ),
        StreamEvent::Error(e) => format!("error {e}"),
    }
}

/// Indeks log yang lolos filter.
pub(crate) fn filtered_indices(state: &crate::http_stream::StreamUiState) -> Vec<usize> {
    let f = state.filter.trim().to_lowercase();
    if f.is_empty() {
        return (0..state.log.len()).collect();
    }
    state
        .log
        .iter()
        .enumerate()
        .filter(|(_, ev)| event_text(ev).to_lowercase().contains(&f))
        .map(|(i, _)| i)
        .collect()
}

/// Teks lengkap untuk panel detail: JSON dirapikan bila bisa di-parse.
fn detail_of(ev: &StreamEvent) -> String {
    match ev {
        StreamEvent::Message { text, .. } => {
            match serde_json::from_str::<serde_json::Value>(text) {
                Ok(v) if v.is_object() || v.is_array() => {
                    serde_json::to_string_pretty(&v).unwrap_or_else(|_| text.clone())
                }
                _ => text.clone(),
            }
        }
        StreamEvent::Opened { status, headers } => {
            let mut out = format!(
                "Connected{}\n",
                status.map(|s| format!(" ({s})")).unwrap_or_default()
            );
            for (k, v) in headers {
                out.push_str(&format!("{k}: {v}\n"));
            }
            out
        }
        StreamEvent::Closed { code, reason } => format!(
            "Closed{}: {reason}",
            code.map(|c| format!(" ({c})")).unwrap_or_default()
        ),
        StreamEvent::Error(e) => e.clone(),
    }
}

/// Panel kanan/bawah untuk jenis stream (menggantikan panel respons).
pub(crate) fn render_stream_panel(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    net: &crate::http_send::HttpNet,
    toasts: &mut Toasts,
) {
    let ctx = ui.ctx().clone();
    let muted = style::tone_color(&ctx, Tone::Muted);

    // ── Toolbar ──
    ui.horizontal(|ui| {
        let (icon, text, tone) = status_pill(&state.stream.status);
        style::pill(ui, Some(icon), &text, style::tone_color(&ctx, tone));
        if state.kind == RequestKind::Sse
            && !state.stream.is_live()
            && matches!(
                state.stream.status,
                StreamStatus::Closed(_) | StreamStatus::Failed(_)
            )
        {
            let tip = match &state.stream.last_event_id {
                Some(id) => format!("Open the stream again with Last-Event-ID: {id}"),
                None => "Open the stream again".to_string(),
            };
            if ui
                .button(format!(
                    "{} Reconnect",
                    egui_icons::icons::ICON_SYNC.codepoint
                ))
                .on_hover_text(tip)
                .clicked()
            {
                connect(state, net, true);
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_DELETE_SWEEP.codepoint,
                "Clear Log",
            )
            .clicked()
            {
                state.stream.clear_log();
            }
            ui.checkbox(&mut state.stream.autoscroll, "Auto-scroll");
            ui.add(
                egui::TextEdit::singleline(&mut state.stream.filter)
                    .hint_text("Filter messages")
                    .desired_width(160.0),
            );
        });
    });
    if state.stream.dropped > 0 {
        ui.label(
            egui::RichText::new(format!(
                "{} older messages dropped (the log keeps the newest {})",
                state.stream.dropped,
                crate::http_stream::MAX_LOG
            ))
            .size(tokens::TEXT_CAPTION)
            .color(muted),
        );
    }
    ui.add_space(tokens::SPACE_XS);

    if state.stream.log.is_empty() {
        let (title, subtitle) = match state.kind {
            RequestKind::WebSocket => (
                "No messages yet",
                "Connect, then write a message in the Message tab.",
            ),
            _ => ("No events yet", "Connect to start receiving events."),
        };
        style::empty_state(
            ui,
            egui_icons::icons::ICON_STREAM.codepoint,
            title,
            subtitle,
        );
        return;
    }

    let rows = filtered_indices(&state.stream);
    let detail_open = state.stream.expanded.is_some();
    let list_h = if detail_open {
        (ui.available_height() * 0.55).max(80.0)
    } else {
        ui.available_height()
    };
    let mut clicked: Option<usize> = None;
    ui.allocate_ui(egui::vec2(ui.available_width(), list_h), |ui| {
        egui::ScrollArea::vertical()
            .id_salt("http_stream_log")
            .auto_shrink([false; 2])
            .stick_to_bottom(state.stream.autoscroll)
            .show_rows(ui, ROW_HEIGHT, rows.len(), |ui, range| {
                for &i in &rows[range] {
                    let Some(ev) = state.stream.log.get(i) else {
                        continue;
                    };
                    if log_row(ui, ev, state.stream.expanded == Some(i)).clicked() {
                        clicked = Some(i);
                    }
                }
            });
    });
    if let Some(i) = clicked {
        if state.stream.expanded == Some(i) {
            state.stream.expanded = None;
            state.stream.detail_text.clear();
        } else if let Some(ev) = state.stream.log.get(i) {
            state.stream.detail_text = detail_of(ev);
            state.stream.expanded = Some(i);
        }
    }

    if state.stream.expanded.is_some() {
        ui.add_space(tokens::SPACE_XS);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("Message")
                    .size(tokens::TEXT_SMALL)
                    .strong(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if style::ai_icon_button(ui, egui_icons::icons::ICON_CONTENT_COPY.codepoint, "Copy")
                    .clicked()
                {
                    ui.ctx().copy_text(state.stream.detail_text.clone());
                    toasts.success("Message copied");
                }
            });
        });
        let mut text: &str = state.stream.detail_text.as_str();
        crate::http_client_widgets::render_code_view(
            ui,
            &mut text,
            crate::http_client_widgets::CodeView {
                id_salt: "http_stream_detail",
                syntax: crate::http_client_widgets::Syntax::Json,
                wrap: true,
                hint: "",
                search: "",
            },
        );
    }
}

/// Satu baris log; seluruh baris bisa diklik.
fn log_row(ui: &mut egui::Ui, ev: &StreamEvent, selected: bool) -> egui::Response {
    let ctx = ui.ctx().clone();
    let muted = style::tone_color(&ctx, Tone::Muted);
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::click(),
    );
    if selected || resp.hovered() {
        ui.painter().rect_filled(
            rect,
            f32::from(tokens::RADIUS_SM),
            style::nav_raised(&ctx).gamma_multiply(if selected { 1.0 } else { 0.6 }),
        );
    }
    let (icon, color, time, label, text, size) = match ev {
        StreamEvent::Message {
            dir,
            text,
            binary_len,
            event,
            id,
            at_ms,
        } => {
            let (icon, tone) = match dir {
                Direction::Sent => (egui_icons::icons::ICON_ARROW_UPWARD.codepoint, Tone::Info),
                Direction::Received => (
                    egui_icons::icons::ICON_ARROW_DOWNWARD.codepoint,
                    Tone::Success,
                ),
            };
            let label = match (event, id) {
                (Some(e), Some(i)) => format!("{e} #{i}"),
                (Some(e), None) => e.clone(),
                (None, Some(i)) => format!("#{i}"),
                (None, None) => String::new(),
            };
            let size = match binary_len {
                Some(n) => format!("binary {}", size_label(*n)),
                None => size_label(text.len()),
            };
            (
                icon,
                style::tone_color(&ctx, tone),
                time_label(*at_ms),
                label,
                preview(text),
                size,
            )
        }
        StreamEvent::Opened { status, .. } => (
            egui_icons::icons::ICON_LINK.codepoint,
            style::tone_color(&ctx, Tone::Success),
            String::new(),
            String::new(),
            format!(
                "Connected{}",
                status.map(|s| format!(" ({s})")).unwrap_or_default()
            ),
            String::new(),
        ),
        StreamEvent::Closed { code, reason } => (
            egui_icons::icons::ICON_CANCEL.codepoint,
            muted,
            String::new(),
            String::new(),
            format!(
                "Closed{}: {reason}",
                code.map(|c| format!(" ({c})")).unwrap_or_default()
            ),
            String::new(),
        ),
        StreamEvent::Error(e) => (
            egui_icons::icons::ICON_ERROR.codepoint,
            style::tone_color(&ctx, Tone::Danger),
            String::new(),
            String::new(),
            preview(e),
            String::new(),
        ),
    };
    let painter = ui.painter_at(rect);
    let mono = egui::FontId::monospace(tokens::TEXT_SMALL);
    let small = egui::FontId::proportional(tokens::TEXT_CAPTION);
    let y = rect.center().y;
    let mut x = rect.left() + tokens::SPACE_XS;
    painter.text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        icon,
        egui::FontId::proportional(tokens::ICON_INLINE),
        color,
    );
    x += tokens::ICON_INLINE + tokens::SPACE_SM;
    if !time.is_empty() {
        let r = painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            &time,
            small.clone(),
            muted,
        );
        x = r.right() + tokens::SPACE_MD;
    }
    if !label.is_empty() {
        let r = painter.text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            &label,
            small.clone(),
            style::tone_color(&ctx, Tone::Info),
        );
        x = r.right() + tokens::SPACE_MD;
    }
    let size_w = if size.is_empty() {
        0.0
    } else {
        let r = painter.text(
            egui::pos2(rect.right() - tokens::SPACE_XS, y),
            egui::Align2::RIGHT_CENTER,
            &size,
            small,
            muted,
        );
        r.width() + tokens::SPACE_MD
    };
    let text_rect = egui::Rect::from_min_max(
        egui::pos2(x, rect.top()),
        egui::pos2((rect.right() - size_w).max(x), rect.bottom()),
    );
    ui.painter_at(text_rect).text(
        egui::pos2(x, y),
        egui::Align2::LEFT_CENTER,
        text,
        mono,
        style::nav_text_strong(&ctx),
    );
    resp
}

// ─── Perintah menu ──────────────────────────────────────────────────────────

/// Tab request baru dengan jenis stream.
pub(crate) fn new_stream_tab(t: &mut Tabular, kind: RequestKind) {
    let title = match kind {
        RequestKind::WebSocket => "New WebSocket",
        RequestKind::Sse => "New SSE Stream",
        RequestKind::Http => "New Request",
    };
    crate::editor::create_new_http_tab(t, title.to_string(), None);
    if let Some(state) = t
        .query_tabs
        .get_mut(t.active_tab_index)
        .and_then(|tab| tab.http_client_state.as_mut())
    {
        state.kind = kind;
        state.method = HttpMethod::GET;
        state.active_tab = if kind == RequestKind::WebSocket {
            HttpRequestTab::Message
        } else {
            HttpRequestTab::Params
        };
    }
}

/// "HTTP: Disconnect Stream" untuk tab yang fokus.
pub(crate) fn disconnect_command(t: &mut Tabular) {
    let idx = super::split_view::focused_tab_index(t);
    let state = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.http_client_state.as_mut())
        .filter(|s| s.stream.is_live());
    match state {
        Some(state) => disconnect(state),
        None => t
            .toasts
            .info("No open WebSocket or SSE connection in this tab"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_matches_text_event_and_id() {
        let mut s = crate::http_stream::StreamUiState::default();
        for (text, event) in [("alpha", None), ("beta", Some("tick")), ("gamma", None)] {
            s.apply_event(StreamEvent::Message {
                dir: Direction::Received,
                text: text.into(),
                binary_len: None,
                event: event.map(str::to_string),
                id: None,
                at_ms: 0,
            });
        }
        assert_eq!(filtered_indices(&s), vec![0, 1, 2]);
        s.filter = "TICK".into();
        assert_eq!(filtered_indices(&s), vec![1]);
        s.filter = "mm".into();
        assert_eq!(filtered_indices(&s), vec![2]);
    }

    #[test]
    fn detail_pretty_prints_json() {
        let ev = StreamEvent::Message {
            dir: Direction::Received,
            text: r#"{"a":1}"#.into(),
            binary_len: None,
            event: None,
            id: None,
            at_ms: 0,
        };
        assert_eq!(detail_of(&ev), "{\n  \"a\": 1\n}");
        assert_eq!(preview("a\nb"), "a b");
        assert_eq!(size_label(2048), "2.0 KB");
    }
}
