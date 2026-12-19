//! Tab Redis Pub/Sub Monitor. State tampilan ada di
//! `QueryTab::redis_pubsub_state`; koneksi langganan (`PubSubHandle`) di
//! `Tabular::redis_pubsub` per id tab, sehingga menutup tab men-drop handle
//! (lihat [`pump`]) dan task berhenti.
//!
//! Semua panggilan jaringan berjalan di latar (`spawn_then`); render hanya
//! membaca state dan mencatat aksi.

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::redis_pubsub::{MessageRing, PubSubCommand, PubSubEvent};

const TAB_TITLE: &str = "Pub/Sub";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum PubSubStatus {
    #[default]
    Connecting,
    Connected,
    Disconnected(String),
}

#[derive(Clone, Debug, Default)]
pub struct RedisPubSubState {
    pub connection_id: i64,
    pub keyspace: String,
    pub ring: MessageRing,
    /// Salinan saat Pause: tampilan berhenti, buffer tetap terisi.
    pub frozen: Option<MessageRing>,
    pub channels: Vec<String>,
    pub patterns: Vec<String>,
    /// Isian channel atau pola (pola bila memuat `*`, `?` atau `[`).
    pub input: String,
    pub status: PubSubStatus,
    pub filter: String,
    /// Indeks pesan (di ring yang tampil) yang payload lengkapnya dibuka.
    pub selected: Option<usize>,
    pub publish_channel: String,
    pub publish_message: String,
    pub publish_in_flight: bool,
    /// PUBLISH menunggu konfirmasi Safety mode.
    pub publish_confirm: Option<String>,
    pub notice: Option<(Tone, String)>,
}

/// Isian langganan (nama dipisah spasi): pola glob (`*`, `?`, `[`) lewat
/// `PSUBSCRIBE`, nama lain lewat `SUBSCRIBE`.
pub fn subscribe_commands(input: &str) -> Vec<PubSubCommand> {
    let (patterns, channels): (Vec<String>, Vec<String>) = input
        .split_whitespace()
        .map(str::to_string)
        .partition(|n| n.contains(['*', '?', '[']));
    let mut out = Vec::new();
    if !channels.is_empty() {
        out.push(PubSubCommand::Subscribe(channels));
    }
    if !patterns.is_empty() {
        out.push(PubSubCommand::PSubscribe(patterns));
    }
    out
}

/// Pesan yang cocok dengan filter (channel atau payload, tanpa beda huruf).
pub fn message_matches(m: &crate::redis_pubsub::PubSubMessage, filter: &str) -> bool {
    let f = filter.trim().to_lowercase();
    f.is_empty() || m.channel.to_lowercase().contains(&f) || m.payload.to_lowercase().contains(&f)
}

fn state_by_tab(t: &mut Tabular, tab_id: usize) -> Option<&mut RedisPubSubState> {
    t.query_tabs
        .iter_mut()
        .find(|tab| tab.id == tab_id)
        .and_then(|tab| tab.redis_pubsub_state.as_mut())
}

/// Buka tab monitor untuk koneksi Redis `connection_id`.
pub(crate) fn open_tab(t: &mut Tabular, connection_id: i64, keyspace: String) {
    let name = t
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .map(|c| c.name.clone())
        .unwrap_or_default();
    let title = if name.is_empty() {
        TAB_TITLE.to_string()
    } else {
        format!("{TAB_TITLE}: {name}")
    };
    crate::editor::create_new_tab(t, title, String::new());
    let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) else {
        return;
    };
    tab.connection_id = Some(connection_id);
    tab.redis_pubsub_state = Some(RedisPubSubState {
        connection_id,
        keyspace,
        ..Default::default()
    });
    let tab_id = tab.id;
    connect(t, tab_id);
}

/// Buka koneksi langganan (juga untuk Reconnect). Langganan yang tercatat
/// di state dipasang ulang.
fn connect(t: &mut Tabular, tab_id: usize) {
    let Some(state) = state_by_tab(t, tab_id) else {
        return;
    };
    let (connection_id, keyspace) = (state.connection_id, state.keyspace.clone());
    state.status = PubSubStatus::Connecting;
    t.redis_pubsub.remove(&tab_id);
    let Some(connection) = t
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .cloned()
    else {
        if let Some(state) = state_by_tab(t, tab_id) {
            state.status =
                PubSubStatus::Disconnected(format!("Redis connection {connection_id} not found"));
        }
        return;
    };
    t.spawn_then(
        async move { crate::driver_redis::open_redis_client(&connection, &keyspace).await },
        move |t, result| {
            let Some(state) = state_by_tab(t, tab_id) else {
                return;
            };
            match result {
                Ok(client) => {
                    let ctx = t.egui_ctx.clone();
                    let handle = crate::redis_pubsub::start(client, move || {
                        if let Some(ctx) = &ctx {
                            ctx.request_repaint();
                        }
                    });
                    let Some(state) = state_by_tab(t, tab_id) else {
                        return;
                    };
                    if !state.channels.is_empty() {
                        handle.send(PubSubCommand::Subscribe(state.channels.clone()));
                    }
                    if !state.patterns.is_empty() {
                        handle.send(PubSubCommand::PSubscribe(state.patterns.clone()));
                    }
                    t.redis_pubsub.insert(tab_id, handle);
                }
                Err(error) => state.status = PubSubStatus::Disconnected(error),
            }
        },
    );
}

/// Dipanggil setiap frame: salurkan event ke state tab, dan lepas handle
/// yang tab-nya sudah ditutup (drop = task berhenti, koneksi lepas).
pub(crate) fn pump(t: &mut Tabular) {
    if t.redis_pubsub.is_empty() {
        return;
    }
    let open: std::collections::HashSet<usize> = t
        .query_tabs
        .iter()
        .filter(|q| q.redis_pubsub_state.is_some())
        .map(|q| q.id)
        .collect();
    t.redis_pubsub.retain(|id, _| open.contains(id));
    let mut finished = Vec::new();
    for (tab_id, handle) in &t.redis_pubsub {
        let events: Vec<PubSubEvent> = handle.events.try_iter().collect();
        if events.is_empty() {
            continue;
        }
        let Some(state) = t
            .query_tabs
            .iter_mut()
            .find(|q| q.id == *tab_id)
            .and_then(|q| q.redis_pubsub_state.as_mut())
        else {
            continue;
        };
        for event in events {
            match event {
                PubSubEvent::Message(m) => state.ring.push(m),
                PubSubEvent::Subscribed { channels, patterns } => {
                    state.status = PubSubStatus::Connected;
                    state.channels = channels;
                    state.patterns = patterns;
                }
                PubSubEvent::Disconnected(reason) => {
                    state.status = PubSubStatus::Disconnected(reason);
                    finished.push(*tab_id);
                }
            }
        }
    }
    for tab_id in finished {
        t.redis_pubsub.remove(&tab_id);
    }
}

/// Aksi dari render, diproses setelahnya dengan `&mut Tabular` penuh.
enum Action {
    Send(PubSubCommand),
    Reconnect,
    Publish { confirmed: bool },
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) else {
        return;
    };
    let tab_id = tab.id;
    let Some(state) = tab.redis_pubsub_state.as_mut() else {
        return;
    };
    let mut actions = Vec::new();
    render(ui, state, &mut actions);
    for action in actions {
        match action {
            Action::Send(command) => {
                let sent = t
                    .redis_pubsub
                    .get(&tab_id)
                    .is_some_and(|handle| handle.send(command));
                if !sent && let Some(state) = state_by_tab(t, tab_id) {
                    state.notice = Some((Tone::Warning, "Not connected".to_string()));
                }
            }
            Action::Reconnect => connect(t, tab_id),
            Action::Publish { confirmed } => publish(t, tab_id, confirmed),
        }
    }
}

fn publish(t: &mut Tabular, tab_id: usize, confirmed: bool) {
    let Some(state) = state_by_tab(t, tab_id) else {
        return;
    };
    let (connection_id, keyspace) = (state.connection_id, state.keyspace.clone());
    let (channel, message) = (state.publish_channel.clone(), state.publish_message.clone());
    if channel.trim().is_empty() {
        return;
    }
    let mode = t.connection_safety_mode(connection_id);
    let Some(connection) = t
        .connections
        .iter()
        .find(|c| c.id == Some(connection_id))
        .cloned()
    else {
        return;
    };
    if let Some(state) = state_by_tab(t, tab_id) {
        state.publish_in_flight = true;
        state.notice = None;
    }
    t.spawn_then(
        async move {
            crate::driver_redis::publish_redis_message(
                &connection,
                &keyspace,
                &channel,
                &message,
                mode,
                confirmed,
            )
            .await
        },
        move |t, result| {
            let Some(state) = state_by_tab(t, tab_id) else {
                return;
            };
            state.publish_in_flight = false;
            match result {
                Ok(receivers) => {
                    state.notice = Some((
                        Tone::Success,
                        format!("Published to {receivers} subscriber(s)"),
                    ));
                    state.publish_message.clear();
                }
                Err(e) if e == crate::redis_ops::NEEDS_CONFIRMATION => {
                    state.publish_confirm = Some(format!(
                        "This connection asks before every change. Publish to \"{}\"?",
                        state.publish_channel
                    ));
                }
                Err(e) => state.notice = Some((Tone::Danger, e)),
            }
        },
    );
}

fn render(ui: &mut egui::Ui, state: &mut RedisPubSubState, actions: &mut Vec<Action>) {
    let connected = state.status == PubSubStatus::Connected;
    ui.horizontal(|ui| {
        let (tone, label) = match &state.status {
            PubSubStatus::Connecting => (Tone::Muted, "Connecting…".to_string()),
            PubSubStatus::Connected => (Tone::Success, "Connected".to_string()),
            PubSubStatus::Disconnected(reason) => (Tone::Danger, format!("Disconnected: {reason}")),
        };
        ui.label(egui::RichText::new(label).color(style::tone_color(ui.ctx(), tone)));
        if matches!(state.status, PubSubStatus::Disconnected(_)) && ui.button("Reconnect").clicked()
        {
            actions.push(Action::Reconnect);
        }
        ui.separator();
        ui.add_enabled(
            connected,
            egui::TextEdit::singleline(&mut state.input)
                .hint_text("channel or pattern (news.*)")
                .desired_width(220.0),
        );
        let submit = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let clicked = ui
            .add_enabled(connected, egui::Button::new("Subscribe"))
            .clicked();
        if clicked || (submit && connected && !state.input.trim().is_empty()) {
            let commands = subscribe_commands(&state.input);
            if !commands.is_empty() {
                actions.extend(commands.into_iter().map(Action::Send));
                state.input.clear();
            }
        }
    });
    // Chip langganan aktif: klik = berhenti berlangganan.
    if !state.channels.is_empty() || !state.patterns.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for channel in &state.channels {
                if ui
                    .button(format!("{channel} {}", icons::ICON_CLOSE.codepoint))
                    .on_hover_text("Unsubscribe")
                    .clicked()
                {
                    actions.push(Action::Send(PubSubCommand::Unsubscribe(vec![
                        channel.clone(),
                    ])));
                }
            }
            for pattern in &state.patterns {
                if ui
                    .button(format!("{pattern} {}", icons::ICON_CLOSE.codepoint))
                    .on_hover_text("Unsubscribe from pattern")
                    .clicked()
                {
                    actions.push(Action::Send(PubSubCommand::PUnsubscribe(vec![
                        pattern.clone(),
                    ])));
                }
            }
        });
    }
    ui.add_space(tokens::SPACE_XS);
    ui.horizontal(|ui| {
        let paused = state.frozen.is_some();
        if ui.button(if paused { "Resume" } else { "Pause" }).clicked() {
            state.frozen = if paused {
                None
            } else {
                Some(state.ring.clone())
            };
        }
        if ui.button("Clear").clicked() {
            state.ring.clear();
            state.frozen = state.frozen.as_ref().map(|_| MessageRing::default());
            state.selected = None;
        }
        style::render_search_field(ui, &mut state.filter, "Filter channel or payload", 240.0);
        ui.label(
            egui::RichText::new(format!(
                "{} messages (last {} kept)",
                state.ring.len(),
                crate::redis_pubsub::PUBSUB_BUFFER
            ))
            .size(tokens::TEXT_SMALL)
            .color(style::tone_color(ui.ctx(), Tone::Muted)),
        );
    });
    ui.separator();

    let shown = state.frozen.as_ref().unwrap_or(&state.ring);
    let rows: Vec<usize> = (0..shown.len())
        .rev()
        .filter(|i| {
            shown
                .get(*i)
                .is_some_and(|m| message_matches(m, &state.filter))
        })
        .collect();
    let mut select = None;
    let table_height = (ui.available_height() * 0.6).max(120.0);
    egui::ScrollArea::vertical()
        .id_salt("redis_pubsub_messages")
        .max_height(table_height)
        .auto_shrink([false, false])
        .show_rows(ui, 20.0, rows.len(), |ui, range| {
            egui::Grid::new("redis_pubsub_grid")
                .striped(true)
                .num_columns(3)
                .spacing([tokens::SPACE_LG, tokens::SPACE_XS])
                .show(ui, |ui| {
                    for &i in &rows[range] {
                        let Some(m) = shown.get(i) else {
                            continue;
                        };
                        ui.label(m.at.format("%H:%M:%S%.3f").to_string());
                        let channel = match &m.pattern {
                            Some(p) => format!("{} ({p})", m.channel),
                            None => m.channel.clone(),
                        };
                        ui.label(channel);
                        let preview: String = m.payload.chars().take(120).collect();
                        if ui
                            .selectable_label(state.selected == Some(i), preview)
                            .clicked()
                        {
                            select = Some(i);
                        }
                        ui.end_row();
                    }
                });
        });
    if let Some(i) = select {
        state.selected = Some(i);
    }
    if let Some(m) = state.selected.and_then(|i| shown.get(i)) {
        ui.separator();
        let text = serde_json::from_str::<serde_json::Value>(&m.payload)
            .ok()
            .and_then(|v| serde_json::to_string_pretty(&v).ok())
            .unwrap_or_else(|| m.payload.clone());
        let mut copy = false;
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Payload on {}", m.channel)).strong());
            if ui.button("Copy").clicked() {
                copy = true;
            }
        });
        if copy {
            ui.ctx().copy_text(m.payload.clone());
        }
        egui::ScrollArea::vertical()
            .id_salt("redis_pubsub_payload")
            .max_height(160.0)
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(egui::RichText::new(text).family(egui::FontFamily::Monospace))
                        .selectable(true),
                );
            });
    }

    ui.separator();
    ui.horizontal(|ui| {
        ui.label("Publish");
        ui.add(
            egui::TextEdit::singleline(&mut state.publish_channel)
                .hint_text("channel")
                .desired_width(160.0),
        );
        ui.add(
            egui::TextEdit::singleline(&mut state.publish_message)
                .hint_text("message")
                .desired_width(280.0),
        );
        if ui
            .add_enabled(
                !state.publish_in_flight && !state.publish_channel.trim().is_empty(),
                egui::Button::new("Publish"),
            )
            .clicked()
        {
            actions.push(Action::Publish { confirmed: false });
        }
    });
    if let Some((tone, text)) = &state.notice {
        ui.label(egui::RichText::new(text).color(style::tone_color(ui.ctx(), *tone)));
    }
    if let Some(body) = state.publish_confirm.clone() {
        match style::confirm_dialog_with(
            ui.ctx(),
            "redis_publish_confirm",
            &style::ConfirmSpec {
                title: "Publish message?",
                body: &body,
                action_label: "Publish",
                tone: style::ConfirmTone::Neutral,
                irreversible: false,
            },
        ) {
            style::ConfirmChoice::Pending => {}
            style::ConfirmChoice::Confirmed => {
                state.publish_confirm = None;
                actions.push(Action::Publish { confirmed: true });
            }
            style::ConfirmChoice::Cancelled => state.publish_confirm = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_input_picks_command() {
        let commands = subscribe_commands("news news.* alerts");
        assert_eq!(commands.len(), 2);
        assert!(matches!(&commands[0], PubSubCommand::Subscribe(v) if v == &["news", "alerts"]));
        assert!(matches!(&commands[1], PubSubCommand::PSubscribe(v) if v == &["news.*"]));
        assert!(subscribe_commands("   ").is_empty());
    }

    #[test]
    fn filter_matches_channel_or_payload() {
        let m = crate::redis_pubsub::PubSubMessage {
            at: chrono::Local::now(),
            channel: "Orders".into(),
            pattern: None,
            payload: "{\"id\":7}".into(),
        };
        assert!(message_matches(&m, "orders"));
        assert!(message_matches(&m, "\"id\""));
        assert!(!message_matches(&m, "users"));
        assert!(message_matches(&m, " "));
    }

    #[test]
    fn closing_the_tab_drops_the_subscription() {
        let mut t = Tabular::new();
        open_tab(&mut t, 42, "db0".into());
        let tab_id = t.query_tabs[t.active_tab_index].id;
        let client = redis::Client::open("redis://127.0.0.1:1/").expect("client");
        t.redis_pubsub
            .insert(tab_id, crate::redis_pubsub::start(client, || {}));
        if let Some(tab) = t.query_tabs.iter_mut().find(|q| q.id == tab_id) {
            tab.redis_pubsub_state = None;
        }
        pump(&mut t);
        assert!(t.redis_pubsub.is_empty());
    }
}
