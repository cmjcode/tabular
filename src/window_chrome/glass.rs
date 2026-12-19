//! Latar kaca (Liquid Glass) jendela root.
//!
//! Di macOS sebuah `NSVisualEffectView` dipasang di belakang isi jendela dan
//! jendela dibuat tidak opak, sehingga permukaan egui yang tembus (chrome:
//! sidebar, menu bar, status bar) memperlihatkan blur desktop. Editor, grid dan
//! diagram tetap digambar solid oleh egui. Di platform lain, di renderer glow
//! cadangan, dan saat "Reduce transparency" sistem menyala, [`translucent`]
//! selalu `false` dan aplikasi menggambar versi buram.

use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;

/// `true` selama latar kaca OS terlihat di belakang jendela root.
static TRANSLUCENT: AtomicBool = AtomicBool::new(false);

/// `true` bila latar kaca OS sedang terlihat: permukaan chrome boleh tembus.
pub fn translucent() -> bool {
    TRANSLUCENT.load(Ordering::Relaxed)
}

/// Selaraskan latar kaca jendela root dengan preferensi `wanted` dan tema
/// aplikasi (`dark`). Panggil setiap frame sebelum tema diterapkan; murah bila
/// tidak ada perubahan.
pub fn sync(frame: &eframe::Frame, ctx: &egui::Context, wanted: bool, dark: bool) {
    #[cfg(target_os = "macos")]
    {
        if ctx.viewport_id() != egui::ViewportId::ROOT {
            return;
        }
        let on = should_be_translucent(
            wanted,
            frame.wgpu_render_state().is_some(),
            reduce_transparency(),
        );
        let applied = APPLIED.with(|cell| cell.get());
        if applied == Some((on, dark)) {
            return;
        }
        if !super::appkit::set_glass(frame, on, dark) {
            // Jendela belum siap: coba lagi di frame berikutnya.
            return;
        }
        // Jendela opak lagi saat kaca mati, supaya sudut dan bayangan jendela
        // sama persis dengan tampilan tanpa kaca.
        ctx.send_viewport_cmd(egui::ViewportCommand::Transparent(on));
        TRANSLUCENT.store(on, Ordering::Relaxed);
        APPLIED.with(|cell| cell.set(Some((on, dark))));
        ctx.request_repaint();
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (frame, ctx, wanted, dark);
}

/// Kaca OS hanya dipakai bila diminta, renderer-nya wgpu (permukaan glow
/// cadangan tidak dijamin mendukung alpha), dan sistem tidak meminta
/// transparansi dikurangi.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn should_be_translucent(wanted: bool, wgpu: bool, reduce_transparency: bool) -> bool {
    wanted && wgpu && !reduce_transparency
}

#[cfg(target_os = "macos")]
thread_local! {
    /// Keadaan kaca (nyala, gelap) yang terakhir diterapkan ke jendela
    /// (`None` = belum pernah).
    static APPLIED: std::cell::Cell<Option<(bool, bool)>> = const { std::cell::Cell::new(None) };
    /// Hasil baca terakhir "Reduce transparency" dan waktunya.
    static REDUCE: std::cell::Cell<Option<(std::time::Instant, bool)>> =
        const { std::cell::Cell::new(None) };
}

/// Setelan "Reduce transparency", dibaca ulang paling sering tiap 2 detik.
#[cfg(target_os = "macos")]
fn reduce_transparency() -> bool {
    const RECHECK: std::time::Duration = std::time::Duration::from_secs(2);
    let now = std::time::Instant::now();
    if let Some((at, value)) = REDUCE.with(|cell| cell.get())
        && now.duration_since(at) < RECHECK
    {
        return value;
    }
    let value = super::appkit::reduce_transparency();
    REDUCE.with(|cell| cell.set(Some((now, value))));
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glass_needs_preference_wgpu_and_no_reduced_transparency() {
        assert!(should_be_translucent(true, true, false));
        assert!(!should_be_translucent(false, true, false));
        assert!(!should_be_translucent(true, false, false));
        assert!(!should_be_translucent(true, true, true));
    }

    #[test]
    fn not_translucent_before_any_sync() {
        assert!(!translucent());
    }
}
