//! Ilustrasi SVG untuk kartu Learn di tab Welcome.
//!
//! Setiap ilustrasi adalah templat SVG kecil tanpa teks dengan tiga warna
//! pengganti: `{T}` (warna kartu), `{F}` (garis netral) dan `{P}` (permukaan
//! "kertas"). Warna diisi sesuai tema, lalu dirasterisasi sekali dengan
//! `resvg` dan disimpan sebagai tekstur di memori egui sampai tema atau ukuran
//! berubah. Tidak ada I/O: semua templat ada di biner.

use eframe::egui;

/// Rasio tinggi/lebar viewBox (240 x 120).
pub(crate) const ASPECT: f32 = 0.5;

/// Warna kartu; dipilih per ilustrasi supaya slider tidak monoton.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Hue {
    Blue,
    Teal,
    Violet,
    Amber,
    Green,
    Pink,
}

impl Hue {
    pub(crate) fn color(self, dark: bool) -> egui::Color32 {
        let (d, l) = match self {
            Hue::Blue => ((96, 165, 250), (37, 99, 235)),
            Hue::Teal => ((45, 212, 191), (13, 148, 136)),
            Hue::Violet => ((167, 139, 250), (124, 58, 237)),
            Hue::Amber => ((251, 191, 36), (217, 119, 6)),
            Hue::Green => ((74, 222, 128), (22, 163, 74)),
            Hue::Pink => ((244, 114, 182), (219, 39, 119)),
        };
        let (r, g, b) = if dark { d } else { l };
        egui::Color32::from_rgb(r, g, b)
    }
}

/// Satu ilustrasi: kunci cache, warna, dan templat SVG.
pub(crate) struct Art {
    pub key: &'static str,
    pub hue: Hue,
    svg: &'static str,
}

/// Kartu Learn untuk satu panduan: ilustrasi dan deskripsi satu kalimat.
/// Dicari dari nama file panduan; panduan baru tanpa entri memakai `BOOK`.
pub(crate) fn for_guide(file: &str) -> (&'static Art, &'static str) {
    match file {
        "WHATS_NEW.md" => (&WHATS_NEW, "What changed in this version."),
        "PROJECTS.md" => (
            &PROJECTS,
            "Keep connections, saved queries and API requests for one app together.",
        ),
        "PROJECT_HOME.md" => (
            &PROJECT_HOME,
            "One page per project, and what uses a table or an endpoint.",
        ),
        "QUERY_DIAGNOSTICS.md" => (
            &DIAGNOSTICS,
            "Mistakes are underlined while you type, with quick fixes.",
        ),
        "HTTP_API_REPOSITORY.md" => (
            &HTTP,
            "Create every endpoint of an API from its code, then send and test them.",
        ),
        "GIT_CLIENT.md" => (
            &GIT,
            "Changes, history, branches and merge reviews next to your data.",
        ),
        "DATA_TRANSFER.md" => (
            &TRANSFER,
            "Open files as tables, export, import, copy and compare data.",
        ),
        "SECURITY_AUDIT.md" => (
            &SECURITY,
            "Read-only checks of databases, APIs and code, with a report.",
        ),
        "REPO_SETUP.md" => (
            &REPO_SETUP,
            "Point at a repository and get its project, connections and APIs.",
        ),
        "FILE_VIEWER.md" => (
            &FILE_VIEWER,
            "Images, PDF, Markdown, spreadsheets and code in a tab.",
        ),
        "HISTORY_HARNESS.md" => (
            &HISTORY,
            "Turn the queries you run most into documented query files.",
        ),
        "BACKUP_RESTORE.md" => (
            &BACKUP,
            "Snapshots with compression and live progress, and safe restores.",
        ),
        "DBA_MONITORING.md" => (
            &MONITORING,
            "Live processes, users and privileges, and secure networking.",
        ),
        "PLATFORM_INTEGRATION.md" => (
            &PLATFORM,
            "Deep links, the command line, OS automation and privacy controls.",
        ),
        "MCP.md" => (
            &MCP,
            "Let coding agents use your connections under your rules.",
        ),
        _ => (&BOOK, ""),
    }
}

/// Tekstur ilustrasi pada lebar `width` point. Hasil raster disimpan di
/// `ctx.data` per (ilustrasi, tema, lebar piksel). `None` bila SVG gagal
/// dirender (tidak boleh terjadi; dijaga tes).
pub(crate) fn texture(ctx: &egui::Context, art: &Art, width: f32) -> Option<egui::TextureHandle> {
    let dark = ctx.global_style().visuals.dark_mode;
    let px_w = (width * ctx.pixels_per_point()).round().clamp(16.0, 2048.0) as u32;
    let id = egui::Id::new(("welcome_art", art.key, dark, px_w));
    if let Some(tex) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(tex);
    }
    let image = rasterize(art, dark, px_w)?;
    let tex = ctx.load_texture(
        format!("welcome_art_{}", art.key),
        image,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

fn hex(c: egui::Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// Isi warna templat untuk tema terang/gelap.
fn fill_template(art: &Art, dark: bool) -> String {
    let neutral = if dark {
        egui::Color32::from_rgb(128, 128, 140)
    } else {
        egui::Color32::from_rgb(150, 150, 162)
    };
    let paper = if dark {
        egui::Color32::from_rgb(40, 40, 46)
    } else {
        egui::Color32::WHITE
    };
    art.svg
        .replace("{T}", &hex(art.hue.color(dark)))
        .replace("{F}", &hex(neutral))
        .replace("{P}", &hex(paper))
}

fn rasterize(art: &Art, dark: bool, px_w: u32) -> Option<egui::ColorImage> {
    let svg = fill_template(art, dark);
    let tree = match resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()) {
        Ok(tree) => tree,
        Err(e) => {
            log::warn!("[WELCOME] illustration {} failed to parse: {e}", art.key);
            return None;
        }
    };
    let size = tree.size();
    let scale = px_w as f32 / size.width();
    let px_h = (size.height() * scale).round().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px_w, px_h)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    Some(egui::ColorImage::from_rgba_premultiplied(
        [px_w as usize, px_h as usize],
        pixmap.data(),
    ))
}

macro_rules! art {
    ($name:ident, $key:literal, $hue:expr, $body:literal) => {
        pub(crate) static $name: Art = Art {
            key: $key,
            hue: $hue,
            svg: concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 240 120">"#,
                $body,
                "</svg>"
            ),
        };
    };
}

art!(
    WHATS_NEW,
    "whats_new",
    Hue::Pink,
    r#"<rect x="66" y="30" width="104" height="64" rx="10" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="80" y="46" width="44" height="9" rx="4.5" fill="{T}"/>
<rect x="80" y="63" width="74" height="6" rx="3" fill="{F}" fill-opacity=".5"/>
<rect x="80" y="76" width="56" height="6" rx="3" fill="{F}" fill-opacity=".5"/>
<path d="M188 18 l6 13 13 6 -13 6 -6 13 -6 -13 -13 -6 13 -6z" fill="{T}"/>
<path d="M48 70 l3.5 8 8 3.5 -8 3.5 -3.5 8 -3.5 -8 -8 -3.5 8 -3.5z" fill="{T}" fill-opacity=".7"/>
<circle cx="196" cy="88" r="4.5" fill="{T}" fill-opacity=".55"/>"#
);

art!(
    PROJECTS,
    "projects",
    Hue::Blue,
    r#"<path d="M68 36 a6 6 0 0 1 6 -6 h30 l8 8 h52 a6 6 0 0 1 6 6 v42 a6 6 0 0 1 -6 6 h-90 a6 6 0 0 1 -6 -6z" fill="{T}" fill-opacity=".25"/>
<path d="M54 46 a6 6 0 0 1 6 -6 h30 l8 8 h52 a6 6 0 0 1 6 6 v42 a6 6 0 0 1 -6 6 h-90 a6 6 0 0 1 -6 -6z" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M72 66 v14 a10 4 0 0 0 20 0 v-14" fill="{T}" fill-opacity=".6"/>
<ellipse cx="82" cy="66" rx="10" ry="4" fill="{T}"/>
<rect x="104" y="60" width="18" height="24" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="132" y="66" width="20" height="12" rx="6" fill="{T}" fill-opacity=".85"/>"#
);

art!(
    PROJECT_HOME,
    "project_home",
    Hue::Teal,
    r#"<rect x="36" y="22" width="124" height="78" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="48" y="34" width="46" height="26" rx="4" fill="{T}" fill-opacity=".85"/>
<rect x="102" y="34" width="46" height="26" rx="4" fill="{F}" fill-opacity=".35"/>
<rect x="48" y="68" width="100" height="6" rx="3" fill="{F}" fill-opacity=".4"/>
<rect x="48" y="80" width="72" height="6" rx="3" fill="{F}" fill-opacity=".4"/>
<path d="M160 64 C186 64 180 92 204 92" stroke="{T}" stroke-width="2.5" stroke-dasharray="4 4" fill="none"/>
<path d="M160 50 C176 50 176 38 188 38" stroke="{T}" stroke-width="2" stroke-dasharray="4 4" fill="none" stroke-opacity=".6"/>
<circle cx="204" cy="92" r="7" fill="{T}"/>
<circle cx="192" cy="38" r="5" fill="{T}" fill-opacity=".55"/>"#
);

art!(
    DIAGNOSTICS,
    "diagnostics",
    Hue::Amber,
    r#"<rect x="34" y="18" width="152" height="84" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="44" y="32" width="8" height="5" rx="2" fill="{F}" fill-opacity=".35"/>
<rect x="44" y="48" width="8" height="5" rx="2" fill="{F}" fill-opacity=".35"/>
<rect x="44" y="64" width="8" height="5" rx="2" fill="{F}" fill-opacity=".35"/>
<rect x="44" y="80" width="8" height="5" rx="2" fill="{F}" fill-opacity=".35"/>
<rect x="60" y="32" width="70" height="5" rx="2.5" fill="{T}" fill-opacity=".8"/>
<rect x="60" y="48" width="98" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="60" y="64" width="56" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="60" y="80" width="82" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<path d="M60 74 q3 -4 6 0 t6 0 t6 0 t6 0 t6 0 t6 0 t6 0 t6 0 t6 0" stroke="{T}" stroke-width="2" fill="none"/>
<circle cx="188" cy="90" r="16" fill="{T}"/>
<rect x="186" y="80" width="4" height="12" rx="2" fill="{P}"/>
<circle cx="188" cy="97" r="2.4" fill="{P}"/>"#
);

art!(
    HTTP,
    "http",
    Hue::Violet,
    r#"<rect x="26" y="30" width="76" height="60" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="36" y="42" width="28" height="10" rx="5" fill="{T}"/>
<rect x="36" y="60" width="54" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="36" y="72" width="40" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="138" y="30" width="76" height="60" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="148" y="42" width="54" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="156" y="54" width="42" height="5" rx="2.5" fill="{T}" fill-opacity=".75"/>
<rect x="156" y="66" width="34" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="148" y="78" width="22" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<path d="M108 50 h24 m-7 -6 l7 6 -7 6" stroke="{T}" stroke-width="2.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
<path d="M132 72 h-24 m7 -6 l-7 6 7 6" stroke="{F}" stroke-width="2.5" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);

art!(
    GIT,
    "git",
    Hue::Green,
    r#"<path d="M80 100 V20" stroke="{F}" stroke-width="3" stroke-linecap="round"/>
<path d="M80 86 C80 72 130 76 130 62 V50 C130 38 80 42 80 32" stroke="{T}" stroke-width="3" fill="none"/>
<path d="M130 62 C130 52 176 58 176 46 V38" stroke="{T}" stroke-width="3" fill="none" stroke-opacity=".5"/>
<circle cx="80" cy="96" r="7" fill="{P}" stroke="{F}" stroke-width="3"/>
<circle cx="80" cy="62" r="7" fill="{P}" stroke="{F}" stroke-width="3"/>
<circle cx="80" cy="28" r="7" fill="{P}" stroke="{F}" stroke-width="3"/>
<circle cx="130" cy="62" r="7" fill="{T}"/>
<circle cx="130" cy="48" r="7" fill="{T}"/>
<circle cx="176" cy="38" r="7" fill="{T}" fill-opacity=".55"/>"#
);

art!(
    TRANSFER,
    "transfer",
    Hue::Blue,
    r#"<rect x="28" y="28" width="78" height="64" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M29 41 v-7 a5 5 0 0 1 5 -5 h66 a5 5 0 0 1 5 5 v7z" fill="{T}" fill-opacity=".85"/>
<path d="M28 58 h78 M28 75 h78 M54 41 v51 M80 41 v51" stroke="{F}" stroke-opacity=".45" stroke-width="1.5"/>
<path d="M116 60 h22 m-7 -7 l7 7 -7 7" stroke="{T}" stroke-width="3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
<path d="M152 26 h38 l16 16 v52 a4 4 0 0 1 -4 4 h-50 a4 4 0 0 1 -4 -4 v-64 a4 4 0 0 1 4 -4z" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M190 26 v16 h16" fill="none" stroke="{F}" stroke-width="2"/>
<rect x="158" y="54" width="38" height="5" rx="2.5" fill="{T}" fill-opacity=".8"/>
<rect x="158" y="66" width="32" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="158" y="78" width="38" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>"#
);

art!(
    SECURITY,
    "security",
    Hue::Green,
    r#"<rect x="30" y="38" width="40" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="30" y="56" width="30" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="30" y="74" width="36" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="170" y="38" width="40" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="176" y="56" width="34" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="172" y="74" width="38" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<path d="M120 16 L158 29 V60 C158 83 142 97 120 106 C98 97 82 83 82 60 V29 Z" fill="{T}" fill-opacity=".9"/>
<path d="M103 61 l11 11 22 -23" stroke="{P}" stroke-width="7" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);

art!(
    REPO_SETUP,
    "repo_setup",
    Hue::Teal,
    r#"<path d="M22 46 a6 6 0 0 1 6 -6 h22 l7 7 h37 a6 6 0 0 1 6 6 v36 a6 6 0 0 1 -6 6 h-66 a6 6 0 0 1 -6 -6z" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M52 70 h22" stroke="{T}" stroke-width="2.5"/>
<circle cx="48" cy="70" r="5" fill="{T}"/>
<circle cx="78" cy="70" r="5" fill="{T}"/>
<path d="M108 58 C128 58 134 36 154 36 M108 76 C128 76 134 88 154 88" stroke="{T}" stroke-width="2.5" fill="none" stroke-dasharray="5 4"/>
<path d="M162 30 v18 a18 6 0 0 0 36 0 v-18" fill="{T}" fill-opacity=".55"/>
<ellipse cx="180" cy="30" rx="18" ry="6" fill="{T}"/>
<rect x="162" y="76" width="36" height="24" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M175 83 l-5 5 5 5 M185 83 l5 5 -5 5" stroke="{T}" stroke-width="2.2" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);

art!(
    FILE_VIEWER,
    "file_viewer",
    Hue::Pink,
    r#"<rect x="62" y="16" width="74" height="88" rx="6" fill="{F}" fill-opacity=".3"/>
<rect x="94" y="28" width="96" height="76" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<circle cx="120" cy="50" r="8" fill="{T}" fill-opacity=".7"/>
<path d="M102 94 L132 64 L150 80 L163 69 L182 94 Z" fill="{T}"/>"#
);

art!(
    HISTORY,
    "history",
    Hue::Amber,
    r#"<circle cx="76" cy="60" r="32" fill="{P}" stroke="{F}" stroke-width="2.5"/>
<path d="M76 40 V60 L90 69" stroke="{T}" stroke-width="4" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
<rect x="128" y="32" width="12" height="12" rx="3" fill="{T}"/>
<rect x="148" y="35" width="62" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="128" y="54" width="12" height="12" rx="3" fill="{T}" fill-opacity=".7"/>
<rect x="148" y="57" width="50" height="6" rx="3" fill="{F}" fill-opacity=".45"/>
<rect x="128" y="76" width="12" height="12" rx="3" fill="{T}" fill-opacity=".45"/>
<rect x="148" y="79" width="56" height="6" rx="3" fill="{F}" fill-opacity=".45"/>"#
);

art!(
    BACKUP,
    "backup",
    Hue::Violet,
    r#"<path d="M62 32 v54 a34 10 0 0 0 68 0 v-54" fill="{T}" fill-opacity=".55"/>
<path d="M62 59 a34 10 0 0 0 68 0" stroke="{P}" stroke-width="2" fill="none"/>
<ellipse cx="96" cy="32" rx="34" ry="10" fill="{T}"/>
<path d="M196 64 a24 24 0 1 1 -7 -17" stroke="{F}" stroke-width="4" fill="none" stroke-linecap="round"/>
<path d="M178 46 l11 1 1 -11" stroke="{F}" stroke-width="4" fill="none" stroke-linecap="round" stroke-linejoin="round"/>"#
);

art!(
    MONITORING,
    "monitoring",
    Hue::Teal,
    r#"<rect x="24" y="24" width="124" height="74" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M34 82 L56 66 L76 74 L98 48 L118 58 L138 38 V90 H34Z" fill="{T}" fill-opacity=".18"/>
<path d="M34 82 L56 66 L76 74 L98 48 L118 58 L138 38" stroke="{T}" stroke-width="3" fill="none" stroke-linejoin="round" stroke-linecap="round"/>
<path d="M166 84 a28 28 0 0 1 56 0" stroke="{F}" stroke-opacity=".35" stroke-width="7" fill="none" stroke-linecap="round"/>
<path d="M166 84 a28 28 0 0 1 40 -25" stroke="{T}" stroke-width="7" fill="none" stroke-linecap="round"/>
<circle cx="194" cy="84" r="4" fill="{F}"/>"#
);

art!(
    PLATFORM,
    "platform",
    Hue::Blue,
    r#"<rect x="28" y="24" width="124" height="74" rx="8" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M29 39 v-6 a8 8 0 0 1 8 -8 h106 a8 8 0 0 1 8 8 v6z" fill="{F}" fill-opacity=".3"/>
<path d="M44 56 l10 8 -10 8" stroke="{T}" stroke-width="3" fill="none" stroke-linecap="round" stroke-linejoin="round"/>
<rect x="62" y="69" width="42" height="5" rx="2.5" fill="{F}" fill-opacity=".5"/>
<rect x="160" y="42" width="38" height="22" rx="11" stroke="{T}" stroke-width="4.5" fill="none"/>
<rect x="180" y="58" width="38" height="22" rx="11" stroke="{T}" stroke-width="4.5" fill="none" stroke-opacity=".6"/>"#
);

art!(
    MCP,
    "mcp",
    Hue::Violet,
    r#"<path d="M120 60 L56 32 M120 60 L56 90 M120 60 L184 32 M120 60 L184 90" stroke="{F}" stroke-width="2" stroke-dasharray="4 4"/>
<rect x="34" y="22" width="44" height="20" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="34" y="80" width="44" height="20" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="162" y="22" width="44" height="20" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<rect x="162" y="80" width="44" height="20" rx="6" fill="{P}" stroke="{F}" stroke-width="2"/>
<circle cx="120" cy="60" r="20" fill="{T}"/>
<path d="M120 48 l3.5 8.5 8.5 3.5 -8.5 3.5 -3.5 8.5 -3.5 -8.5 -8.5 -3.5 8.5 -3.5z" fill="{P}"/>"#
);

art!(
    BOOK,
    "book",
    Hue::Blue,
    r#"<path d="M120 34 C104 24 80 24 64 30 V96 C80 90 104 90 120 100 Z" fill="{P}" stroke="{F}" stroke-width="2"/>
<path d="M120 34 C136 24 160 24 176 30 V96 C160 90 136 90 120 100 Z" fill="{T}" fill-opacity=".3" stroke="{F}" stroke-width="2"/>
<rect x="76" y="44" width="32" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="76" y="58" width="28" height="5" rx="2.5" fill="{F}" fill-opacity=".45"/>
<rect x="132" y="44" width="32" height="5" rx="2.5" fill="{T}"/>"#
);

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: &[&Art] = &[
        &WHATS_NEW,
        &PROJECTS,
        &PROJECT_HOME,
        &DIAGNOSTICS,
        &HTTP,
        &GIT,
        &TRANSFER,
        &SECURITY,
        &REPO_SETUP,
        &FILE_VIEWER,
        &HISTORY,
        &BACKUP,
        &MONITORING,
        &PLATFORM,
        &MCP,
        &BOOK,
    ];

    #[test]
    fn every_illustration_renders_in_both_themes() {
        for art in ALL {
            for dark in [false, true] {
                let img = rasterize(art, dark, 240).unwrap_or_else(|| panic!("{}", art.key));
                assert_eq!(img.size, [240, 120], "{}", art.key);
                assert!(
                    img.pixels.iter().any(|p| p.a() > 0),
                    "{} rendered empty",
                    art.key
                );
                assert!(!fill_template(art, dark).contains('{'), "{}", art.key);
            }
        }
    }

    #[test]
    fn every_bundled_guide_has_a_card() {
        for guide in crate::in_app_docs::GUIDES
            .iter()
            .chain([&crate::in_app_docs::WHATS_NEW])
        {
            let (art, text) = for_guide(guide.file);
            assert_ne!(art.key, "book", "{} has no illustration", guide.file);
            assert!(!text.is_empty(), "{} has no description", guide.file);
        }
    }
}
