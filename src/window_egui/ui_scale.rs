//! Skala antarmuka (zoom egui) yang tersimpan di preferensi.
//!
//! egui sudah punya Cmd+Plus/Minus/0 (`Options::zoom_with_keyboard`). Modul ini
//! menyelaraskan zoom egui dengan preferensi `ui_scale` setiap frame: perubahan
//! preferensi (slider, menu, startup) diterapkan ke egui, dan perubahan dari
//! keyboard egui diadopsi ke preferensi lalu disimpan dengan debounce.

use eframe::egui;

use super::Tabular;
use crate::config::clamp_ui_scale;

#[derive(Debug, PartialEq)]
pub(crate) enum ZoomStep {
    Apply(f32),
    Adopt(f32),
    Idle,
}

fn approx(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}

/// `pref` = nilai preferensi, `applied` = nilai terakhir yang kita minta ke
/// egui, `ctx_zoom` = `ctx.zoom_factor()` frame ini, `settling` = permintaan
/// terakhir belum terlihat di `ctx_zoom` (`set_zoom_factor` berlaku di pass berikutnya).
pub(crate) fn reconcile_ui_scale(
    pref: f32,
    applied: Option<f32>,
    ctx_zoom: f32,
    settling: bool,
) -> ZoomStep {
    let Some(applied) = applied.filter(|a| approx(*a, pref)) else {
        return ZoomStep::Apply(clamp_ui_scale(pref));
    };
    if approx(ctx_zoom, applied) || settling {
        return ZoomStep::Idle;
    }
    ZoomStep::Adopt(clamp_ui_scale(ctx_zoom))
}

/// Naik/turun 10% per langkah, dijepit ke rentang yang diizinkan.
pub(crate) fn step_ui_scale(current: f32, steps: i32) -> f32 {
    clamp_ui_scale(current + 0.1 * steps as f32)
}

/// Dipanggil sekali per frame sebelum panel digambar.
pub(crate) fn tick(t: &mut Tabular, ctx: &egui::Context) {
    let ctx_zoom = ctx.zoom_factor();
    if t.ui_scale_settling && t.ui_scale_applied.is_some_and(|a| approx(a, ctx_zoom)) {
        t.ui_scale_settling = false;
    }
    match reconcile_ui_scale(
        t.ui_scale,
        t.ui_scale_applied,
        ctx_zoom,
        t.ui_scale_settling,
    ) {
        ZoomStep::Apply(v) => {
            ctx.set_zoom_factor(v);
            t.ui_scale = v;
            t.ui_scale_applied = Some(v);
            t.ui_scale_settling = !approx(v, ctx_zoom);
        }
        ZoomStep::Adopt(v) => {
            t.ui_scale = v;
            t.ui_scale_applied = Some(v);
            if !approx(v, ctx_zoom) {
                // Zoom keyboard melewati batas kita: kembalikan ke nilai yang dijepit.
                ctx.set_zoom_factor(v);
                t.ui_scale_settling = true;
            }
            t.prefs_save_due =
                Some(std::time::Instant::now() + super::app_impl::PREFS_SAVE_DEBOUNCE);
            ctx.request_repaint_after(super::app_impl::PREFS_SAVE_DEBOUNCE);
        }
        ZoomStep::Idle => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconcile_applies_pref_first() {
        assert_eq!(
            reconcile_ui_scale(1.25, None, 1.0, false),
            ZoomStep::Apply(1.25)
        );
        assert_eq!(
            reconcile_ui_scale(1.25, Some(1.0), 1.0, false),
            ZoomStep::Apply(1.25)
        );
    }

    #[test]
    fn reconcile_ui_scale_handles_one_frame_lag() {
        assert_eq!(
            reconcile_ui_scale(1.25, Some(1.25), 1.0, true),
            ZoomStep::Idle
        );
        assert_eq!(
            reconcile_ui_scale(1.25, Some(1.25), 1.25, false),
            ZoomStep::Idle
        );
    }

    #[test]
    fn reconcile_adopts_keyboard_zoom() {
        assert_eq!(
            reconcile_ui_scale(1.0, Some(1.0), 1.1, false),
            ZoomStep::Adopt(1.1)
        );
        assert_eq!(
            reconcile_ui_scale(1.0, Some(1.0), 4.0, false),
            ZoomStep::Adopt(2.0)
        );
    }

    #[test]
    fn step_ui_scale_clamps() {
        assert!((step_ui_scale(1.0, 1) - 1.1).abs() < 1e-6);
        assert_eq!(step_ui_scale(2.0, 1), 2.0);
        assert_eq!(step_ui_scale(0.8, -1), 0.75);
    }
}
