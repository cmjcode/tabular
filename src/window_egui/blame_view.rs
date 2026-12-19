//! Tampilan blame di File Viewer: gutter (commit, penulis, umur) di kiri
//! tiap baris, teks berwarna sintaks di kanan. Baca-saja; hanya baris yang
//! terlihat yang digambar (`show_rows`), jadi file 20 ribu baris tetap ringan.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

use super::style;
use crate::file_viewer::CodeLang;
use crate::git::blame::{self, Blame, NOT_TRACKED};

const GUTTER_W: f32 = 260.0;
const STRIPE_W: f32 = 2.0;
const FONT_SIZE: f32 = 12.5;
/// Baris lebih panjang dari ini digambar tanpa warna sintaks.
const MAX_HIGHLIGHT_LINE: usize = 2_000;

/// Blame yang sudah dimuat untuk satu file.
#[derive(Debug, Clone)]
pub struct BlameLoad {
    pub repo: PathBuf,
    /// Path relatif terhadap root repo, pemisah `/`.
    pub rel: String,
    pub blame: Arc<Blame>,
}

#[derive(Debug, Clone)]
pub enum BlameState {
    Loading,
    Ready(BlameLoad),
    Failed(String),
}

/// Aksi dari tampilan blame untuk dijalankan pemanggil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlameAction {
    OpenCommit { repo: PathBuf, hash: String },
}

/// Path relatif `file` terhadap `root` dengan pemisah `/`. Symlink (mis.
/// `/var` → `/private/var` di macOS) diselesaikan dulu bila bisa.
pub fn relative_path(root: &Path, file: &Path) -> Option<String> {
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let (root_c, file_c) = (canon(root), canon(file));
    let rel = file_c
        .strip_prefix(&root_c)
        .ok()
        .or_else(|| file.strip_prefix(root).ok())?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Muat blame `file` (dipanggil di job latar File Viewer).
pub fn load(file: &Path) -> Result<BlameLoad, String> {
    let dir = file.parent().ok_or("Not in a git repository")?;
    let repo =
        crate::git::ops::discover_root(dir).map_err(|_| "Not in a git repository".to_string())?;
    let rel = relative_path(&repo, file).ok_or("Not in a git repository")?;
    match blame::blame(&repo, &rel, None) {
        Ok(b) => Ok(BlameLoad {
            repo,
            rel,
            blame: Arc::new(b),
        }),
        Err(crate::git::GitError::Command { detail, .. }) if detail == NOT_TRACKED => {
            Err(NOT_TRACKED.to_string())
        }
        Err(e) => Err(super::git_jobs::describe(&e)),
    }
}

/// Umur singkat dari selisih detik ("3d ago").
fn age(secs: i64) -> String {
    let d = secs.max(0);
    match d {
        0..=59 => "just now".to_string(),
        60..=3599 => format!("{}m ago", d / 60),
        3600..=86_399 => format!("{}h ago", d / 3600),
        86_400..=2_591_999 => format!("{}d ago", d / 86_400),
        2_592_000..=31_535_999 => format!("{}mo ago", d / 2_592_000),
        _ => format!("{}y ago", d / 31_536_000),
    }
}

/// Potong `s` ke paling banyak `max` karakter (dengan "…").
fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Pure: label gutter per baris; None pada baris lanjutan dari commit yang
/// sama.
pub fn gutter_label(b: &Blame, line_idx: usize, now: i64) -> Option<String> {
    let line = b.lines.get(line_idx)?;
    if line_idx > 0 && b.lines.get(line_idx - 1).map(|p| p.commit) == Some(line.commit) {
        return None;
    }
    let c = b.commits.get(line.commit)?;
    if c.is_uncommitted() {
        return Some("Not committed yet".to_string());
    }
    let short: String = c.hash.chars().take(7).collect();
    Some(format!(
        "{short}  {}  {}",
        clip(&c.author, 16),
        age(now - c.author_time)
    ))
}

/// Rentang waktu commit (min, max) untuk warna garis umur.
fn time_range(b: &Blame) -> (i64, i64) {
    let times = b
        .commits
        .iter()
        .filter(|c| !c.is_uncommitted())
        .map(|c| c.author_time);
    let min = times.clone().min().unwrap_or(0);
    let max = times.max().unwrap_or(0);
    (min, max)
}

/// Warna garis umur: baru = warna info kuat, lama = redup.
fn stripe_color(
    ctx: &egui::Context,
    t: i64,
    range: (i64, i64),
    uncommitted: bool,
) -> egui::Color32 {
    let info = style::theme_info(ctx);
    if uncommitted {
        return style::theme_warning(ctx);
    }
    let span = (range.1 - range.0).max(1) as f32;
    let f = ((t - range.0) as f32 / span).clamp(0.0, 1.0);
    let muted = style::theme_muted_text(ctx).gamma_multiply(0.4);
    egui::Color32::from_rgba_unmultiplied(
        lerp(muted.r(), info.r(), f),
        lerp(muted.g(), info.g(), f),
        lerp(muted.b(), info.b(), f),
        lerp(muted.a(), info.a(), f),
    )
}

fn lerp(a: u8, b: u8, f: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * f).round() as u8
}

fn text_job(
    line: &str,
    lang: CodeLang,
    dark: bool,
    fallback: egui::Color32,
) -> egui::text::LayoutJob {
    let font = egui::FontId::monospace(FONT_SIZE);
    let text = line.replace('\t', "    ");
    if text.len() > MAX_HIGHLIGHT_LINE {
        return egui::text::LayoutJob::simple_singleline(text, font, fallback);
    }
    let mut job =
        crate::syntax_ts::highlight_line(&text, crate::syntax_ts::LanguageKind::Code(lang), dark);
    for sec in &mut job.sections {
        sec.format.font_id = font.clone();
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

/// Render blame `text` dengan data `load`.
pub fn render(
    ui: &mut egui::Ui,
    text: &str,
    load: &BlameLoad,
    lang: CodeLang,
    salt: &str,
) -> Option<BlameAction> {
    let b = &load.blame;
    let ctx = ui.ctx().clone();
    let dark = ctx.global_style().visuals.dark_mode;
    let font = egui::FontId::monospace(FONT_SIZE);
    let (char_w, row_h) = ui.fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 3.0));
    let lines: Vec<&str> = text.lines().collect();
    let longest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let now = chrono::Utc::now().timestamp();
    let range = time_range(b);
    let muted = style::theme_muted_text(&ctx);
    let text_color = ui.visuals().text_color();
    let mut action = None;
    egui::ScrollArea::both()
        .id_salt(("fv_blame", salt))
        .auto_shrink([false, false])
        .show_rows(ui, row_h, lines.len(), |ui, rows| {
            let full_w = ui
                .available_width()
                .max(GUTTER_W + 12.0 + char_w * (longest as f32 + 4.0));
            for i in rows {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(full_w, row_h), egui::Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let painter = ui.painter().clone();
                let gutter = egui::Rect::from_min_size(rect.min, egui::vec2(GUTTER_W, row_h));
                let bl = b.lines.get(i);
                let commit = bl.and_then(|l| b.commits.get(l.commit));
                if let Some(c) = commit {
                    let stripe = egui::Rect::from_min_size(gutter.min, egui::vec2(STRIPE_W, row_h));
                    painter.rect_filled(
                        stripe,
                        0.0,
                        stripe_color(&ctx, c.author_time, range, c.is_uncommitted()),
                    );
                }
                if let Some(label) = gutter_label(b, i, now) {
                    painter.with_clip_rect(gutter).text(
                        egui::pos2(gutter.left() + STRIPE_W + 6.0, gutter.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        muted,
                    );
                }
                painter.vline(
                    gutter.right(),
                    rect.y_range(),
                    egui::Stroke::new(1.0, muted.gamma_multiply(0.3)),
                );
                let galley = painter.layout_job(text_job(lines[i], lang, dark, text_color));
                painter.galley(
                    egui::pos2(
                        gutter.right() + 8.0,
                        rect.center().y - galley.size().y / 2.0,
                    ),
                    galley,
                    text_color,
                );
                if let Some(c) = commit {
                    let resp = ui.interact(
                        gutter,
                        egui::Id::new(("fv_blame_g", salt, i)),
                        egui::Sense::click(),
                    );
                    if c.is_uncommitted() {
                        let _ = resp.on_hover_text("Not committed yet");
                        continue;
                    }
                    let resp = resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_ui(|ui| {
                            ui.label(egui::RichText::new(&c.summary).strong());
                            ui.label(format!("{} <{}>", c.author, c.author_mail));
                            ui.label(super::git_view::format_unix(c.author_time));
                            ui.label(
                                egui::RichText::new(&c.hash)
                                    .family(egui::FontFamily::Monospace)
                                    .color(muted),
                            );
                            ui.label(egui::RichText::new("Click to open the commit").color(muted));
                        });
                    if resp.clicked() {
                        action = Some(BlameAction::OpenCommit {
                            repo: load.repo.clone(),
                            hash: c.hash.clone(),
                        });
                    }
                }
            }
        });
    action
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::blame::{BlameCommit, BlameLine, UNCOMMITTED};

    fn commit(hash: &str, author: &str, time: i64) -> BlameCommit {
        BlameCommit {
            hash: hash.to_string(),
            author: author.to_string(),
            author_mail: String::new(),
            author_time: time,
            summary: String::new(),
            previous: None,
            filename: "f".into(),
        }
    }

    fn line(commit: usize, n: u32) -> BlameLine {
        BlameLine {
            commit,
            orig_line: n,
            final_line: n,
        }
    }

    #[test]
    fn gutter_label_runs() {
        let now = 1_700_000_000;
        let b = Blame {
            commits: vec![
                commit(&"a".repeat(40), "Budi", now - 3 * 86_400),
                commit(&"b".repeat(40), "Sari", now - 120),
                commit(UNCOMMITTED, "Not Committed Yet", now),
            ],
            lines: vec![line(0, 1), line(0, 2), line(1, 3), line(2, 4)],
        };
        assert_eq!(
            gutter_label(&b, 0, now).as_deref(),
            Some("aaaaaaa  Budi  3d ago")
        );
        assert_eq!(gutter_label(&b, 1, now), None);
        assert_eq!(
            gutter_label(&b, 2, now).as_deref(),
            Some("bbbbbbb  Sari  2m ago")
        );
        assert_eq!(
            gutter_label(&b, 3, now).as_deref(),
            Some("Not committed yet")
        );
        assert_eq!(gutter_label(&b, 9, now), None);
    }

    #[test]
    fn relative_path_uses_slashes() {
        let root = Path::new("/no/such/repo");
        let file = root.join("src").join("main.rs");
        assert_eq!(relative_path(root, &file).as_deref(), Some("src/main.rs"));
        assert_eq!(relative_path(root, Path::new("/elsewhere/x.rs")), None);
    }
}
