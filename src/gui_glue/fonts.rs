//! Font CJK untuk bahasa UI ko/zh: dipasang ke `egui::Context` dari daftar
//! kandidat font sistem (`crate::i18n`).

use crate::i18n::*;
use std::sync::OnceLock;

/// Pasang font fallback untuk bahasa aktif (sekali per proses). Aman
/// dipanggil tiap frame; hanya bekerja saat bahasa CJK pertama kali aktif.
pub fn install_fonts(ctx: &eframe::egui::Context) {
    use eframe::egui;
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    static INSTALLED: OnceLock<bool> = OnceLock::new();

    let code = current_language();
    if !needs_cjk_font(code) || INSTALLED.get().is_some() {
        return;
    }
    let found = cjk_font_candidates(code)
        .into_iter()
        .find_map(|(path, index)| std::fs::read(path).ok().map(|bytes| (path, index, bytes)));
    let ok = match found {
        Some((path, index, bytes)) => {
            let mut data = egui::FontData::from_owned(bytes);
            data.index = index;
            ctx.add_font(FontInsert::new(
                "tabular-cjk-fallback",
                data,
                vec![
                    InsertFontFamily {
                        family: egui::FontFamily::Proportional,
                        priority: FontPriority::Lowest,
                    },
                    InsertFontFamily {
                        family: egui::FontFamily::Monospace,
                        priority: FontPriority::Lowest,
                    },
                ],
            ));
            log::info!("[I18N] loaded CJK fallback font {path}");
            true
        }
        None => {
            log::warn!("[I18N] no CJK font found; {code} text may render as boxes");
            false
        }
    };
    let _ = INSTALLED.set(ok);
}

pub(crate) fn cjk_font_candidates(code: &str) -> Vec<(&'static str, u32)> {
    // iOS/Android tidak punya kandidat, jadi `mut` tidak terpakai di sana.
    #[cfg_attr(
        not(any(target_os = "macos", target_os = "windows", target_os = "linux")),
        allow(unused_mut)
    )]
    let mut v: Vec<(&'static str, u32)> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if code == "ko" {
            v.push(("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0));
            v.push(("/System/Library/Fonts/Supplemental/AppleGothic.ttf", 0));
        }
        v.push(("/System/Library/Fonts/Hiragino Sans GB.ttc", 0));
        v.push(("/System/Library/Fonts/STHeiti Light.ttc", 0));
        v.push(("/System/Library/Fonts/AppleSDGothicNeo.ttc", 0));
    }
    #[cfg(target_os = "windows")]
    {
        if code == "ko" {
            v.push(("C:\\Windows\\Fonts\\malgun.ttf", 0));
        }
        v.push(("C:\\Windows\\Fonts\\msyh.ttc", 0));
        v.push(("C:\\Windows\\Fonts\\simsun.ttc", 0));
        v.push(("C:\\Windows\\Fonts\\malgun.ttf", 0));
    }
    #[cfg(target_os = "linux")]
    {
        let _ = code;
        for p in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
            "/usr/share/fonts/truetype/nanum/NanumGothic.ttf",
        ] {
            v.push((p, 0));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = code;
    v
}
