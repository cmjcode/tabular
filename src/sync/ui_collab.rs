//! Collaboration panel UI — shows rooms, members, and presence.
//!
//! Renders as a floating panel or a sidebar section when user is in collab mode.

use super::{CollabRoom, crdt_editor};
use crate::window_egui::Tabular;
use crate::window_egui::style::WindowFit as _;
use eframe::egui;

/// Render the collab panel (call from sidebar or floating window)
pub fn render_collab_panel(tabular: &mut Tabular, ctx: &egui::Context) {
    if !tabular.show_collab_panel {
        return;
    }

    crate::window_egui::style::render_modal_backdrop(
        ctx,
        "collab_panel_backdrop",
        tabular.show_collab_panel,
    );

    let mut close_dialog = false;
    egui::Window::new("☁  Collaboration")
        .id(egui::Id::new("collab_panel"))
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .collapsible(false)
        .resizable(true)
        .title_bar(false)
        .frame(crate::window_egui::style::modal_window_frame(ctx))
        .min_width(crate::window_egui::style::fit_width(ctx, 320.0))
        .default_width(360.0)
        .show_fit(ctx, |ui| {
            crate::window_egui::style::render_modal_header(
                ui,
                "☁  Collaboration",
                &mut close_dialog,
            );
            ui.add_space(8.0);
            render_collab_content(tabular, ui);
        });

    if close_dialog || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        tabular.show_collab_panel = false;
    }
}

pub fn render_collab_content(tabular: &mut Tabular, ui: &mut egui::Ui) {
    let session_expired = if let Some(err) = &tabular.sync_login_error {
        err.contains("401") || err.contains("Unauthorized") || err.contains("Session expired")
    } else {
        false
    };

    if tabular.sync_account.is_none() || session_expired {
        ui.add_space(4.0);
        ui.group(|ui| {
            if session_expired {
                ui.label(
                    egui::RichText::new("⚠️ Sesi Telah Berakhir (401)")
                        .small()
                        .strong()
                        .color(egui::Color32::from_rgb(255, 170, 0)),
                );
                ui.label(
                    egui::RichText::new(
                        "Your session has expired. Sign in again to continue collaborating.",
                    )
                    .small()
                    .weak(),
                );
            } else {
                ui.label(egui::RichText::new("Not signed in").small().strong());
                ui.label(
                    egui::RichText::new("Sign in to your Tabular account to use collaboration.")
                        .small()
                        .weak(),
                );
            }
            ui.add_space(6.0);
            if ui
                .add(crate::window_egui::style::btn_primary_ctx(
                    ui.ctx(),
                    "🔑 Login Kembali",
                ))
                .clicked()
            {
                tabular.sync_login_pending = true;
                tabular.sync_login_error = None;
                tabular.sync_auth_receiver = Some(crate::sync::auth::start_oauth_flow(
                    &tabular.sync_server_url,
                    crate::sync::auth::OAuthProvider::Google,
                ));
            }
        });
        ui.add_space(4.0);
        return;
    }

    // ── Current session card ─────────────────────────────────────────────
    let mut disconnect_requested = false;
    if let Some(crdt) = &tabular.crdt_state {
        let room_id = crdt.room_id.clone();
        let peers = crdt.peers.clone();

        ui.group(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("●")
                        .color(egui::Color32::from_rgb(72, 199, 116))
                        .small(),
                );
                ui.label(
                    egui::RichText::new(format!("Room: {}", room_id))
                        .small()
                        .strong(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(crate::window_egui::style::btn_danger_ctx(ui.ctx(), "Leave"))
                        .clicked()
                    {
                        disconnect_requested = true;
                    }
                });
            });

            if !peers.is_empty() {
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Members:").small().weak());
                    for peer in &peers {
                        let dot = egui::RichText::new("●").color(peer.color).small();
                        ui.label(dot);
                        ui.label(egui::RichText::new(&peer.display_name).small());
                    }
                });
            }
        });
        ui.add_space(6.0);
    }

    if disconnect_requested {
        if let Some(crdt) = &tabular.crdt_state {
            crdt.disconnect();
        }
        tabular.crdt_state = None;
    }

    // ── Create & Refresh room row ───────────────────────────────────────
    ui.horizontal(|ui| {
        let metrics =
            crate::window_egui::device_profile::DeviceUiMetrics::compute(ui.ctx(), tabular.ui_mode);
        let row_h = if metrics.is_touch { 38.0 } else { 28.0 };
        let btn_w = if metrics.is_touch { 38.0 } else { 28.0 };
        let refresh_w = if metrics.is_touch { 38.0 } else { 28.0 };

        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding = egui::vec2(2.0, 2.0);
        ui.spacing_mut().interact_size.y = row_h;

        let total_avail = (ui.available_width() - 8.0).max(60.0);
        let spacing_total = ui.spacing().item_spacing.x * 2.0;
        let input_w = (total_avail - btn_w - refresh_w - spacing_total).max(40.0);

        crate::window_egui::style::render_text_field(
            ui,
            egui::TextEdit::singleline(&mut tabular.new_collab_room_name).hint_text("Room name…"),
            input_w,
            None,
        );

        let can_create = !tabular.new_collab_room_name.trim().is_empty();
        let create_btn = egui::Button::new(
            egui::RichText::new("+")
                .size(if metrics.is_touch { 18.0 } else { 14.0 })
                .strong(),
        )
        .min_size(egui::vec2(btn_w, row_h))
        .corner_radius(egui::CornerRadius::same(5));

        let create_resp = ui.add_enabled(can_create, create_btn);
        let create_resp = if can_create {
            create_resp.on_hover_text("Create room")
        } else {
            create_resp.on_hover_text("Enter a room name first")
        };
        if create_resp.clicked() {
            create_room(tabular);
        }

        let refresh_btn = egui::Button::new(egui::RichText::new("🔄").size(if metrics.is_touch {
            16.0
        } else {
            13.0
        }))
        .min_size(egui::vec2(refresh_w, row_h))
        .corner_radius(egui::CornerRadius::same(5));

        if ui
            .add(refresh_btn)
            .on_hover_text("Refresh room list")
            .clicked()
        {
            refresh_rooms(tabular);
        }
    });

    ui.add_space(6.0);

    // ── Room list ─────────────────────────────────────────────────────────
    if tabular.collab_rooms.is_empty() {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("No rooms yet. Create one to start collaborating.")
                .small()
                .weak(),
        );
    } else {
        let rooms = tabular.collab_rooms.clone();
        for room in &rooms {
            ui.group(|ui| {
                let metrics = crate::window_egui::device_profile::DeviceUiMetrics::compute(
                    ui.ctx(),
                    tabular.ui_mode,
                );
                let del_size = if metrics.is_touch {
                    egui::vec2(26.0, 26.0)
                } else {
                    egui::vec2(18.0, 18.0)
                };
                let join_h = if metrics.is_touch { 28.0 } else { 20.0 };

                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&room.name).small().strong());

                    let is_current = tabular
                        .crdt_state
                        .as_ref()
                        .map(|c| c.room_id == room.id)
                        .unwrap_or(false);

                    let status_w = if is_current { 80.0 } else { 48.0 };
                    let space = (ui.available_width() - del_size.x - status_w - 8.0).max(0.0);
                    ui.add_space(space);

                    if is_current {
                        ui.label(
                            egui::RichText::new("● Connected")
                                .color(egui::Color32::from_rgb(72, 199, 116))
                                .small(),
                        );
                    } else if ui
                        .add_sized(
                            [44.0, join_h],
                            egui::Button::new(
                                egui::RichText::new("Join").size(if metrics.is_touch {
                                    13.0
                                } else {
                                    11.0
                                }),
                            ),
                        )
                        .clicked()
                    {
                        join_room(tabular, room);
                    }

                    if ui
                        .add_sized(
                            del_size,
                            egui::Button::new(egui::RichText::new("🗑").size(if metrics.is_touch {
                                14.0
                            } else {
                                11.0
                            }))
                            .frame(false),
                        )
                        .on_hover_text("Delete room")
                        .clicked()
                    {
                        delete_room(tabular, &room.id);
                    }
                });
                if let Some(desc) = &room.description
                    && !desc.is_empty()
                {
                    ui.label(egui::RichText::new(desc).small().weak());
                }
            });
            ui.add_space(2.0);
        }
    }
}

/// Inline sidebar section for collab — accordion version without vertical guide line
pub fn render_sidebar_collab_section(tabular: &mut Tabular, ui: &mut egui::Ui) {
    ui.add_space(2.0);

    let session_expired = if let Some(err) = &tabular.sync_login_error {
        err.contains("401") || err.contains("Unauthorized") || err.contains("Session expired")
    } else {
        false
    };

    let header_title = if session_expired {
        "☁ Collaboration (⚠️ Sesi Expired)".to_string()
    } else if let Some(crdt) = &tabular.crdt_state {
        format!("☁ Collaboration (● {})", crdt.room_id)
    } else {
        "☁ Collaboration".to_string()
    };

    let header_text = if session_expired {
        egui::RichText::new(header_title)
            .strong()
            .size(12.0)
            .color(egui::Color32::from_rgb(255, 170, 0))
    } else {
        egui::RichText::new(header_title).strong().size(12.0)
    };

    let id = ui.make_persistent_id("sidebar_collab_accordion");
    let state = egui::collapsing_header::CollapsingState::load_with_default_open(
        ui.ctx(),
        id,
        session_expired,
    );
    let is_open_before = state.is_open();

    let header_res = state
        .show_header(ui, |ui| {
            ui.label(header_text);
        })
        .body_unindented(|ui| {
            ui.add_space(4.0);
            render_collab_content(tabular, ui);
            ui.add_space(4.0);
        });

    if header_res.0.clicked() && !is_open_before {
        refresh_rooms(tabular);
    }
}

// ─── Actions ──────────────────────────────────────────────────────────────────

pub fn join_room(tabular: &mut Tabular, room: &CollabRoom) {
    let account = match &tabular.sync_account {
        Some(a) => a.clone(),
        None => return,
    };

    // Disconnect from current room if any
    if let Some(old) = &tabular.crdt_state {
        old.disconnect();
    }

    let display_name = account
        .display_name
        .clone()
        .unwrap_or_else(|| account.email.clone());

    let crdt_state = crdt_editor::connect_to_room(
        room.id.clone(),
        tabular.sync_server_url.clone(),
        account.access_token.clone(),
        display_name,
    );

    tabular.crdt_state = Some(crdt_state);
    tabular.toasts.info(format!("Joined room: {}", room.name));
}

fn create_room(tabular: &mut Tabular) {
    let name = tabular.new_collab_room_name.trim().to_string();
    log::debug!("[collab] create_room clicked, name='{}'", name);
    if name.is_empty() {
        tabular.toasts.warning("Room name must not be empty");
        return;
    }

    let account = match &tabular.sync_account {
        Some(a) => a.clone(),
        None => {
            log::warn!("[collab] create_room: sync_account is None, aborting");
            tabular.toasts.warning("Please sign in first");
            return;
        }
    };

    let token = account.access_token.clone();
    let server = tabular.sync_server_url.clone();
    let (tx, rx) = std::sync::mpsc::channel();

    let name_clone = name.clone();
    super::spawn_async(async move {
        let client = super::api_client::ApiClient::new(&server);
        let result = client.create_room(&token, &name_clone, None).await;
        let _ = tx.send(result);
    });

    tabular.new_collab_room_name.clear();
    tabular.collab_room_create_receiver = Some(rx);
}

pub fn delete_room(tabular: &mut Tabular, room_id: &str) {
    let account = match &tabular.sync_account {
        Some(a) => a.clone(),
        None => return,
    };

    let token = account.access_token.clone();
    let server = tabular.sync_server_url.clone();
    let (tx, rx) = std::sync::mpsc::channel();

    let room_id_clone = room_id.to_string();
    super::spawn_async(async move {
        let client = super::api_client::ApiClient::new(&server);
        let result = client
            .delete_room(&token, &room_id_clone)
            .await
            .map(|_| room_id_clone);
        let _ = tx.send(result);
    });

    tabular.collab_room_delete_receiver = Some(rx);
}

pub fn refresh_rooms(tabular: &mut Tabular) {
    let account = match &tabular.sync_account {
        Some(a) => a.clone(),
        None => return,
    };

    let token = account.access_token.clone();
    let server = tabular.sync_server_url.clone();
    let (tx, rx) = std::sync::mpsc::channel();

    super::spawn_async(async move {
        let client = super::api_client::ApiClient::new(&server);
        let result = client.list_rooms(&token).await;
        let _ = tx.send(result);
    });

    tabular.collab_rooms_receiver = Some(rx);
}
