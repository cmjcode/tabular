//! Ukuran panel tab Merge Review yang bisa digeser: daftar file, panel AI,
//! kotak komentar, dan pembagi Before/After. Fungsi murni.

use eframe::egui;

use crate::git::repos::AiDock;

use super::style::SPLITTER_SIZE;

const FILES_W: std::ops::RangeInclusive<f32> = 120.0..=500.0;
const AI_MIN: f32 = 200.0;
/// Bagian ruang yang boleh dipakai panel AI.
const AI_MAX_SHARE: f32 = 0.7;
const DIFF_MIN_W: f32 = 200.0;
const DIFF_MIN_H: f32 = 160.0;
const SPLIT: std::ops::RangeInclusive<f32> = 0.15..=0.85;
/// Tinggi kotak komentar sebelum digeser.
const COMMENT_H: f32 = 100.0;
const COMMENT_MIN_H: f32 = 60.0;
const COMMENT_MAX_SHARE: f32 = 0.6;

/// Ukuran yang diminta pengguna; selalu dibaca lewat [`ReviewLayout::fit`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReviewLayout {
    pub files_w: f32,
    pub ai_w: f32,
    pub ai_h: f32,
    /// Bagian lebar sisi Before di diff.
    pub split: f32,
    /// Tinggi kotak komentar yang diseret pengguna.
    pub comment_h: Option<f32>,
}

impl Default for ReviewLayout {
    fn default() -> Self {
        Self {
            files_w: 240.0,
            ai_w: 360.0,
            ai_h: 260.0,
            split: 0.5,
            comment_h: None,
        }
    }
}

impl ReviewLayout {
    /// Sesuaikan dengan ruang `avail` (area di atas kotak komentar) supaya diff
    /// tidak pernah hilang. `ai` = letak panel AI, `None` bila disembunyikan.
    pub fn fit(self, avail: egui::Vec2, ai: Option<AiDock>) -> Self {
        let mut out = self;
        out.split = self.split.clamp(*SPLIT.start(), *SPLIT.end());
        out.files_w = self.files_w.clamp(*FILES_W.start(), *FILES_W.end());
        out.ai_w = self
            .ai_w
            .clamp(AI_MIN, (avail.x * AI_MAX_SHARE).max(AI_MIN));
        out.ai_h = self
            .ai_h
            .clamp(AI_MIN, (avail.y * AI_MAX_SHARE).max(AI_MIN));
        let splitters = if ai == Some(AiDock::Right) { 2.0 } else { 1.0 };
        let mut room = avail.x - DIFF_MIN_W - splitters * SPLITTER_SIZE;
        if ai == Some(AiDock::Right) {
            // Panel AI mengalah dulu, baru daftar file.
            out.ai_w = out.ai_w.min((room - out.files_w).max(AI_MIN));
            room -= out.ai_w;
        }
        out.files_w = out.files_w.min(room.max(*FILES_W.start()));
        if ai == Some(AiDock::Bottom) {
            let room = avail.y - DIFF_MIN_H - SPLITTER_SIZE;
            out.ai_h = out.ai_h.min(room.max(AI_MIN.min(avail.y / 2.0)));
        }
        out
    }

    /// Batas tinggi kotak komentar di tab setinggi `tab_h`: (lantai, atap).
    pub fn comment_range(&self, tab_h: f32) -> (f32, f32) {
        let cap = (tab_h * COMMENT_MAX_SHARE).max(COMMENT_MIN_H);
        let floor = self.comment_h.unwrap_or(COMMENT_H).max(COMMENT_MIN_H);
        (floor.min(cap), cap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fit(w: f32, h: f32, ai: Option<AiDock>) -> ReviewLayout {
        ReviewLayout::default().fit(egui::vec2(w, h), ai)
    }

    #[test]
    fn wide_window_keeps_requested_sizes() {
        let d = ReviewLayout::default();
        assert_eq!(fit(1600.0, 900.0, Some(AiDock::Right)), d);
        assert_eq!(fit(1600.0, 900.0, Some(AiDock::Bottom)), d);
        assert_eq!(fit(1600.0, 900.0, None), d);
    }

    #[test]
    fn small_window_keeps_the_diff_visible() {
        let l = fit(700.0, 400.0, Some(AiDock::Right));
        assert!(700.0 - l.files_w - l.ai_w - 2.0 * SPLITTER_SIZE >= DIFF_MIN_W);
        assert!(l.ai_w < 360.0);
        let l = fit(700.0, 400.0, Some(AiDock::Bottom));
        assert!(400.0 - l.ai_h - SPLITTER_SIZE >= DIFF_MIN_H, "{l:?}");
        let l = fit(360.0, 400.0, None);
        assert_eq!(l.files_w, 360.0 - DIFF_MIN_W - SPLITTER_SIZE);
    }

    #[test]
    fn dragged_values_are_clamped() {
        let l = ReviewLayout {
            files_w: 9000.0,
            ai_w: 5.0,
            ai_h: -10.0,
            split: 2.0,
            comment_h: None,
        }
        .fit(egui::vec2(2000.0, 1000.0), Some(AiDock::Right));
        assert_eq!((l.files_w, l.ai_w, l.ai_h), (500.0, 200.0, 200.0));
        assert_eq!(l.split, 0.85);
    }

    #[test]
    fn comment_height_floor_and_cap() {
        let mut l = ReviewLayout::default();
        assert_eq!(l.comment_range(1000.0), (100.0, 600.0));
        l.comment_h = Some(5.0);
        assert_eq!(l.comment_range(1000.0).0, 60.0);
        l.comment_h = Some(900.0);
        assert_eq!(l.comment_range(1000.0), (600.0, 600.0));
        assert_eq!(l.comment_range(0.0), (60.0, 60.0));
    }
}
