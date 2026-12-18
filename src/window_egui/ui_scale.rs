//! Skala antarmuka (zoom egui) yang tersimpan di preferensi.
//!
//! Modul ini menyelaraskan zoom egui dengan preferensi `ui_scale` setiap frame:
//! perubahan preferensi (slider, menu, Cmd+Plus/Minus/0 lewat `handle_zoom_keys`,
//! startup) diterapkan ke egui; perubahan zoom dari luar diadopsi ke preferensi
//! lalu disimpan dengan debounce.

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
    // Shortcut zoom ditangani sendiri (`handle_zoom_keys`) supaya selalu lewat
    // batas dan langkah yang sama; zoom bawaan egui bisa menimpa permintaan kita.
    if ctx.options(|o| o.zoom_with_keyboard) {
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
    }
    let ctx_zoom = ctx.zoom_factor();
    // Permintaan zoom berlaku di pass berikutnya: tunggu tepat satu frame, lalu
    // ketidakcocokan apa pun dianggap perubahan dari luar.
    let settling = std::mem::take(&mut t.ui_scale_settling);
    match reconcile_ui_scale(t.ui_scale, t.ui_scale_applied, ctx_zoom, settling) {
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

#[derive(Clone, Copy)]
pub(crate) enum ZoomKey {
    In,
    Out,
    Reset,
}

/// Skala baru untuk shortcut zoom, dengan langkah yang sama seperti menu View.
pub(crate) fn zoom_key_target(current: f32, key: ZoomKey) -> f32 {
    match key {
        ZoomKey::In => step_ui_scale(current, 1),
        ZoomKey::Out => step_ui_scale(current, -1),
        ZoomKey::Reset => 1.0,
    }
}

/// Dipanggil di akhir frame: Cmd+Plus/Minus/0 yang belum dipakai widget lain
/// (Diagram memakai Cmd+Plus untuk zoom diagram) mengubah skala antarmuka.
pub(crate) fn handle_zoom_keys(t: &mut Tabular, ctx: &egui::Context) {
    use egui::gui_zoom::kb_shortcuts as k;
    let key = ctx.input_mut(|i| {
        if i.consume_shortcut(&k::ZOOM_RESET) {
            Some(ZoomKey::Reset)
        } else if i.consume_shortcut(&k::ZOOM_IN) || i.consume_shortcut(&k::ZOOM_IN_SECONDARY) {
            Some(ZoomKey::In)
        } else if i.consume_shortcut(&k::ZOOM_OUT) {
            Some(ZoomKey::Out)
        } else {
            None
        }
    });
    let Some(key) = key else {
        return;
    };
    let target = zoom_key_target(t.ui_scale, key);
    if approx(target, t.ui_scale) {
        return;
    }
    t.ui_scale = target;
    t.prefs_save_due = Some(std::time::Instant::now() + super::app_impl::PREFS_SAVE_DEBOUNCE);
    ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_settling_lasts_one_frame() {
        // egui bisa menimpa permintaan zoom kita di frame yang sama (Cmd+Minus
        // diulang); sesudah satu frame, ketidakcocokan dianggap perubahan luar.
        let ctx = egui::Context::default();
        let mut t = Tabular::new();
        t.ui_scale = 0.75;
        t.ui_scale_applied = Some(0.75);
        t.ui_scale_settling = true;
        tick(&mut t, &ctx); // ctx.zoom_factor() = 1.0
        tick(&mut t, &ctx);
        assert_eq!(t.ui_scale, 1.0);
        assert!(!t.ui_scale_settling);
    }

    #[test]
    fn tick_takes_over_keyboard_zoom_from_egui() {
        let ctx = egui::Context::default();
        let mut t = Tabular::new();
        tick(&mut t, &ctx);
        assert!(!ctx.options(|o| o.zoom_with_keyboard));
    }

    #[test]
    fn zoom_keys_step_and_clamp() {
        assert_eq!(zoom_key_target(1.0, ZoomKey::Reset), 1.0);
        assert!((zoom_key_target(1.0, ZoomKey::In) - 1.1).abs() < 1e-6);
        assert_eq!(zoom_key_target(0.75, ZoomKey::Out), 0.75);
        assert_eq!(zoom_key_target(2.0, ZoomKey::In), 2.0);
    }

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
