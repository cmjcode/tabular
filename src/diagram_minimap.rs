//! Geometri minimap diagram: memetakan koordinat dunia (diagram) ke kotak
//! kecil di pojok kanvas dan sebaliknya, dengan rasio aspek dijaga.
//!
//! Modul ini headless (tanpa `egui::Ui`, tanpa `window_egui`); hanya memakai
//! tipe geometri egui.

use eframe::egui;

/// Ukuran minimap di layar (titik).
pub const MINIMAP_SIZE: egui::Vec2 = egui::vec2(200.0, 140.0);

/// Pemetaan dunia <-> minimap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MinimapGeom {
    /// Gabungan konten dan viewport (koordinat dunia).
    pub content: egui::Rect,
    /// Kotak minimap di layar.
    pub area: egui::Rect,
    /// Titik layar per satuan dunia.
    pub scale: f32,
    /// Batas tabel saja (tanpa viewport); `to_world` dijepit ke sini.
    pub tables: egui::Rect,
}

impl MinimapGeom {
    /// None bila konten kosong. Konten = gabungan tabel + viewport, dengan rasio dijaga.
    pub fn new(content: egui::Rect, viewport_world: egui::Rect, area: egui::Rect) -> Option<Self> {
        let positive = |r: egui::Rect| r.width() > 0.0 && r.height() > 0.0;
        if !positive(content) || !positive(area) {
            return None;
        }
        let world = if positive(viewport_world) {
            content.union(viewport_world)
        } else {
            content
        };
        let scale = (area.width() / world.width()).min(area.height() / world.height());
        (scale.is_finite() && scale > 0.0).then_some(Self {
            content: world,
            area,
            scale,
            tables: content,
        })
    }

    /// Titik dunia -> titik layar di minimap (konten di tengah area).
    pub fn to_minimap(&self, world: egui::Pos2) -> egui::Pos2 {
        self.area.center() + (world - self.content.center()) * self.scale
    }

    /// Titik layar di minimap -> titik dunia.
    pub fn to_world(&self, mini: egui::Pos2) -> egui::Pos2 {
        let w = self.content.center() + (mini - self.area.center()) / self.scale;
        w.clamp(self.tables.min, self.tables.max)
    }
}

/// Pan kanvas supaya titik dunia `world` ada di tengah viewport.
pub fn pan_for(world: egui::Pos2, view_size: egui::Vec2, zoom: f32) -> egui::Vec2 {
    crate::diagram_view::pan_to_center(world, view_size, zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> egui::Rect {
        egui::Rect::from_min_size(egui::pos2(1000.0, 700.0), MINIMAP_SIZE)
    }

    #[test]
    fn round_trip_world_minimap() {
        let content = egui::Rect::from_min_max(egui::pos2(-200.0, 50.0), egui::pos2(1800.0, 900.0));
        let view = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0));
        let g = MinimapGeom::new(content, view, area()).expect("geom");
        for w in [
            egui::pos2(-200.0, 50.0),
            egui::pos2(300.0, 400.0),
            egui::pos2(1800.0, 900.0),
        ] {
            let m = g.to_minimap(w);
            assert!(area().expand(0.5).contains(m), "{m:?} outside the minimap");
            let back = g.to_world(m);
            assert!((back - w).length() < 0.01, "{w:?} -> {back:?}");
        }
    }

    #[test]
    fn aspect_ratio_is_kept() {
        // Konten 2000x200: lebar penuh, tinggi proporsional di tengah area.
        let content = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(2000.0, 200.0));
        let g = MinimapGeom::new(content, content, area()).expect("geom");
        let a = g.to_minimap(content.min);
        let b = g.to_minimap(content.max);
        let (w, h) = (b.x - a.x, b.y - a.y);
        assert!((w / h - 10.0).abs() < 0.01, "ratio {w}/{h}");
        assert!(w <= MINIMAP_SIZE.x + 0.01);
        assert!(
            ((a.y + b.y) / 2.0 - area().center().y).abs() < 0.01,
            "centred vertically"
        );
    }

    #[test]
    fn to_world_clamps_to_content() {
        let content = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 100.0));
        let view =
            egui::Rect::from_min_max(egui::pos2(-1000.0, -1000.0), egui::pos2(1000.0, 1000.0));
        let g = MinimapGeom::new(content, view, area()).expect("geom");
        assert_eq!(g.to_world(area().left_top()), egui::pos2(0.0, 0.0));
        assert_eq!(g.to_world(area().right_bottom()), egui::pos2(100.0, 100.0));
    }

    #[test]
    fn empty_content_is_none() {
        let view = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(800.0, 600.0));
        assert!(MinimapGeom::new(egui::Rect::NOTHING, view, area()).is_none());
        let point = egui::Rect::from_min_max(egui::pos2(5.0, 5.0), egui::pos2(5.0, 5.0));
        assert!(MinimapGeom::new(point, view, area()).is_none());
    }

    #[test]
    fn pan_for_centres_point() {
        let view = egui::vec2(1000.0, 800.0);
        let zoom = 0.5;
        let w = egui::pos2(300.0, -40.0);
        let pan = pan_for(w, view, zoom);
        // to_screen relatif kanvas: pan + w * zoom = tengah viewport.
        let screen = pan + w.to_vec2() * zoom;
        assert!((screen - view / 2.0).length() < 0.01);
    }
}
