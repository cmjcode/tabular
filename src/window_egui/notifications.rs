//! Centralized toast / notification system.
//!
//! Replaces the scattered `error_message` + `show_error_message` dialog pattern
//! (which was also misused for *success* messages) with a single, non-blocking,
//! auto-dismissing, stackable toast surface anchored to the bottom-right corner.
//!
//! Usage from anywhere on `Tabular`:
//! ```ignore
//! self.toasts.success("Connection saved");
//! self.toasts.error(format!("Query failed: {e}"));
//! ```
//! and once per frame in `update()`:
//! ```ignore
//! self.toasts.show(ctx);
//! ```

use eframe::egui;
use std::time::{Duration, Instant};

/// Maximum number of toasts kept on screen at once. Oldest non-error toasts are
/// evicted first so the stack never grows without bound.
const MAX_TOASTS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Success,
    Error,
    Warning,
    Info,
}

impl ToastKind {
    /// Ikon dari font ikon; sama untuk toast dan riwayat notifikasi.
    pub(crate) fn icon(self) -> &'static str {
        use egui_icons::icons;
        match self {
            ToastKind::Success => icons::ICON_CHECK_CIRCLE.codepoint,
            ToastKind::Error => icons::ICON_ALERT_CIRCLE.codepoint,
            ToastKind::Warning => icons::ICON_ALERT.codepoint,
            ToastKind::Info => icons::ICON_INFORMATION_OUTLINE.codepoint,
        }
    }

    pub(crate) fn tone(self) -> super::style::Tone {
        use super::style::Tone;
        match self {
            ToastKind::Success => Tone::Success,
            ToastKind::Error => Tone::Danger,
            ToastKind::Warning => Tone::Warning,
            ToastKind::Info => Tone::Info,
        }
    }

    /// Warna aksen mengikuti tema (lewat `style::Tone`).
    pub(crate) fn accent(self, ctx: &egui::Context) -> egui::Color32 {
        super::style::tone_color(ctx, self.tone())
    }

    /// Default time a toast stays before auto-dismissing. Errors are sticky so
    /// the user never misses a failure; everything else fades out.
    fn default_ttl(self) -> Option<Duration> {
        match self {
            ToastKind::Error => None,
            ToastKind::Warning => Some(Duration::from_secs(7)),
            _ => Some(Duration::from_secs(4)),
        }
    }
}

struct Toast {
    kind: ToastKind,
    message: String,
    created: Instant,
    ttl: Option<Duration>,
    /// iPad: berkas yang baru disimpan; notifikasinya mendapat tombol Share.
    share: Option<std::path::PathBuf>,
}

/// Berkas ekspor yang disebut `message`. Di desktop pengguna sudah memilih lokasinya.
fn exported_file(kind: ToastKind, message: &str) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "ios")]
    if matches!(kind, ToastKind::Success | ToastKind::Info) {
        return crate::platform_ios_dialogs::saved_file_in(message);
    }
    let _ = (kind, message);
    None
}

impl Toast {
    fn remaining(&self, now: Instant) -> Option<Duration> {
        self.ttl
            .map(|ttl| ttl.saturating_sub(now.saturating_duration_since(self.created)))
    }

    fn expired(&self, now: Instant) -> bool {
        self.remaining(now).is_some_and(|r| r.is_zero())
    }
}

/// Batas riwayat notifikasi yang disimpan selama sesi.
const HISTORY_CAP: usize = 200;
/// Pesan identik dalam jeda ini hanya dicatat sekali di riwayat (loop polling).
const HISTORY_DEDUP: Duration = Duration::from_secs(2);

/// Satu notifikasi di riwayat (Notifications di status bar).
#[derive(Clone, Debug)]
pub struct NotificationRecord {
    pub kind: ToastKind,
    pub message: String,
    pub at: std::time::SystemTime,
}

#[derive(Default)]
pub struct ToastManager {
    toasts: Vec<Toast>,
    /// Riwayat, terbaru di depan.
    history: std::collections::VecDeque<NotificationRecord>,
    unread: usize,
    last_recorded: Option<(ToastKind, String, Instant)>,
    /// Kunci pesan yang sudah pernah ditampilkan lewat `*_once` di sesi ini.
    reported_once: std::collections::HashSet<String>,
}

impl ToastManager {
    /// Pesan yang sedang tampil (untuk test).
    #[cfg(test)]
    pub fn messages(&self) -> Vec<&str> {
        self.toasts.iter().map(|t| t.message.as_str()).collect()
    }

    /// Riwayat notifikasi sesi ini, terbaru dulu.
    pub fn history(&self) -> impl Iterator<Item = &NotificationRecord> {
        self.history.iter()
    }

    /// Jumlah notifikasi yang belum dilihat di panel Notifications.
    pub fn unread(&self) -> usize {
        self.unread
    }

    pub fn mark_all_read(&mut self) {
        self.unread = 0;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.unread = 0;
    }

    fn record(&mut self, kind: ToastKind, message: &str) {
        let now = Instant::now();
        if let Some((k, m, at)) = &self.last_recorded
            && *k == kind
            && m == message
            && now.duration_since(*at) < HISTORY_DEDUP
        {
            return;
        }
        self.last_recorded = Some((kind, message.to_string(), now));
        self.history.push_front(NotificationRecord {
            kind,
            message: message.to_string(),
            at: std::time::SystemTime::now(),
        });
        self.history.truncate(HISTORY_CAP);
        self.unread = (self.unread + 1).min(HISTORY_CAP);
    }

    pub fn push(&mut self, kind: ToastKind, message: impl Into<String>) {
        let message = message.into();
        if message.trim().is_empty() {
            return;
        }
        self.record(kind, &message);
        // De-duplicate identical messages that are already visible (avoids
        // spamming the same error every frame from a polling loop).
        if self
            .toasts
            .iter()
            .any(|t| t.kind == kind && t.message == message)
        {
            return;
        }
        let share = exported_file(kind, &message);
        self.toasts.push(Toast {
            kind,
            message,
            created: Instant::now(),
            // Beri waktu untuk menekan Share.
            ttl: if share.is_some() {
                Some(Duration::from_secs(12))
            } else {
                kind.default_ttl()
            },
            share,
        });
        // Evict oldest dismissible toast(s) when over capacity.
        while self.toasts.len() > MAX_TOASTS {
            let idx = self
                .toasts
                .iter()
                .position(|t| t.ttl.is_some())
                .unwrap_or(0);
            self.toasts.remove(idx);
        }
    }

    pub fn success(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Success, message);
    }

    pub fn error(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Error, message);
    }

    pub fn warning(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Warning, message);
    }

    pub fn info(&mut self, message: impl Into<String>) {
        self.push(ToastKind::Info, message);
    }

    /// Error yang cukup ditampilkan sekali per sesi untuk `key` yang sama
    /// (mis. penulisan riwayat yang gagal setiap query). Selalu dicatat ke log.
    pub fn error_once(&mut self, key: &str, message: impl Into<String>) {
        let message = message.into();
        log::error!("[PERSIST] {key}: {message}");
        if self.reported_once.insert(key.to_string()) {
            self.push(ToastKind::Error, message);
        }
    }

    /// Seperti [`Self::error_once`] tetapi dengan tingkat peringatan.
    pub fn warning_once(&mut self, key: &str, message: impl Into<String>) {
        let message = message.into();
        log::warn!("[PERSIST] {key}: {message}");
        if self.reported_once.insert(key.to_string()) {
            self.push(ToastKind::Warning, message);
        }
    }

    /// Render the toast stack and drop expired entries. Call once per frame.
    pub fn show(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        self.toasts.retain(|t| !t.expired(now));
        if self.toasts.is_empty() {
            return;
        }

        // Keep animating auto-dismiss timers even when nothing else repaints.
        if let Some(soonest) = self.toasts.iter().filter_map(|t| t.remaining(now)).min() {
            ctx.request_repaint_after(soonest);
        }

        let mut dismiss: Option<usize> = None;
        // Ponsel: di atas, di bawah tab bar, supaya tombol Run dan activity bar tetap bebas.
        let (corner, offset) = if super::device_profile::phone(ctx) {
            (egui::Align2::CENTER_TOP, egui::vec2(0.0, 92.0))
        } else {
            (
                egui::Align2::RIGHT_BOTTOM,
                egui::vec2(-18.0, -18.0 - super::device_profile::bottom_inset(ctx)),
            )
        };
        egui::Area::new(egui::Id::new("tabular_toasts"))
            .order(egui::Order::Foreground)
            .anchor(corner, offset)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_max_width(380.0_f32.min(ctx.content_rect().width() - 64.0));
                for (idx, toast) in self.toasts.iter().enumerate() {
                    let accent = toast.kind.accent(ctx);
                    let dark = ui.visuals().dark_mode;
                    let toast_bg = if dark {
                        egui::Color32::from_rgb(26, 28, 35)
                    } else {
                        egui::Color32::from_rgb(255, 255, 255)
                    };
                    let frame = egui::Frame::new()
                        .fill(toast_bg)
                        .stroke(egui::Stroke::new(1.0, accent))
                        .corner_radius(super::style::tokens::RADIUS_LG)
                        .shadow(egui::Shadow {
                            offset: [0, 4],
                            blur: 12,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(if dark { 120 } else { 40 }),
                        })
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .outer_margin(egui::Margin {
                            top: 8,
                            ..Default::default()
                        });
                    frame.show(ui, |ui| {
                        ui.horizontal_top(|ui| {
                            ui.label(
                                egui::RichText::new(toast.kind.icon())
                                    .color(accent)
                                    .strong(),
                            );
                            ui.scope(|ui| {
                                // Sisakan tempat untuk tombol tutup.
                                ui.set_max_width((ui.available_width() - 32.0).max(80.0));
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&toast.message)
                                            .size(super::style::tokens::TEXT_BODY),
                                    )
                                    .wrap(),
                                );
                            });
                            if let Some(path) = &toast.share
                                && ui.button("Share…").clicked()
                                && let Err(e) = crate::url_opener::open_url(&path.to_string_lossy())
                            {
                                log::warn!("[IOS] cannot share {}: {e}", path.display());
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                                if super::style::render_close_icon_button(ui).clicked() {
                                    dismiss = Some(idx);
                                }
                            });
                        });
                    });
                }
            });

        if let Some(idx) = dismiss
            && idx < self.toasts.len()
        {
            self.toasts.remove(idx);
        }
    }
}

#[cfg(test)]
mod history_tests {
    use super::*;

    #[test]
    fn toast_icons_come_from_icon_font() {
        let kinds = [
            ToastKind::Success,
            ToastKind::Error,
            ToastKind::Warning,
            ToastKind::Info,
        ];
        for k in kinds {
            assert!(
                k.icon().chars().all(|c| {
                    let u = c as u32;
                    (0xE000..=0xF8FF).contains(&u) || (0xF0000..=0xFFFFD).contains(&u)
                }),
                "{k:?} icon is not from the icon font"
            );
        }
        let mut icons: Vec<&str> = kinds.iter().map(|k| k.icon()).collect();
        icons.sort();
        icons.dedup();
        assert_eq!(icons.len(), 4);
        let ctx = egui::Context::default();
        assert_eq!(
            ToastKind::Error.accent(&ctx),
            crate::window_egui::style::theme_danger(&ctx)
        );
    }

    #[test]
    fn history_keeps_newest_first_and_caps() {
        let mut m = ToastManager::default();
        for i in 0..205 {
            m.info(format!("message {i}"));
        }
        assert_eq!(m.history().count(), 200);
        assert_eq!(m.history().next().unwrap().message, "message 204");
        assert_eq!(m.unread(), 200);
        m.mark_all_read();
        assert_eq!(m.unread(), 0);
        m.warning("later");
        assert_eq!(m.unread(), 1);
    }

    #[test]
    fn repeated_message_within_two_seconds_is_recorded_once() {
        let mut m = ToastManager::default();
        for _ in 0..3 {
            m.error("same failure");
        }
        assert_eq!(m.history().count(), 1);
    }
}
