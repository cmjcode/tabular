//! Editor body GraphQL: editor query dengan completion, editor variables,
//! toolbar "Fetch Schema", dan Schema Explorer. Pengambilan skema berjalan
//! di thread latar (hanya saat diklik); hasilnya diterapkan oleh `tick` ke
//! tab yang memintanya. Skema hanya disimpan di memori tab.

use std::ops::Range;
use std::sync::{Arc, Mutex, mpsc};

use eframe::egui;

use crate::graphql::complete::{self, CompletionItem};
use crate::graphql::{CompletionPopup, GqlKind, GqlSchema, GraphqlBody};
use crate::http_client_widgets::{self as w, CodeView, Syntax};
use crate::models::structs::{HttpBodyType, HttpClientState, HttpMethod};
use crate::window_egui::Tabular;
use crate::window_egui::style::{self, Tone, tokens};

/// Lebar panel Schema Explorer.
const EXPLORER_WIDTH: f32 = 260.0;
/// Jumlah item popup completion yang ditampilkan sekaligus.
const POPUP_MAX_HEIGHT: f32 = 220.0;
const POPUP_WIDTH: f32 = 320.0;

/// Aksi keyboard popup yang ditangkap sebelum editor memproses tombol.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PopupKey {
    Up,
    Down,
    Apply,
    Close,
}

/// Terapkan pilihan completion ke teks; mengembalikan posisi kursor baru (char).
/// Untuk sisipan yang berakhir `{ }`, kursor diletakkan di dalam kurung.
pub(crate) fn apply_completion(text: &mut String, replace: Range<usize>, insert: &str) -> usize {
    let clamp = |i: usize| {
        let mut i = i.min(text.len());
        while i > 0 && !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let start = clamp(replace.start);
    let end = clamp(replace.end).max(start);
    text.replace_range(start..end, insert);
    let byte_cursor = if insert.ends_with("{ }") {
        start + insert.len() - 1
    } else {
        start + insert.len()
    };
    text[..byte_cursor].chars().count()
}

/// Indeks byte dari indeks karakter.
fn byte_of_char(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map(|(b, _)| b)
        .unwrap_or(text.len())
}

/// Mulai introspeksi untuk tab ini di thread latar. Request memakai URL,
/// header, auth, dan environment tab; body diganti query introspeksi.
pub(crate) fn start_schema_fetch(state: &mut HttpClientState, ctx: crate::http_send::SendContext) {
    let env_host = state.resolved_env.as_ref().map(|r| r.env.host.clone());
    let mut spec = crate::http_send::RequestSpec::from_state(state);
    spec.graphql = None;
    spec.method = HttpMethod::POST;
    spec.body_type = HttpBodyType::Json;
    spec.body_text = crate::graphql::introspection_body();
    let spec = spec
        .with_vars(&state.env_vars)
        .with_env_host(env_host.as_deref());

    let (tx, rx) = mpsc::channel();
    let ui = &mut state.graphql_ui;
    ui.schema_url = state.url.clone();
    ui.schema_error = None;
    ui.fetching = Some(Arc::new(Mutex::new(rx)));
    std::thread::spawn(move || {
        let resp = crate::http_send::send_blocking_with(&ctx, spec);
        // Parsing respons besar dikerjakan di thread ini, bukan di UI.
        let result = match resp.error {
            Some(e) => Err(format!("Schema not available: {e}")),
            None => crate::graphql::parse_introspection(&resp.body),
        };
        let _ = tx.send((result, resp.oauth_update));
    });
}

/// Terapkan hasil pengambilan skema. Hasil untuk URL yang sudah berubah
/// dibuang.
pub(crate) fn apply_schema_result(state: &mut HttpClientState, result: Result<GqlSchema, String>) {
    state.graphql_ui.fetching = None;
    if state.url != state.graphql_ui.schema_url {
        log::debug!("[GRAPHQL] dropping schema for an old URL");
        return;
    }
    match result {
        Ok(schema) => {
            state.graphql_ui.schema = Some(Arc::new(schema));
            state.graphql_ui.schema_error = None;
        }
        Err(e) => {
            state.graphql_ui.schema = None;
            state.graphql_ui.schema_error = Some(e);
        }
    }
}

/// Dipanggil di akhir `render_http_tab`: mulai pengambilan yang diminta dan
/// terapkan hasil yang sudah datang.
pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context, idx: usize) {
    let Some(state) = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.http_client_state.as_mut())
    else {
        return;
    };
    if state.graphql_ui.fetch_requested {
        state.graphql_ui.fetch_requested = false;
        if state.url.trim().is_empty() {
            state.graphql_ui.schema_error = Some("Enter the GraphQL endpoint URL first".into());
        } else if state.graphql_ui.fetching.is_none() {
            let (_, send_ctx) = t.http_net.context_for(state.saved_workspace_id.as_deref());
            start_schema_fetch(state, send_ctx);
        }
    }
    let Some(rx) = state.graphql_ui.fetching.clone() else {
        return;
    };
    let received = match rx.try_lock() {
        Ok(rx) => match rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some((
                Err("Schema not available: the fetch stopped unexpectedly".into()),
                None,
            )),
        },
        Err(_) => None,
    };
    match received {
        Some((r, oauth_update)) => {
            apply_schema_result(state, r);
            // Token hasil refresh ditulis oleh `http_oauth_jobs::tick` pada
            // frame berikutnya, sama seperti token dari kirim biasa.
            if oauth_update.is_some() {
                state.pending_oauth_update = oauth_update;
                ctx.request_repaint();
            }
        }
        None => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
    }
}

/// Perintah "HTTP: Fetch GraphQL Schema" untuk tab yang fokus.
pub(crate) fn fetch_schema_command(t: &mut Tabular) {
    let idx = super::split_view::focused_tab_index(t);
    let state = t
        .query_tabs
        .get_mut(idx)
        .and_then(|tab| tab.http_client_state.as_mut())
        .filter(|s| s.body_type == HttpBodyType::GraphQL);
    match state {
        Some(state) => state.graphql_ui.fetch_requested = true,
        None => t.toasts.warning("Open a GraphQL request first"),
    }
}

/// Teks dan nada status skema di toolbar.
fn schema_status(state: &HttpClientState) -> (String, Tone) {
    let g = &state.graphql_ui;
    if g.fetching.is_some() {
        ("Fetching…".into(), Tone::Muted)
    } else if let Some(e) = &g.schema_error {
        (e.clone(), Tone::Danger)
    } else if let Some(s) = &g.schema {
        (
            format!("Schema: {} types", s.user_types().count()),
            Tone::Success,
        )
    } else {
        ("No schema".into(), Tone::Muted)
    }
}

/// Body panel untuk tipe GraphQL.
pub(crate) fn render_graphql_body(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    toasts: &mut crate::window_egui::notifications::ToastManager,
) {
    let ctx = ui.ctx().clone();
    // Request lama: query masih di `body_text`. Sekali per tab, supaya
    // mengosongkan editor tidak memunculkan isi lama lagi.
    if !state.graphql_ui.migrated {
        state.graphql_ui.migrated = true;
        if state.graphql.is_empty() && !state.body_text.trim().is_empty() {
            state.graphql = GraphqlBody::from_legacy_body_text(&state.body_text);
        }
    }

    // ── Toolbar ──
    ui.horizontal(|ui| {
        let fetching = state.graphql_ui.fetching.is_some();
        if ui
            .add_enabled(
                !fetching,
                egui::Button::new(format!(
                    "{} Fetch Schema",
                    egui_icons::icons::ICON_SCHEMA.codepoint
                )),
            )
            .on_hover_text("Run the introspection query with this request's URL, headers and auth")
            .clicked()
        {
            state.graphql_ui.fetch_requested = true;
        }
        let (status, tone) = schema_status(state);
        ui.label(
            egui::RichText::new(status)
                .size(tokens::TEXT_CAPTION)
                .color(style::tone_color(&ctx, tone)),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let open = state.graphql_ui.explorer_open;
            if ui
                .selectable_label(
                    open,
                    format!(
                        "{} Schema Explorer",
                        egui_icons::icons::ICON_SEARCH.codepoint
                    ),
                )
                .clicked()
            {
                state.graphql_ui.explorer_open = !open;
            }
            ui.add(
                egui::TextEdit::singleline(&mut state.graphql.operation_name)
                    .hint_text("Operation name")
                    .desired_width(140.0),
            );
            if style::ai_icon_button(
                ui,
                egui_icons::icons::ICON_CONTENT_COPY.codepoint,
                "Copy query",
            )
            .clicked()
            {
                ui.ctx().copy_text(state.graphql.query.clone());
                toasts.success("Query copied");
            }
        });
    });
    ui.add_space(tokens::SPACE_XS);

    let avail = ui.available_size();
    let explorer_open = state.graphql_ui.explorer_open && state.graphql_ui.schema.is_some();
    let explorer_w = if explorer_open {
        EXPLORER_WIDTH.min(avail.x * 0.45)
    } else {
        0.0
    };
    let editors_w =
        (avail.x - explorer_w - if explorer_open { tokens::SPACE_MD } else { 0.0 }).max(120.0);

    let mut insert_from_explorer: Option<String> = None;
    ui.horizontal_top(|ui| {
        let editor = ui
            .allocate_ui(egui::vec2(editors_w, avail.y), |ui| {
                render_editors(ui, state, avail.y)
            })
            .inner;
        if explorer_open {
            ui.add_space(tokens::SPACE_MD);
            ui.allocate_ui(egui::vec2(explorer_w, avail.y), |ui| {
                insert_from_explorer = render_explorer(ui, state);
            });
        }
        // Klik field di explorer: sisipkan namanya di kursor editor query.
        if let (Some(name), Some(ed)) = (insert_from_explorer.take(), editor) {
            let at = byte_of_char(&state.graphql.query, ed.cursor_char);
            let pos = apply_completion(&mut state.graphql.query, at..at, &name);
            set_cursor(ui.ctx(), ed.id, ed.state, pos);
        }
    });
}

/// Info editor query setelah dirender, untuk menyisipkan dari explorer.
struct EditorInfo {
    id: egui::Id,
    state: egui::text_edit::TextEditState,
    cursor_char: usize,
}

fn set_cursor(
    ctx: &egui::Context,
    id: egui::Id,
    mut st: egui::text_edit::TextEditState,
    char_pos: usize,
) {
    st.cursor.set_char_range(Some(egui::text::CCursorRange::one(
        egui::text::CCursor::new(char_pos),
    )));
    st.store(ctx, id);
    ctx.memory_mut(|m| m.request_focus(id));
    ctx.request_repaint();
}

/// Editor query (dengan completion) dan editor variables yang bisa diubah
/// tingginya.
fn render_editors(
    ui: &mut egui::Ui,
    state: &mut HttpClientState,
    total_h: f32,
) -> Option<EditorInfo> {
    let ctx = ui.ctx().clone();
    let ratio = if state.graphql_ui.variables_ratio <= 0.0 {
        0.3
    } else {
        state.graphql_ui.variables_ratio
    };
    let header_h = 22.0;
    let usable = (total_h - header_h - tokens::SPACE_SM).max(120.0);
    let query_h = usable * (1.0 - ratio);
    let vars_h = usable * ratio;

    // Tombol popup ditangkap sebelum TextEdit memprosesnya (Enter tidak
    // menjadi baris baru, panah tidak memindah kursor). Cmd+Enter sudah
    // diambil panel sebelum ini, jadi tetap mengirim.
    let mut key: Option<PopupKey> = None;
    if state.graphql_ui.popup.is_some() {
        ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                key = Some(PopupKey::Down);
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                key = Some(PopupKey::Up);
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
            {
                key = Some(PopupKey::Apply);
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                key = Some(PopupKey::Close);
            }
        });
    }
    let force_open = ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Space));
    let typed_trigger = ui.input(|i| {
        i.events.iter().any(|e| match e {
            egui::Event::Text(t) => t
                .chars()
                .last()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '{' || c == '('),
            _ => false,
        })
    });

    let out = ui
        .allocate_ui(egui::vec2(ui.available_width(), query_h), |ui| {
            w::render_code_view_output(
                ui,
                &mut state.graphql.query,
                CodeView {
                    id_salt: "http_graphql_query",
                    syntax: Syntax::GraphQl,
                    wrap: true,
                    hint: "query {\n  users { id name }\n}",
                    search: "",
                },
            )
        })
        .inner;
    let id = out.response.response.id;
    let focused = out.response.response.has_focus();
    let cursor_char = out
        .cursor_range
        .map(|r| r.primary.index.0)
        .unwrap_or_else(|| state.graphql.query.chars().count());
    let cursor_byte = byte_of_char(&state.graphql.query, cursor_char);

    // ── Popup completion ──
    let g = &mut state.graphql_ui;
    match key {
        Some(PopupKey::Down) => {
            if let Some(p) = g.popup.as_mut() {
                p.selected = (p.selected + 1).min(p.items.len().saturating_sub(1));
            }
        }
        Some(PopupKey::Up) => {
            if let Some(p) = g.popup.as_mut() {
                p.selected = p.selected.saturating_sub(1);
            }
        }
        Some(PopupKey::Close) => g.popup = None,
        Some(PopupKey::Apply) | None => {}
    }
    let mut apply: Option<(Range<usize>, String)> = None;
    if key == Some(PopupKey::Apply)
        && let Some(p) = g.popup.take()
        && let Some(item) = p.items.get(p.selected)
    {
        apply = Some((p.replace.clone(), item.insert.clone()));
    }

    if apply.is_none() {
        if !focused && !g.popup_hovered {
            g.popup = None;
        } else if let Some(schema) = g.schema.clone() {
            let changed = out.response.response.changed();
            let reopen = force_open || (focused && changed && typed_trigger);
            // Spasi, backspace, atau tanda baca lain menutup popup.
            if changed && !reopen {
                g.popup = None;
            }
            if reopen || g.popup.is_some() {
                let c = complete::complete(&schema, &state.graphql.query, cursor_byte);
                let selected = g.popup.as_ref().map(|p| p.selected).unwrap_or(0);
                if (reopen || g.popup.is_some()) && !c.items.is_empty() {
                    g.popup = Some(CompletionPopup {
                        selected: selected.min(c.items.len() - 1),
                        items: c.items,
                        replace: c.replace,
                    });
                } else {
                    g.popup = None;
                }
            }
        } else {
            g.popup = None;
        }
    }

    // Gambar popup di bawah kursor.
    g.popup_hovered = false;
    if let Some(popup) = g.popup.clone() {
        let rect = out
            .galley
            .pos_from_cursor(egui::text::CCursor::new(cursor_char))
            .translate(out.galley_pos.to_vec2());
        let mut clicked: Option<usize> = None;
        let area = egui::Area::new(id.with("graphql_completion"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.left_bottom())
            .constrain(true)
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(POPUP_WIDTH);
                    egui::ScrollArea::vertical()
                        .max_height(POPUP_MAX_HEIGHT)
                        .auto_shrink([true, true])
                        .show(ui, |ui| {
                            for (i, item) in popup.items.iter().enumerate() {
                                let resp = popup_row(ui, item, i == popup.selected);
                                if i == popup.selected && key.is_some() {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    clicked = Some(i);
                                }
                            }
                        });
                });
            });
        g.popup_hovered = area.response.hovered();
        if let Some(i) = clicked
            && let Some(item) = popup.items.get(i)
        {
            apply = Some((popup.replace.clone(), item.insert.clone()));
            g.popup = None;
        }
    }

    let mut st = out.state.clone();
    if let Some((range, insert)) = apply {
        let pos = apply_completion(&mut state.graphql.query, range, &insert);
        set_cursor(&ctx, id, st.clone(), pos);
        st = egui::text_edit::TextEditState::load(&ctx, id).unwrap_or(st);
    }

    // ── Pemisah yang bisa diseret ──
    let (sep_rect, sep) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), tokens::SPACE_SM),
        egui::Sense::drag(),
    );
    if sep.hovered() || sep.dragged() {
        ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if sep.dragged() && usable > 0.0 {
        let next = ratio - sep.drag_delta().y / usable;
        state.graphql_ui.variables_ratio = next.clamp(0.15, 0.7);
    }
    ui.painter().hline(
        sep_rect.x_range(),
        sep_rect.center().y,
        egui::Stroke::new(1.0, style::nav_border(&ctx)),
    );

    // ── Variables ──
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} Variables",
                egui_icons::icons::ICON_DATA_OBJECT.codepoint
            ))
            .size(tokens::TEXT_SMALL)
            .strong(),
        );
        if !state.graphql.variables.trim().is_empty() {
            match crate::http_client::json_error(&state.graphql.variables) {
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
    });
    ui.allocate_ui(egui::vec2(ui.available_width(), vars_h), |ui| {
        w::render_code_view(
            ui,
            &mut state.graphql.variables,
            CodeView {
                id_salt: "http_graphql_variables",
                syntax: Syntax::Json,
                wrap: true,
                hint: "{\n  \"id\": 1\n}",
                search: "",
            },
        );
    });

    Some(EditorInfo {
        id,
        state: st,
        cursor_char,
    })
}

/// Satu baris popup: label (monospace) dan detail tipe.
fn popup_row(ui: &mut egui::Ui, item: &CompletionItem, selected: bool) -> egui::Response {
    let text = egui::RichText::new(&item.label).family(egui::FontFamily::Monospace);
    let resp = ui
        .add(egui::Button::selectable(selected, text).min_size(egui::vec2(POPUP_WIDTH - 16.0, 0.0)))
        .on_hover_text(item.detail.as_str());
    if !item.detail.is_empty() {
        ui.label(
            egui::RichText::new(&item.detail)
                .size(tokens::TEXT_CAPTION)
                .color(style::tone_color(ui.ctx(), Tone::Muted)),
        );
    }
    resp
}

/// Urutan tipe di explorer: tipe root dulu, lalu sisanya menurut nama.
fn explorer_types<'a>(schema: &'a GqlSchema, filter: &str) -> Vec<&'a crate::graphql::GqlType> {
    let roots: Vec<&str> = [
        schema.query_type.as_deref(),
        schema.mutation_type.as_deref(),
        schema.subscription_type.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let f = filter.trim().to_ascii_lowercase();
    let matches = |t: &crate::graphql::GqlType| {
        f.is_empty()
            || t.name.to_ascii_lowercase().contains(&f)
            || t.fields
                .iter()
                .any(|x| x.name.to_ascii_lowercase().contains(&f))
    };
    let mut out: Vec<&crate::graphql::GqlType> = roots
        .iter()
        .filter_map(|r| schema.types.get(*r))
        .filter(|t| matches(t))
        .collect();
    out.extend(
        schema
            .user_types()
            .filter(|t| !roots.contains(&t.name.as_str()) && matches(t)),
    );
    out
}

/// Panel Schema Explorer. Mengembalikan nama field yang diklik.
fn render_explorer(ui: &mut egui::Ui, state: &mut HttpClientState) -> Option<String> {
    let schema = state.graphql_ui.schema.clone()?;
    let ctx = ui.ctx().clone();
    let mut picked = None;
    ui.vertical(|ui| {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(
                egui_icons::icons::ICON_SEARCH.codepoint,
            ));
            ui.add(
                egui::TextEdit::singleline(&mut state.graphql_ui.explorer_filter)
                    .hint_text("Filter types and fields")
                    .desired_width(f32::INFINITY),
            );
        });
        ui.add_space(tokens::SPACE_XS);
        let filter = state.graphql_ui.explorer_filter.clone();
        egui::ScrollArea::vertical()
            .id_salt("http_graphql_explorer")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let types = explorer_types(&schema, &filter);
                if types.is_empty() {
                    ui.label(
                        egui::RichText::new("No matching types")
                            .size(tokens::TEXT_CAPTION)
                            .color(style::tone_color(&ctx, Tone::Muted)),
                    );
                }
                for t in types {
                    let kind = match t.kind {
                        GqlKind::Object => "type",
                        GqlKind::Interface => "interface",
                        GqlKind::Union => "union",
                        GqlKind::Enum => "enum",
                        GqlKind::InputObject => "input",
                        GqlKind::Scalar => "scalar",
                    };
                    egui::CollapsingHeader::new(
                        egui::RichText::new(format!("{} {kind}", t.name))
                            .family(egui::FontFamily::Monospace)
                            .size(tokens::TEXT_SMALL),
                    )
                    .id_salt(("http_graphql_type", t.name.as_str()))
                    .default_open(!filter.trim().is_empty())
                    .show(ui, |ui| {
                        if !t.description.is_empty() {
                            ui.label(
                                egui::RichText::new(&t.description)
                                    .size(tokens::TEXT_CAPTION)
                                    .color(style::tone_color(&ctx, Tone::Muted)),
                            );
                        }
                        for f in &t.fields {
                            ui.horizontal(|ui| {
                                let mut label = egui::RichText::new(&f.name)
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_SMALL);
                                if f.deprecated {
                                    label = label.strikethrough();
                                }
                                let resp = ui.add(egui::Button::new(label).frame(false));
                                let resp = if f.description.is_empty() {
                                    resp.on_hover_text("Insert at the cursor")
                                } else {
                                    resp.on_hover_text(f.description.as_str())
                                };
                                if resp.clicked() {
                                    picked = Some(f.name.clone());
                                }
                                ui.label(
                                    egui::RichText::new(f.ty.display())
                                        .size(tokens::TEXT_CAPTION)
                                        .color(style::tone_color(&ctx, Tone::Muted)),
                                );
                            });
                        }
                        for a in &t.input_fields {
                            ui.label(
                                egui::RichText::new(format!("{}: {}", a.name, a.ty.display()))
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_CAPTION),
                            );
                        }
                        if !t.enum_values.is_empty() {
                            ui.label(
                                egui::RichText::new(t.enum_values.join(" | "))
                                    .family(egui::FontFamily::Monospace)
                                    .size(tokens::TEXT_CAPTION),
                            );
                        }
                        if !t.possible_types.is_empty() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Possible types: {}",
                                    t.possible_types.join(", ")
                                ))
                                .size(tokens::TEXT_CAPTION)
                                .color(style::tone_color(&ctx, Tone::Muted)),
                            );
                        }
                    });
                }
            });
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_completion_replaces_prefix() {
        let mut text = "{ us }".to_string();
        let pos = apply_completion(&mut text, 2..4, "user { }");
        assert_eq!(text, "{ user { } }");
        // Kursor di dalam kurung kurawal baru.
        assert_eq!(pos, "{ user { ".chars().count());

        let mut text = "{ user { na".to_string();
        let pos = apply_completion(&mut text, 9..11, "name");
        assert_eq!(text, "{ user { name");
        assert_eq!(pos, text.chars().count());

        // Rentang di luar teks dijepit, tidak panik.
        let mut text = "é".to_string();
        let pos = apply_completion(&mut text, 1..99, "x");
        assert_eq!(text, "x");
        assert_eq!(pos, 1);
    }

    #[test]
    fn stale_schema_result_is_dropped() {
        let mut state = HttpClientState {
            url: "https://a.test/graphql".into(),
            ..Default::default()
        };
        state.graphql_ui.schema_url = state.url.clone();
        state.url = "https://b.test/graphql".into();
        apply_schema_result(&mut state, Ok(GqlSchema::default()));
        assert!(state.graphql_ui.schema.is_none());
        assert!(state.graphql_ui.fetching.is_none());

        // URL sama: skema dipakai; error dilaporkan apa adanya.
        state.graphql_ui.schema_url = state.url.clone();
        apply_schema_result(&mut state, Ok(GqlSchema::default()));
        assert!(state.graphql_ui.schema.is_some());
        apply_schema_result(
            &mut state,
            Err("Schema not available: introspection disabled".into()),
        );
        assert!(state.graphql_ui.schema.is_none());
        assert_eq!(
            state.graphql_ui.schema_error.as_deref(),
            Some("Schema not available: introspection disabled")
        );
    }

    #[test]
    fn explorer_lists_root_types_first() {
        let schema = crate::graphql::parse_introspection(
            r#"{"data":{"__schema":{"queryType":{"name":"Query"},"mutationType":null,"subscriptionType":null,"types":[
                {"kind":"OBJECT","name":"Alpha","fields":[{"name":"id","args":[],"type":{"kind":"SCALAR","name":"ID"}}]},
                {"kind":"OBJECT","name":"Query","fields":[{"name":"alpha","args":[],"type":{"kind":"OBJECT","name":"Alpha"}}]},
                {"kind":"SCALAR","name":"ID"}
            ]}}}"#,
        )
        .unwrap();
        let names: Vec<&str> = explorer_types(&schema, "")
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, vec!["Query", "Alpha", "ID"]);
        let names: Vec<&str> = explorer_types(&schema, "alp")
            .iter()
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(names, vec!["Query", "Alpha"]);
    }
}
