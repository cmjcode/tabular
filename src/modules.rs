use eframe::egui;

use log::debug;

pub(crate) use crate::connection::url_encode;

pub(crate) fn load_icon() -> Option<egui::IconData> {
    let icon_bytes = include_bytes!("../assets/logo.png");

    match image::load_from_memory(icon_bytes) {
        Ok(image) => {
            let rgba = image.to_rgba8();
            let (width, height) = rgba.dimensions();
            Some(egui::IconData {
                rgba: rgba.into_raw(),
                width,
                height,
            })
        }
        Err(e) => {
            debug!("Failed to load icon: {}", e);
            None
        }
    }
}
