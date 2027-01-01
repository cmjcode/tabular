//! Hanya build debug: `TABULAR_DEV_COMMANDS="HTTP: New Request;View: Move Tab
//! to New Window"` menjalankan perintah palette itu satu per satu (jeda 20
//! frame, mulai frame 40) setelah start. Dipakai untuk cek visual otomatis
//! (screenshot) tanpa mensimulasikan klik. Build rilis tidak memuatnya.

use super::Tabular;

#[cfg(debug_assertions)]
pub(crate) fn tick(t: &mut Tabular, ctx: &eframe::egui::Context) {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COMMANDS: OnceLock<Vec<String>> = OnceLock::new();
    static FRAME: AtomicUsize = AtomicUsize::new(0);
    let commands = COMMANDS.get_or_init(|| {
        std::env::var("TABULAR_DEV_COMMANDS")
            .map(|v| {
                v.split(';')
                    .map(|c| c.trim().to_string())
                    .filter(|c| !c.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    });
    if commands.is_empty() {
        return;
    }
    // Jeda dihitung per frame, jadi UI harus terus digambar selama naskah berjalan.
    ctx.request_repaint();
    let frame = FRAME.fetch_add(1, Ordering::Relaxed);
    if frame >= 40 && (frame - 40).is_multiple_of(20) {
        if let Some(cmd) = commands.get((frame - 40) / 20) {
            log::info!("[DEV] running command {cmd:?}");
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            if super::phone_sim::run(ctx, cmd) {
                return;
            }
            crate::editor::execute_command(t, cmd);
        }
    }
}

#[cfg(not(debug_assertions))]
pub(crate) fn tick(_t: &mut Tabular, _ctx: &eframe::egui::Context) {}
