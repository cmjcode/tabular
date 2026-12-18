//! Penjaga regresi glyph di string UI:
//! - glyph yang tidak ada di font egui (tampil kotak "□") tidak boleh muncul;
//! - jumlah emoji yang dipakai sebagai ikon per file tidak boleh naik (ratchet,
//!   `tests/emoji_icon_baseline.txt`). Pakai `egui_icons::icons::ICON_*`.
//!
//! Daftar glyph diambil dari audit cakupan font (Proportional + Monospace).

use std::collections::BTreeMap;
use std::path::Path;

/// Karakter yang terbukti tidak ada di font manapun yang dimuat Tabular.
const MISSING_GLYPHS: &[char] = &[
    '\u{2715}', // ✕
    '\u{2325}', // ⌥
    '\u{2303}', // ⌃
    // Tidak ada di Proportional maupun fallback Hack (audit fontTools 2026-10).
    '\u{2713}',  // ✓
    '\u{2717}',  // ✗
    '\u{1F9E9}', // 🧩
    '\u{1F91D}', // 🤝
    '\u{1F9F9}', // 🧹
    '\u{1F6D1}', // 🛑
    '\u{1F9E0}', // 🧠
    '\u{1F5C2}', // 🗂
    '\u{1F590}', // 🖐
    '\u{1F6E2}', // 🛢
    '\u{1F573}', // 🕳
    '\u{1F9FE}', // 🧾
];

/// File yang memakai glyph itu sebagai input parser, bukan teks yang digambar.
const ALLOWED_FILES: &[&str] = &["keymap.rs"];

/// File yang sengaja memetakan sesuatu ke emoji: `git_graph_text.rs` mengubah
/// shortcode gitmoji di pesan commit menjadi emoji (lihat dokumen modulnya).
const EMOJI_ALLOWED_FILES: &[&str] = &["keymap.rs", "window_egui/git_graph_text.rs"];

const LOG_MACROS: &[&str] = &[
    "debug!(",
    "info!(",
    "warn!(",
    "error!(",
    "trace!(",
    "println!(",
    "eprintln!(",
    "print!(",
    "eprint!(",
];

/// Selisih kedalaman kurung di `s`, di luar string literal.
fn paren_delta(s: &str) -> i32 {
    let mut depth = 0;
    let mut in_str = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' if in_str => {
                chars.next();
            }
            '"' => in_str = !in_str,
            '(' if !in_str => depth += 1,
            ')' if !in_str => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Posisi awal pemanggilan makro log/print di baris (bukan bagian identifier lain).
fn log_macro_start(line: &str) -> Option<usize> {
    LOG_MACROS
        .iter()
        .filter_map(|m| {
            line.match_indices(m).find_map(|(i, _)| {
                let prev = line[..i].chars().next_back();
                let ok = prev.is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
                ok.then_some(i)
            })
        })
        .min()
}

/// Baris kode produksi `(nomor baris 1-based, teks)`: berhenti di modul test
/// (bukan di `#[cfg(test)]` satu item), lewati komentar, atribut, dan seluruh
/// pemanggilan makro log/print (bisa beberapa baris).
fn production_lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut log_depth = 0;
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if log_depth > 0 {
            log_depth += paren_delta(line);
            continue;
        }
        if t.starts_with("#[cfg(test)]")
            && lines
                .get(i + 1)
                .is_some_and(|next| next.trim_start().starts_with("mod "))
        {
            break;
        }
        if t.starts_with("//") || t.starts_with('*') || t.starts_with("/*") || t.starts_with("#[") {
            continue;
        }
        if let Some(start) = log_macro_start(line) {
            let depth = paren_delta(&line[start..]);
            if depth > 0 {
                log_depth = depth;
            }
            // Bagian sebelum makro tetap kode produksi.
            out.push((i + 1, &line[..start]));
            continue;
        }
        out.push((i + 1, line));
    }
    out
}

/// Isi string literal di satu baris (tanda kutip di dalam char literal `'"'`
/// diabaikan).
fn string_literals(line: &str) -> Vec<String> {
    let cleaned = line.replace("'\"'", "' '").replace("'\\\"'", "' '");
    let mut out = Vec::new();
    let mut cur: Option<String> = None;
    let mut chars = cleaned.chars();
    while let Some(c) = chars.next() {
        match (&mut cur, c) {
            (Some(s), '\\') => {
                if let Some(n) = chars.next() {
                    s.push('\\');
                    s.push(n);
                }
            }
            (Some(_), '"') => out.push(cur.take().unwrap_or_default()),
            (Some(s), c) => s.push(c),
            (None, '"') => cur = Some(String::new()),
            (None, _) => {}
        }
    }
    out
}

fn is_emoji_icon(c: char) -> bool {
    let u = c as u32;
    u == 0x2139
        || ((0x2300..=0x23FF).contains(&u) && u != 0x2318)
        || (0x2460..=0x27BF).contains(&u)
        || (0x2B00..=0x2BFF).contains(&u)
        || (0x1F000..=0x1FAFF).contains(&u)
}

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

fn rel(path: &Path, src: &Path) -> String {
    path.strip_prefix(src)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn src_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

#[test]
fn ui_strings_do_not_use_missing_glyphs() {
    let src = src_dir();
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut hits = Vec::new();
    for path in files {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if ALLOWED_FILES.contains(&name) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (no, line) in production_lines(&text) {
            if let Some(c) = line.chars().find(|c| MISSING_GLYPHS.contains(c)) {
                hits.push(format!("{}:{}: U+{:04X}", path.display(), no, c as u32));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "Glyph tanpa font (tampil kotak) ditemukan; ganti dengan egui_icons::icons::ICON_*:\n{}",
        hits.join("\n")
    );
}

/// Jumlah emoji-sebagai-ikon per file (path relatif ke `src/`).
fn emoji_counts() -> BTreeMap<String, usize> {
    let src = src_dir();
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    let mut out = BTreeMap::new();
    for path in files {
        let r = rel(&path, &src);
        if EMOJI_ALLOWED_FILES.contains(&r.as_str()) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let n: usize = production_lines(&text)
            .into_iter()
            .flat_map(|(_, line)| string_literals(line))
            .map(|s| s.chars().filter(|c| is_emoji_icon(*c)).count())
            .sum();
        if n > 0 {
            out.insert(format!("src/{r}"), n);
        }
    }
    out
}

fn emoji_baseline() -> BTreeMap<String, usize> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/emoji_icon_baseline.txt");
    let text = std::fs::read_to_string(path).expect("tests/emoji_icon_baseline.txt is missing");
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let (path, count) = l.rsplit_once(' ')?;
            Some((path.trim().to_string(), count.parse().ok()?))
        })
        .collect()
}

#[test]
fn emoji_icons_do_not_grow() {
    let found = emoji_counts();
    let base = emoji_baseline();
    let mut problems = Vec::new();
    for (path, n) in &found {
        match base.get(path) {
            None => problems.push(format!(
                "{path}: {n} emoji used as icons (baseline 0). Use egui_icons::icons::ICON_* instead."
            )),
            Some(b) if n > b => problems.push(format!(
                "{path}: {n} emoji used as icons (baseline {b}). Use egui_icons::icons::ICON_* instead."
            )),
            Some(b) if n < b => problems.push(format!(
                "{path}: baseline is {b} but only {n} remain; lower the baseline."
            )),
            _ => {}
        }
    }
    for (path, b) in &base {
        if !found.contains_key(path) {
            problems.push(format!(
                "{path}: baseline is {b} but only 0 remain; lower the baseline."
            ));
        }
    }
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

/// Cetak jumlah saat ini dalam format baseline:
/// `cargo test --test ui_glyph_coverage -- --ignored --nocapture`.
#[test]
#[ignore]
fn print_emoji_baseline() {
    let found = emoji_counts();
    let total: usize = found.values().sum();
    println!("# total {total} in {} files", found.len());
    for (path, n) in found {
        println!("{path} {n}");
    }
}

#[test]
fn scanner_skips_logs_comments_and_test_modules() {
    let text = "fn a() { label(\"\u{1F50D} Find\"); }\n\
                // \u{1F50D} comment\n\
                log::info!(\n    \"\u{1F50D} {}\",\n    x\n);\n\
                #[cfg(test)]\nfn helper() { label(\"\u{1F4CB}\"); }\n\
                #[cfg(test)]\nmod tests {\n    fn t() { label(\"\u{1F4CB}\"); }\n}\n";
    let n: usize = production_lines(text)
        .into_iter()
        .flat_map(|(_, l)| string_literals(l))
        .map(|s| s.chars().filter(|c| is_emoji_icon(*c)).count())
        .sum();
    // 🔍 di fn a dan 📋 di helper cfg(test) satu item; log, komentar, modul test dilewati.
    assert_eq!(n, 2);
    assert!(!is_emoji_icon('\u{2318}'));
}

/// `U+FE0F` (variation selector emoji, mis. "✏️") TIDAK digambar sebagai kotak:
/// font bawaan egui 0.36 memetakannya ke glyph tanpa ukuran dan tanpa lebar,
/// sedangkan glyph yang benar-benar hilang (✕) memakai glyph pengganti
/// berukuran. Karena itu `U+FE0F` tidak masuk `MISSING_GLYPHS`. Bila egui kelak
/// menggambarnya, tes ini gagal: tambahkan ke `MISSING_GLYPHS` dan hapus dari
/// string UI.
#[test]
fn variation_selector_is_invisible() {
    use eframe::egui;
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    // (lebar uv, advance) glyph kedua pada "A<c>".
    let second_glyph = |c: char| {
        ctx.fonts_mut(|f| {
            let g = f.layout_no_wrap(
                format!("A{c}"),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            );
            let gl = &g.rows[0].row.glyphs[1];
            (gl.uv_rect.size.x, gl.advance_width)
        })
    };
    let (box_uv, box_advance) = second_glyph('\u{2715}');
    assert!(
        box_uv > 0.0 && box_advance > 0.0,
        "✕ should draw the replacement box"
    );
    assert_eq!(second_glyph('\u{FE0F}'), (0.0, 0.0));
}

/// Ikon egui_icons yang dipakai pengganti emoji (Wave 1E) harus punya glyph
/// sungguhan di font ikon yang didaftarkan aplikasi, bukan kotak pengganti.
/// Pembanding: posisi uv glyph pengganti (✕ tidak ada di font manapun).
#[test]
fn wave_1e_icons_have_real_glyphs() {
    use eframe::egui;
    use egui_icons::icons::*;
    let ctx = egui::Context::default();
    ctx.add_font(egui_icons::font_insert());
    ctx.add_font(egui_icons::font_insert_mdi());
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    let uv_min = |s: &str| {
        ctx.fonts_mut(|f| {
            let g = f.layout_no_wrap(
                format!("A{s}"),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            );
            g.rows[0].row.glyphs[1].uv_rect.min
        })
    };
    let replacement = uv_min("\u{2715}");
    // Pemeriksaan diri: codepoint yang tak terisi juga jatuh ke kotak pengganti.
    assert_eq!(uv_min("\u{10FFFD}"), replacement);
    let icons = [
        ("MONITOR_HEART", ICON_MONITOR_HEART),
        ("ACCOUNT_GROUP", ICON_ACCOUNT_GROUP),
        ("DOLPHIN", ICON_DOLPHIN),
        ("ELEPHANT", ICON_ELEPHANT),
        ("FILE_DOCUMENT_OUTLINE", ICON_FILE_DOCUMENT_OUTLINE),
        ("MEMORY", ICON_MEMORY),
        ("LEAF", ICON_LEAF),
        ("PUBLIC", ICON_PUBLIC),
        ("SEARCH", ICON_SEARCH),
        ("BOLT", ICON_BOLT),
        ("PUSH_PIN", ICON_PUSH_PIN),
        ("TAB", ICON_TAB),
        ("HOURGLASS_EMPTY", ICON_HOURGLASS_EMPTY),
        ("ERROR", ICON_ERROR),
        ("INVENTORY_2", ICON_INVENTORY_2),
        ("SITEMAP", ICON_SITEMAP),
        ("TABLE", ICON_TABLE),
        ("SETTINGS_BACKUP_RESTORE", ICON_SETTINGS_BACKUP_RESTORE),
        ("DOWNLOAD", ICON_DOWNLOAD),
        ("REFRESH", ICON_REFRESH),
        ("POWER_OFF", ICON_POWER_OFF),
        ("EDIT", ICON_EDIT),
        ("EDIT_NOTE", ICON_EDIT_NOTE),
        ("LINK", ICON_LINK),
        ("PLAY_ARROW", ICON_PLAY_ARROW),
        ("STOP", ICON_STOP),
        ("ADD", ICON_ADD),
        ("FOLDER", ICON_FOLDER),
        ("FOLDER_OPEN", ICON_FOLDER_OPEN),
        ("DIFFERENCE", ICON_DIFFERENCE),
        ("SAVE", ICON_SAVE),
        ("DELETE", ICON_DELETE),
        ("CONTENT_COPY", ICON_CONTENT_COPY),
        ("DESCRIPTION", ICON_DESCRIPTION),
        ("DATABASE", ICON_DATABASE),
        ("SHIELD", ICON_SHIELD),
        ("SHIELD_CROWN", ICON_SHIELD_CROWN),
        ("PERSON", ICON_PERSON),
        ("CIRCLE", ICON_CIRCLE),
        ("WARNING", ICON_WARNING),
        ("CHECK_CIRCLE", ICON_CHECK_CIRCLE),
        ("CLOSE", ICON_CLOSE),
        ("VISIBILITY", ICON_VISIBILITY),
        ("LOCK", ICON_LOCK),
        ("KEY", ICON_KEY),
        ("ROCKET_LAUNCH", ICON_ROCKET_LAUNCH),
        ("MENU_BOOK", ICON_MENU_BOOK),
        ("ARROW_DROP_UP", ICON_ARROW_DROP_UP),
        ("ARROW_DROP_DOWN", ICON_ARROW_DROP_DOWN),
        ("TIMER", ICON_TIMER),
        ("IMAGE", ICON_IMAGE),
        ("ACCOUNT_TREE", ICON_ACCOUNT_TREE),
        ("FIT_SCREEN", ICON_FIT_SCREEN),
        ("DNS", ICON_DNS),
        ("COMPRESS", ICON_COMPRESS),
        ("FUNCTIONS", ICON_FUNCTIONS),
        ("ARROW_DOWNWARD", ICON_ARROW_DOWNWARD),
        ("ARROW_UPWARD", ICON_ARROW_UPWARD),
        ("TABLE_CHART", ICON_TABLE_CHART),
        ("ZOOM_IN", ICON_ZOOM_IN),
        ("ZOOM_OUT", ICON_ZOOM_OUT),
        ("FILTER_LIST", ICON_FILTER_LIST),
        ("ADD_BOX", ICON_ADD_BOX),
        ("INDETERMINATE_CHECK_BOX", ICON_INDETERMINATE_CHECK_BOX),
        ("CHEVRON_RIGHT", ICON_CHEVRON_RIGHT),
        ("EXPAND_MORE", ICON_EXPAND_MORE),
        ("DATA_OBJECT", ICON_DATA_OBJECT),
        ("DATA_ARRAY", ICON_DATA_ARRAY),
        ("ALERT_CIRCLE", ICON_ALERT_CIRCLE),
        ("ALERT", ICON_ALERT),
        ("INFORMATION_OUTLINE", ICON_INFORMATION_OUTLINE),
        // Split view.
        ("VERTICAL_SPLIT", ICON_VERTICAL_SPLIT),
        ("SWAP_HORIZ", ICON_SWAP_HORIZ),
        ("CHAT_BUBBLE_OUTLINE", ICON_CHAT_BUBBLE_OUTLINE),
    ];
    let missing: Vec<&str> = icons
        .iter()
        .filter(|(_, icon)| uv_min(icon.codepoint) == replacement)
        .map(|(name, _)| *name)
        .collect();
    assert!(missing.is_empty(), "icons drawn as a box: {missing:?}");
}
