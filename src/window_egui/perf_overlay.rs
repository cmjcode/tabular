//! Anggaran waktu frame di GUI: tiap `App::ui` diukur ke
//! [`crate::frame_stats::FrameStats`]; frame di atas anggaran dicatat ke log
//! (`[PERF]`, paling sering sekali per 10 detik) dan View > Performance
//! Overlay menampilkan angkanya di pojok kanan atas.

use eframe::egui;
use std::time::{Duration, Instant};

use super::{Tabular, style};
use crate::frame_stats::{FRAME_BUDGET_MS, FrameSummary};

/// Panggil di akhir `App::ui` dengan waktu mulai frame.
pub(crate) fn record_frame(t: &mut Tabular, started: Instant) {
    let now = Instant::now();
    let Some(slow) = t.frame_stats.record(now.duration_since(started), now) else {
        return;
    };
    let tab = t
        .query_tabs
        .get(t.active_tab_index)
        .map(|q| q.title.as_str())
        .unwrap_or("-");
    let more = if slow.suppressed > 0 {
        format!(
            ", {} more slow frames since the last report",
            slow.suppressed
        )
    } else {
        String::new()
    };
    log::warn!(
        "[PERF] slow UI frame {:.0} ms (budget {FRAME_BUDGET_MS:.0} ms), active tab \"{tab}\"{more}",
        slow.ms
    );
}

pub(crate) fn toggle(t: &mut Tabular) {
    t.show_perf_overlay = !t.show_perf_overlay;
    t.prefs_dirty = true;
}

/// Warna sebuah angka terhadap anggaran.
fn tone_for(ms: f32) -> style::Tone {
    if ms > FRAME_BUDGET_MS {
        style::Tone::Danger
    } else if ms > FRAME_BUDGET_MS / 3.0 {
        style::Tone::Warning
    } else {
        style::Tone::Success
    }
}

fn lines(s: &FrameSummary) -> [(&'static str, String, Option<f32>); 5] {
    [
        ("Frame", format!("{:>6.1} ms", s.last_ms), Some(s.last_ms)),
        ("p50", format!("{:>6.1} ms", s.p50_ms), Some(s.p50_ms)),
        ("p95", format!("{:>6.1} ms", s.p95_ms), Some(s.p95_ms)),
        ("Max", format!("{:>6.1} ms", s.max_ms), Some(s.max_ms)),
        ("Slow", format!("{:>6}", s.slow_total), None),
    ]
}

pub(crate) fn render(t: &Tabular, ctx: &egui::Context) {
    if !t.show_perf_overlay {
        return;
    }
    let summary = t.frame_stats.summary();
    egui::Area::new(egui::Id::new("perf_overlay"))
        .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 48.0))
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            style::modal_card_frame(ctx).show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("UI update · budget {FRAME_BUDGET_MS:.0} ms"))
                        .size(style::tokens::TEXT_CAPTION)
                        .weak(),
                );
                egui::Grid::new("perf_overlay_grid")
                    .num_columns(2)
                    .spacing(egui::vec2(style::tokens::SPACE_MD, 2.0))
                    .show(ui, |ui| {
                        for (label, value, ms) in lines(&summary) {
                            ui.label(egui::RichText::new(label).weak());
                            let mut text = egui::RichText::new(value).monospace();
                            if let Some(ms) = ms {
                                text = text.color(style::tone_color(ctx, tone_for(ms)));
                            }
                            ui.label(text);
                            ui.end_row();
                        }
                    });
            });
        });
    // Angka tetap bergerak walau tidak ada input.
    ctx.request_repaint_after(Duration::from_millis(250));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_follow_the_budget() {
        assert!(matches!(tone_for(5.0), style::Tone::Success));
        assert!(matches!(
            tone_for(FRAME_BUDGET_MS / 2.0),
            style::Tone::Warning
        ));
        assert!(matches!(
            tone_for(FRAME_BUDGET_MS + 1.0),
            style::Tone::Danger
        ));
    }
}
