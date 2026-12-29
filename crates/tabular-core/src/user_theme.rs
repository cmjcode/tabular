//! Tema aplikasi buatan user: file JSON di `<data dir>/themes/<nama>.json`.
//!
//! Tema ditumpuk di atas tema dasar (`"base": "dark"` atau `"light"`) dan
//! hanya mengganti warna yang ditulis. Semua warna berformat `#RRGGBB` atau
//! `#RRGGBBAA`. Contoh:
//!
//! ```json
//! {
//!   "name": "Nord",
//!   "base": "dark",
//!   "accent": "#88C0D0",
//!   "background": "#2E3440",
//!   "panel": "#3B4252",
//!   "text": "#ECEFF4"
//! }
//! ```
//!
//! Warna syntax editor diatur terpisah di Preferences > Editor.

use ecolor::Color32;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// File lebih besar dari ini bukan tema.
const MAX_THEME_BYTES: u64 = 64 * 1024;
/// Nama file contoh yang dibuat "Open Themes Folder".
pub const EXAMPLE_FILE: &str = "nord-example.json";

/// Tema dasar yang ditimpa.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeBase {
    #[default]
    Dark,
    Light,
}

/// Isi file tema apa adanya (warna masih teks).
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct ThemeFile {
    name: Option<String>,
    base: ThemeBase,
    accent: Option<String>,
    background: Option<String>,
    panel: Option<String>,
    text: Option<String>,
    muted_text: Option<String>,
    border: Option<String>,
    selection: Option<String>,
    widget: Option<String>,
    widget_hover: Option<String>,
}

/// Tema yang sudah divalidasi; `None` berarti pakai warna tema dasar.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct UserTheme {
    /// Nama file tanpa `.json`; kunci yang disimpan di preferensi.
    pub id: String,
    /// Nama tampilan (`name` di file, atau id).
    pub name: String,
    pub base: ThemeBase,
    pub accent: Option<Color32>,
    /// Latar jendela dan editor/grid.
    pub background: Option<Color32>,
    /// Latar panel (sidebar, menu, status bar, dialog).
    pub panel: Option<Color32>,
    pub text: Option<Color32>,
    pub muted_text: Option<Color32>,
    pub border: Option<Color32>,
    /// Latar teks terpilih; default turunan dari `accent`.
    pub selection: Option<Color32>,
    /// Latar tombol dan field.
    pub widget: Option<Color32>,
    pub widget_hover: Option<Color32>,
}

/// `#RGB`, `#RRGGBB` atau `#RRGGBBAA` (tanda `#` opsional).
pub fn parse_hex(value: &str) -> Result<Color32, String> {
    let hex = value.trim().trim_start_matches('#');
    let digits: Vec<u8> = hex
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()
        .ok_or_else(|| format!("\"{value}\" is not a hex colour"))?;
    let pair = |i: usize| digits[i] * 16 + digits[i + 1];
    match digits.len() {
        3 => Ok(Color32::from_rgb(
            digits[0] * 17,
            digits[1] * 17,
            digits[2] * 17,
        )),
        6 => Ok(Color32::from_rgb(pair(0), pair(2), pair(4))),
        8 => Ok(Color32::from_rgba_unmultiplied(
            pair(0),
            pair(2),
            pair(4),
            pair(6),
        )),
        _ => Err(format!("\"{value}\" should look like #RRGGBB or #RRGGBBAA")),
    }
}

/// Parse isi file tema. `id` adalah nama file tanpa ekstensi.
pub fn parse(id: &str, json: &str) -> Result<UserTheme, String> {
    let file: ThemeFile = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let color = |field: &str, v: &Option<String>| -> Result<Option<Color32>, String> {
        v.as_deref()
            .map(|s| parse_hex(s).map_err(|e| format!("{field}: {e}")))
            .transpose()
    };
    Ok(UserTheme {
        id: id.to_string(),
        name: file
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(id)
            .to_string(),
        base: file.base,
        accent: color("accent", &file.accent)?,
        background: color("background", &file.background)?,
        panel: color("panel", &file.panel)?,
        text: color("text", &file.text)?,
        muted_text: color("muted_text", &file.muted_text)?,
        border: color("border", &file.border)?,
        selection: color("selection", &file.selection)?,
        widget: color("widget", &file.widget)?,
        widget_hover: color("widget_hover", &file.widget_hover)?,
    })
}

/// Folder tema: `<data dir>/themes`.
pub fn themes_dir() -> PathBuf {
    crate::config::get_data_dir().join("themes")
}

/// Satu entri daftar tema: tema valid atau pesan kesalahan file-nya.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeEntry {
    pub id: String,
    pub theme: Result<UserTheme, String>,
}

/// Semua file `*.json` di `dir`, urut nama. Folder yang belum ada = kosong.
pub fn list_in(dir: &Path) -> Vec<ThemeEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<ThemeEntry> = read
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .filter_map(|p| {
            let id = p.file_stem()?.to_str()?.to_string();
            Some(ThemeEntry {
                theme: load_file(&id, &p),
                id,
            })
        })
        .collect();
    out.sort_by_key(|e| e.id.to_lowercase());
    out
}

fn load_file(id: &str, path: &Path) -> Result<UserTheme, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > MAX_THEME_BYTES {
        return Err("the file is larger than 64 KB".to_string());
    }
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    parse(id, &text)
}

/// Muat satu tema dari folder tema berdasarkan id-nya.
pub fn load_in(dir: &Path, id: &str) -> Result<UserTheme, String> {
    // Id berasal dari preferensi; jangan biarkan keluar dari folder tema.
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return Err(format!("\"{id}\" is not a theme name"));
    }
    load_file(id, &dir.join(format!("{id}.json")))
}

/// Isi file contoh, ditulis bila folder tema belum berisi tema apa pun.
pub const EXAMPLE_JSON: &str = r##"{
  "name": "Nord (example)",
  "base": "dark",
  "accent": "#88C0D0",
  "background": "#2E3440",
  "panel": "#3B4252",
  "text": "#ECEFF4",
  "muted_text": "#A3ABB9",
  "border": "#4C566A",
  "selection": "#5E81AC",
  "widget": "#434C5E",
  "widget_hover": "#4C566A"
}
"##;

/// Buat folder tema (dan file contoh bila belum ada file `.json`); kembalikan
/// path foldernya.
pub fn ensure_dir_with_example(dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if list_in(dir).is_empty() {
        let path = dir.join(EXAMPLE_FILE);
        std::fs::write(&path, EXAMPLE_JSON).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(dir.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_forms() {
        assert_eq!(parse_hex("#fff").unwrap(), Color32::WHITE);
        assert_eq!(
            parse_hex("88C0D0").unwrap(),
            Color32::from_rgb(0x88, 0xC0, 0xD0)
        );
        assert_eq!(
            parse_hex("#00000080").unwrap(),
            Color32::from_rgba_unmultiplied(0, 0, 0, 0x80)
        );
        assert!(parse_hex("#12345").is_err());
        assert!(parse_hex("red").is_err());
    }

    #[test]
    fn example_parses_and_only_written_fields_are_set() {
        let t = parse("nord", EXAMPLE_JSON).unwrap();
        assert_eq!(t.name, "Nord (example)");
        assert_eq!(t.base, ThemeBase::Dark);
        assert_eq!(t.accent, Some(Color32::from_rgb(0x88, 0xC0, 0xD0)));

        let partial = parse("mine", r##"{"base":"light","accent":"#ff8800"}"##).unwrap();
        assert_eq!(partial.name, "mine");
        assert_eq!(partial.base, ThemeBase::Light);
        assert_eq!(partial.background, None);
    }

    #[test]
    fn errors_name_the_field() {
        let e = parse("x", r#"{"accent":"blue"}"#).unwrap_err();
        assert!(e.starts_with("accent:"), "{e}");
        // Salah ketik nama field dilaporkan, bukan diabaikan diam-diam.
        assert!(parse("x", r##"{"acent":"#fff"}"##).is_err());
    }

    #[test]
    fn list_and_load_from_folder() {
        let dir = std::env::temp_dir().join(format!("tabular-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ensure_dir_with_example(&dir).unwrap();
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        std::fs::write(dir.join("notes.txt"), "ignored").unwrap();
        let list = list_in(&dir);
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["broken", "nord-example"]);
        assert!(list[0].theme.is_err());
        assert!(load_in(&dir, "nord-example").is_ok());
        assert!(load_in(&dir, "../secrets").is_err());
        // Contoh tidak ditulis ulang bila sudah ada tema.
        std::fs::remove_file(dir.join(EXAMPLE_FILE)).unwrap();
        ensure_dir_with_example(&dir).unwrap();
        assert!(!dir.join(EXAMPLE_FILE).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
