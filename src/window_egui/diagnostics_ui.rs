//! Tampilan diagnostik live di Query Editor: garis bergelombang di bawah
//! teks yang salah, penanda di gutter, kartu hover berisi penjelasan, contoh,
//! dan quick fix yang bisa diklik, serta
//! popup Problems yang muncul di baris error tempat kursor berada (badge
//! jumlah problem di pojok kiri bawah editor).
//!
//! Penanda gutter digambar dengan painter (bukan glyph) supaya tidak pernah
//! tampil sebagai kotak kosong; ikon teks memakai `egui_icons`.

use eframe::egui;
use egui::text::CCursor;

use super::Tabular;
use super::diagnostics_jobs;
use super::editor_info_card;
use crate::query_tools::{LintMessage, LintSeverity};

/// Batas penanda yang digambar per frame (teks besar dengan ribuan error).
const MAX_PAINTED: usize = 400;

fn color(ctx: &egui::Context, severity: &LintSeverity) -> egui::Color32 {
    match severity {
        LintSeverity::Error => super::style::theme_danger(ctx),
        LintSeverity::Warning => super::style::theme_warning(ctx),
        LintSeverity::Info => super::style::theme_info(ctx),
    }
}

pub(crate) fn icon(severity: &LintSeverity) -> &'static str {
    match severity {
        LintSeverity::Error => egui_icons::icons::ICON_ERROR.codepoint,
        LintSeverity::Warning => egui_icons::icons::ICON_WARNING.codepoint,
        LintSeverity::Info => egui_icons::icons::ICON_INFO.codepoint,
    }
}

fn rank(severity: &LintSeverity) -> u8 {
    match severity {
        LintSeverity::Error => 2,
        LintSeverity::Warning => 1,
        LintSeverity::Info => 0,
    }
}

/// Offset byte (urut naik) → index karakter, satu kali jalan.
fn char_indices_for(text: &str, offsets: &[usize]) -> Vec<usize> {
    let mut out = Vec::with_capacity(offsets.len());
    let mut chars = 0usize;
    let mut byte = 0usize;
    let mut iter = text.char_indices().peekable();
    for &target in offsets {
        while byte < target {
            match iter.next() {
                Some((_, c)) => {
                    byte += c.len_utf8();
                    chars += 1;
                }
                None => break,
            }
        }
        out.push(chars);
    }
    out
}

fn char_to_byte(text: &str, ci: usize) -> usize {
    text.char_indices().nth(ci).map_or(text.len(), |(b, _)| b)
}

fn wavy(painter: &egui::Painter, x0: f32, x1: f32, y: f32, color: egui::Color32) {
    let x1 = x1.max(x0 + 4.0);
    let (step, amp) = (2.0, 1.4);
    let mut pts = Vec::with_capacity(((x1 - x0) / step) as usize + 2);
    let mut x = x0;
    let mut up = true;
    while x < x1 {
        pts.push(egui::pos2(x, if up { y - amp } else { y + amp }));
        x += step;
        up = !up;
    }
    pts.push(egui::pos2(x1, if up { y - amp } else { y + amp }));
    painter.add(egui::Shape::line(pts, egui::Stroke::new(1.1, color)));
}

/// Gambar penanda di atas galley editor. Dipanggil setelah TextEdit dirender.
pub(crate) fn paint(
    tabular: &Tabular,
    ui: &egui::Ui,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    clip: egui::Rect,
    gutter: Option<egui::Rect>,
) {
    let items = &tabular.diagnostics.items;
    if items.is_empty() {
        return;
    }
    let text = tabular.editor.text.as_str();
    let ctx = ui.ctx().clone();
    let painter = ui.painter().with_clip_rect(clip);
    let with_span: Vec<&LintMessage> = items
        .iter()
        .filter(|m| m.span.as_ref().is_some_and(|r| r.end <= text.len()))
        .take(MAX_PAINTED)
        .collect();
    let mut offsets: Vec<usize> = with_span
        .iter()
        .flat_map(|m| {
            let r = m.span.clone().unwrap_or_default();
            [r.start, r.end]
        })
        .collect();
    let mut order: Vec<usize> = (0..offsets.len()).collect();
    order.sort_by_key(|&i| offsets[i]);
    let sorted: Vec<usize> = order.iter().map(|&i| offsets[i]).collect();
    let chars = char_indices_for(text, &sorted);
    for (k, &i) in order.iter().enumerate() {
        offsets[i] = chars[k];
    }
    // Baris galley → severity tertinggi (untuk gutter) + pesan.
    let mut gutter_rows: std::collections::BTreeMap<usize, (u8, Vec<&LintMessage>)> =
        Default::default();
    for (n, m) in with_span.iter().enumerate() {
        let (mut sc, mut ec) = (offsets[2 * n], offsets[2 * n + 1]);
        if ec <= sc {
            // Rentang kosong: tandai satu karakter (atau karakter sebelumnya di akhir teks).
            if sc > 0 && sc >= text.chars().count() {
                sc -= 1;
            }
            ec = sc + 1;
        }
        let start = galley.layout_from_cursor(CCursor::new(sc));
        let end = galley.layout_from_cursor(CCursor::new(ec));
        let col = color(&ctx, &m.severity);
        for row_idx in start.row..=end.row.min(galley.rows.len().saturating_sub(1)) {
            let Some(row) = galley.rows.get(row_idx) else {
                break;
            };
            let rect = row.rect().translate(galley_pos.to_vec2());
            // Baris di dalam lipatan (tinggi 0): penandanya pindah ke badge lipatan.
            if rect.height() < 1.0 || rect.bottom() < clip.top() || rect.top() > clip.bottom() {
                continue;
            }
            let x0 = if row_idx == start.row {
                galley_pos.x + galley.pos_from_cursor(CCursor::new(sc)).min.x
            } else {
                rect.left()
            };
            let x1 = if row_idx == end.row {
                galley_pos.x + galley.pos_from_cursor(CCursor::new(ec)).min.x
            } else {
                rect.right()
            };
            wavy(&painter, x0, x1, rect.bottom() - 1.0, col);
        }
        let entry = gutter_rows.entry(start.row).or_insert((0, Vec::new()));
        entry.0 = entry.0.max(rank(&m.severity) + 1);
        entry.1.push(m);
    }

    // Penanda gutter + tooltip baris.
    if let Some(gutter) = gutter {
        let gpainter = ui
            .painter()
            .with_clip_rect(gutter.intersect(clip.expand2(egui::vec2(gutter.width() + 4.0, 0.0))));
        for (row_idx, (level, msgs)) in &gutter_rows {
            let Some(row) = galley.rows.get(*row_idx) else {
                continue;
            };
            let rect = row.rect().translate(galley_pos.to_vec2());
            if rect.height() < 1.0 || rect.bottom() < clip.top() || rect.top() > clip.bottom() {
                continue;
            }
            let center = egui::pos2(gutter.left() + 7.0, rect.center().y);
            let sev = match level {
                3 => LintSeverity::Error,
                2 => LintSeverity::Warning,
                _ => LintSeverity::Info,
            };
            let col = color(&ctx, &sev);
            match sev {
                LintSeverity::Warning => {
                    let r = 4.0;
                    gpainter.add(egui::Shape::convex_polygon(
                        vec![
                            center + egui::vec2(0.0, -r),
                            center + egui::vec2(r, r * 0.8),
                            center + egui::vec2(-r, r * 0.8),
                        ],
                        col,
                        egui::Stroke::NONE,
                    ));
                }
                _ => {
                    gpainter.circle_filled(center, 3.5, col);
                }
            }
            let hit =
                egui::Rect::from_center_size(center, egui::vec2(14.0, rect.height().max(12.0)));
            let resp = ui.interact(
                hit,
                ui.id().with(("diag_gutter", *row_idx)),
                egui::Sense::hover(),
            );
            if resp.hovered() {
                let msgs = msgs.clone();
                resp.on_hover_ui(|ui| tooltip_body(ui, &msgs, tabular));
            }
        }
    }
}

/// Ringkasan diagnostik untuk tooltip penanda gutter (tidak bisa diklik).
fn tooltip_body(ui: &mut egui::Ui, msgs: &[&LintMessage], tabular: &Tabular) {
    ui.set_max_width(CARD_WIDTH);
    for (i, m) in msgs.iter().take(6).enumerate() {
        if i > 0 {
            ui.separator();
        }
        let card = card_for(ui.ctx(), m, tabular, false);
        editor_info_card::show(ui, &card, CARD_WIDTH, false);
    }
    ui.label(
        egui::RichText::new(format!(
            "Hover the underline for details, or press {}.",
            tabular.keymap.label(crate::keymap::Action::ShowHover)
        ))
        .small()
        .weak(),
    );
}

/// Isi kartu penjelasan untuk satu diagnostik. `full = false` untuk
/// ringkasan (tanpa penjelasan panjang, contoh, dan tautan).
fn card_for(
    ctx: &egui::Context,
    m: &LintMessage,
    tabular: &Tabular,
    full: bool,
) -> editor_info_card::InfoCard {
    use editor_info_card::{Example, FixPayload, FooterLink, InfoCard, Paragraph};
    let mut card = InfoCard {
        icon: icon(&m.severity).to_string(),
        icon_color: Some(color(ctx, &m.severity)),
        title: m.code.map_or_else(
            || severity_label(&m.severity).to_string(),
            |c| c.title().to_string(),
        ),
        badge: m.code.map(|c| c.id().to_string()),
        ..Default::default()
    };
    let mut subtitle = vec![format!(
        "{} · {}",
        severity_label(&m.severity),
        m.source.label()
    )];
    if let Some(sc) = &m.server_code {
        subtitle.push(sc.clone());
    }
    card.subtitle = Some(subtitle.join(" · "));
    card.paragraphs.push(Paragraph::Strong(m.message.clone()));
    if let Some(hint) = &m.hint {
        card.paragraphs.push(Paragraph::Weak(hint.clone()));
    }
    if full {
        if let Some(code) = m.code {
            card.paragraphs
                .push(Paragraph::Normal(code.explanation().to_string()));
            if let Some((wrong, right)) = code.example() {
                card.example = Some(Example::WrongRight(wrong.to_string(), right.to_string()));
            }
        }
        card.related = m
            .related
            .iter()
            .map(|r| (r.span.start, r.label.clone()))
            .collect();
    }
    for s in m.suggestions.iter().take(3) {
        let label = match m.code {
            Some(c) => c.fix_label(s),
            None if s.is_empty() => "Remove it".to_string(),
            None => format!("Use {s}"),
        };
        card.fixes
            .push((label, FixPayload::Replace(m.clone(), s.clone())));
    }
    if let Some(sql) = &m.fix {
        card.fixes.push((
            "Copy suggested SQL".to_string(),
            FixPayload::CopySql(sql.clone()),
        ));
    }
    if full && let Some(code) = m.code {
        card.footer.push(FooterLink::LearnMore(code.help_url()));
        card.footer
            .push(FooterLink::Copy(format!("{}: {}", code.id(), m.message)));
        if code.is_lint() {
            card.footer
                .push(FooterLink::HideRule(code.id().to_string()));
        }
    } else if full {
        card.footer.push(FooterLink::Copy(m.message.clone()));
    }
    if !full && !m.suggestions.is_empty() {
        card.paragraphs.push(Paragraph::Weak(format!(
            "Quick fix: {}",
            tabular.keymap.label(crate::keymap::Action::QuickFix)
        )));
    }
    card
}

fn severity_label(severity: &LintSeverity) -> &'static str {
    match severity {
        LintSeverity::Error => "Error",
        LintSeverity::Warning => "Warning",
        LintSeverity::Info => "Suggestion",
    }
}

/// Jeda pointer diam di atas teks bertanda sebelum kartu dibuka.
const HOVER_INTENT: std::time::Duration = std::time::Duration::from_millis(300);
const CARD_WIDTH: f32 = 440.0;

/// Diagnostik yang rentangnya memuat `byte` (rentang kosong = satu karakter).
fn hits_at(items: &[LintMessage], byte: usize) -> Vec<&LintMessage> {
    items
        .iter()
        .filter(|m| {
            m.span
                .as_ref()
                .is_some_and(|r| r.start <= byte && byte < r.end.max(r.start + 1))
        })
        .collect()
}

/// Rect teks rentang `span` pada baris galley `row_hint` (atau seluruh baris
/// bila rentang melewati beberapa baris).
fn span_rect(
    text: &str,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    span: &std::ops::Range<usize>,
) -> Option<egui::Rect> {
    let end = span.end.max(span.start + 1).min(text.len());
    let start = span.start.min(end);
    let ci = char_indices_for(text, &[start, end]);
    let a = galley.pos_from_cursor(CCursor::new(ci[0]));
    let b = galley.pos_from_cursor(CCursor::new(ci[1].max(ci[0] + 1)));
    let rect = if (a.center().y - b.center().y).abs() < 1.0 {
        egui::Rect::from_min_max(a.min, egui::pos2(b.min.x.max(a.min.x + 6.0), a.max.y))
    } else {
        let row = galley.layout_from_cursor(CCursor::new(ci[0])).row;
        galley.rows.get(row)?.rect()
    };
    Some(rect.translate(galley_pos.to_vec2()))
}

/// Kartu hover diagnostik: dibuka setelah pointer diam [`HOVER_INTENT`] di
/// atas teks bertanda (atau lewat perintah Show Hover Info), tetap terbuka
/// selama pointer berada di teks itu atau di kartunya sehingga tombol quick
/// fix dan tautan bisa diklik. Dipanggil setelah [`paint`].
pub(crate) fn hover(
    tabular: &mut Tabular,
    ui: &egui::Ui,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    response: &egui::Response,
) {
    let ctx = ui.ctx().clone();
    if tabular.diagnostics.items.is_empty() {
        if tabular.diagnostics.hover.open.is_some() || tabular.diagnostics.hover.pin_request {
            tabular.diagnostics.hover = Default::default();
        }
        return;
    }
    let now = std::time::Instant::now();
    let text = tabular.editor.text.as_str();

    // Perintah keyboard: buka kartu di kursor.
    if std::mem::take(&mut tabular.diagnostics.hover.pin_request) {
        let byte = tabular.cursor_position.min(text.len());
        let span = tabular.diagnostics.at(byte).and_then(|m| m.span.clone());
        if let Some(span) = span
            && let Some(anchor) = span_rect(text, galley, galley_pos, &span)
        {
            tabular.diagnostics.hover.open = Some(diagnostics_jobs::OpenHover {
                byte: span.start,
                anchor,
                card: None,
                pinned: true,
                text_hash: crate::query_diagnostics::hash_text(text),
            });
        }
    }

    // Diagnostik di bawah pointer (hanya bila pointer di atas teks editor).
    let under_pointer: Option<(usize, std::ops::Range<usize>)> =
        response.hover_pos().and_then(|pointer| {
            let cursor = galley.cursor_from_pos(pointer - galley_pos);
            let row = galley.layout_from_cursor(cursor).row;
            let on_row = galley.rows.get(row).is_some_and(|r| {
                r.rect()
                    .translate(galley_pos.to_vec2())
                    .expand(1.0)
                    .contains(pointer)
            });
            if !on_row {
                return None;
            }
            let byte = char_to_byte(text, cursor.index.0);
            hits_at(&tabular.diagnostics.items, byte)
                .first()
                .and_then(|m| m.span.clone())
                .map(|r| (byte, r))
        });

    // Tutup kartu yang sudah tidak relevan.
    if let Some(open) = &tabular.diagnostics.hover.open {
        let latest = ctx.pointer_latest_pos();
        let in_card = |p: egui::Pos2| open.card.is_some_and(|c| c.expand(8.0).contains(p));
        let in_anchor = |p: egui::Pos2| open.anchor.expand(4.0).contains(p);
        let pressed_outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx.pointer_interact_pos().is_none_or(|p| !in_card(p));
        let left = !open.pinned && latest.is_none_or(|p| !in_card(p) && !in_anchor(p));
        let escaped = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let changed = open.text_hash != crate::query_diagnostics::hash_text(text);
        if left || pressed_outside || escaped || changed {
            tabular.diagnostics.hover.open = None;
            tabular.diagnostics.hover.candidate = None;
        }
    }

    // Hover intent: buka setelah pointer diam di atas teks bertanda.
    if tabular.diagnostics.hover.open.is_none() {
        match under_pointer {
            Some((byte, span)) => {
                let same = tabular
                    .diagnostics
                    .hover
                    .candidate
                    .is_some_and(|(s, _)| s == span.start);
                if !same {
                    tabular.diagnostics.hover.candidate = Some((span.start, now));
                    ctx.request_repaint_after(HOVER_INTENT);
                } else if let Some((_, since)) = tabular.diagnostics.hover.candidate
                    && now.duration_since(since) >= HOVER_INTENT
                    && !ctx.input(|i| i.pointer.any_down())
                {
                    if let Some(anchor) = span_rect(text, galley, galley_pos, &span) {
                        tabular.diagnostics.hover.open = Some(diagnostics_jobs::OpenHover {
                            byte,
                            anchor,
                            card: None,
                            pinned: false,
                            text_hash: crate::query_diagnostics::hash_text(text),
                        });
                    }
                } else {
                    ctx.request_repaint_after(HOVER_INTENT);
                }
            }
            None => tabular.diagnostics.hover.candidate = None,
        }
    }

    let Some(open) = &tabular.diagnostics.hover.open else {
        return;
    };
    let hits: Vec<LintMessage> = hits_at(&tabular.diagnostics.items, open.byte)
        .into_iter()
        .take(4)
        .cloned()
        .collect();
    if hits.is_empty() {
        tabular.diagnostics.hover.open = None;
        return;
    }
    let screen = ctx.content_rect();
    let card_h = open.card.map_or(220.0, |c| c.height());
    let mut pos = egui::pos2(open.anchor.left(), open.anchor.bottom() + 2.0);
    if pos.y + card_h > screen.bottom() - 8.0 && open.anchor.top() - card_h - 2.0 > screen.top() {
        pos.y = open.anchor.top() - card_h - 2.0;
    }
    pos.x = pos
        .x
        .min(screen.right() - CARD_WIDTH - 24.0)
        .max(screen.left() + 4.0);

    let cards: Vec<editor_info_card::InfoCard> = hits
        .iter()
        .map(|m| card_for(&ctx, m, tabular, true))
        .collect();
    let mut actions: Vec<editor_info_card::CardAction> = Vec::new();
    let area = egui::Area::new(egui::Id::new("diag_hover_card"))
        .order(egui::Order::Tooltip)
        .fixed_pos(pos)
        .constrain(true)
        .show(&ctx, |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(CARD_WIDTH);
                egui::ScrollArea::vertical()
                    .max_height(420.0)
                    .auto_shrink([true, true])
                    .show(ui, |ui| {
                        for (i, card) in cards.iter().enumerate() {
                            if i > 0 {
                                ui.separator();
                            }
                            actions.extend(editor_info_card::show(ui, card, CARD_WIDTH, true));
                        }
                    });
            });
        });
    if let Some(open) = tabular.diagnostics.hover.open.as_mut() {
        open.card = Some(area.response.rect);
    }
    run_card_actions(tabular, &ctx, actions);
}

/// Jalankan aksi dari kartu (setelah kartu selesai digambar).
pub(crate) fn run_card_actions(
    tabular: &mut Tabular,
    ctx: &egui::Context,
    actions: Vec<editor_info_card::CardAction>,
) {
    use editor_info_card::CardAction;
    for action in actions {
        match action {
            CardAction::ApplyFix(item, s) => {
                diagnostics_jobs::apply_quick_fix(tabular, &item, &s);
                tabular.diagnostics.hover = Default::default();
            }
            CardAction::CopyText(text) => {
                ctx.copy_text(text);
                tabular.toasts.info("Copied to the clipboard.");
            }
            CardAction::MoveCursor(pos) => {
                diagnostics_jobs::move_cursor(tabular, pos);
                tabular.diagnostics.hover = Default::default();
            }
            CardAction::OpenUrl(url) => {
                if let Err(e) = crate::url_opener::open_url(&url) {
                    tabular
                        .toasts
                        .error(format!("Could not open the documentation: {e}"));
                }
            }
            CardAction::HideRule(id) => diagnostics_jobs::hide_rule(tabular, &id),
        }
    }
}

/// Aksi dari panel Problems (dijalankan setelah panel selesai digambar).
enum PanelAction {
    Toggle,
    Close,
    Goto(usize),
    Step(bool),
    Fix(LintMessage, String),
    SetEnabled(bool),
}

/// Problem pada baris kursor: konteks popup Problems. Kosong bila baris
/// kursor tidak punya problem.
fn problems_on_cursor_line(tabular: &Tabular) -> Vec<&LintMessage> {
    let text_len = tabular.editor.text.len();
    let (line, _) = tabular
        .editor
        .offset_to_line_col(tabular.cursor_position.min(text_len));
    tabular
        .diagnostics
        .items
        .iter()
        .filter(|m| {
            m.span.as_ref().is_some_and(|r| {
                r.start <= text_len && tabular.editor.offset_to_line_col(r.start).0 == line
            })
        })
        .collect()
}

/// Buka popup Problems: kursor dipindah ke problem terdekat bila baris
/// kursor belum punya problem, supaya popup muncul di lokasi error itu.
pub(crate) fn open_problems(tabular: &mut Tabular) {
    if problems_on_cursor_line(tabular).is_empty() {
        let pos = tabular.cursor_position;
        let target = tabular
            .diagnostics
            .next_from(pos, true)
            .and_then(|m| m.span.as_ref().map(|r| r.start));
        match target {
            Some(t) => diagnostics_jobs::move_cursor(tabular, t),
            None => {
                tabular.toasts.info("No problems in this query.");
                return;
            }
        }
    }
    tabular.diagnostics.panel_open = true;
}

/// Ringkasan jumlah problem di pojok kiri bawah editor, plus popup Problems
/// yang menempel di bawah (atau di atas) baris error tempat kursor berada.
pub(crate) fn render_problems(
    tabular: &mut Tabular,
    ui: &egui::Ui,
    galley: &egui::Galley,
    galley_pos: egui::Pos2,
    clip: egui::Rect,
) {
    let (errors, warnings, infos) = tabular.diagnostics.counts();
    let total = errors + warnings + infos;
    // Popup hanya hidup selama kursor berada di baris yang punya problem.
    if tabular.diagnostics.panel_open && problems_on_cursor_line(tabular).is_empty() {
        tabular.diagnostics.panel_open = false;
    }
    if total == 0 {
        return;
    }
    let ctx = ui.ctx().clone();
    let mut actions: Vec<PanelAction> = Vec::new();

    if tabular.diagnostics.panel_open {
        let group = problems_on_cursor_line(tabular);
        let text = tabular.editor.text.as_str();
        let anchor = group
            .iter()
            .filter_map(|m| m.span.as_ref())
            .filter_map(|r| span_rect(text, galley, galley_pos, r))
            .reduce(|a, b| a.union(b));
        // Baris error di luar area terlihat (di-scroll): popup tidak digambar.
        if let Some(anchor) = anchor.filter(|a| clip.intersects(*a)) {
            let height_id = ui.id().with("diag_problems_popup_h");
            let last_h: f32 = ctx.data(|d| d.get_temp(height_id)).unwrap_or(160.0);
            let below = anchor.bottom() + 4.0 + last_h <= clip.bottom()
                || anchor.top() - clip.top() < clip.bottom() - anchor.bottom();
            let (pivot, pos) = if below {
                (
                    egui::Align2::LEFT_TOP,
                    egui::pos2(anchor.left(), anchor.bottom() + 4.0),
                )
            } else {
                (
                    egui::Align2::LEFT_BOTTOM,
                    egui::pos2(anchor.left(), anchor.top() - 4.0),
                )
            };
            let resp = egui::Area::new(ui.id().with("diag_problems_popup"))
                .order(egui::Order::Middle)
                .pivot(pivot)
                .fixed_pos(pos)
                .constrain_to(clip)
                .show(&ctx, |ui| {
                    problems_list(ui, tabular, &group, total, &mut actions);
                });
            let h = resp.response.rect.height();
            ctx.data_mut(|d| d.insert_temp(height_id, h));
        }
    }

    // Badge di Area tersendiri: ukurannya tidak ikut ukuran popup.
    let anchor = clip.left_bottom() + egui::vec2(8.0, -8.0);
    egui::Area::new(ui.id().with("diag_problems_badge"))
        .order(egui::Order::Middle)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(anchor)
        .constrain_to(clip)
        .show(&ctx, |ui| {
            let frame = egui::Frame::new()
                .fill(ui.visuals().extreme_bg_color)
                .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
                .corner_radius(egui::CornerRadius::same(10))
                .inner_margin(egui::Margin::symmetric(8, 3));
            let resp = frame
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (n, sev) in [
                            (errors, LintSeverity::Error),
                            (warnings, LintSeverity::Warning),
                            (infos, LintSeverity::Info),
                        ] {
                            if n > 0 {
                                ui.label(
                                    egui::RichText::new(icon(&sev))
                                        .color(color(ui.ctx(), &sev))
                                        .small(),
                                );
                                ui.label(egui::RichText::new(n.to_string()).small());
                            }
                        }
                    });
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_text(format!(
                    "Show the problem at the cursor. Next problem: {}",
                    tabular.keymap.label(crate::keymap::Action::NextProblem)
                ));
            if resp.clicked() {
                actions.push(PanelAction::Toggle);
            }
        });

    for action in actions {
        match action {
            PanelAction::Toggle => {
                if tabular.diagnostics.panel_open {
                    tabular.diagnostics.panel_open = false;
                } else {
                    open_problems(tabular);
                }
            }
            PanelAction::Close => tabular.diagnostics.panel_open = false,
            PanelAction::Goto(pos) => diagnostics_jobs::move_cursor(tabular, pos),
            PanelAction::Step(forward) => diagnostics_jobs::goto_problem(tabular, forward),
            PanelAction::Fix(item, s) => {
                diagnostics_jobs::apply_quick_fix(tabular, &item, &s);
            }
            PanelAction::SetEnabled(on) => {
                tabular.live_diagnostics = on;
                tabular.prefs_dirty = true;
                tabular.try_save_prefs();
            }
        }
    }
}

fn problems_list(
    ui: &mut egui::Ui,
    tabular: &Tabular,
    group: &[&LintMessage],
    total: usize,
    actions: &mut Vec<PanelAction>,
) {
    let ctx = ui.ctx().clone();
    egui::Frame::popup(ui.style()).show(ui, |ui| {
        ui.set_width(crate::window_egui::style::fit_width(ui.ctx(), 420.0));
        ui.horizontal(|ui| {
            let title = if group.len() == 1 {
                "Problem".to_string()
            } else {
                format!("Problems ({})", group.len())
            };
            ui.label(egui::RichText::new(title).strong());
            if total > group.len() {
                ui.label(
                    egui::RichText::new(format!("{} more in this query", total - group.len()))
                        .small()
                        .weak(),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if super::style::render_close_icon_button(ui).clicked() {
                    actions.push(PanelAction::Close);
                }
                if total > group.len() {
                    if ui
                        .small_button(egui_icons::icons::ICON_KEYBOARD_ARROW_DOWN.codepoint)
                        .on_hover_text(format!(
                            "Next problem ({})",
                            tabular.keymap.label(crate::keymap::Action::NextProblem)
                        ))
                        .clicked()
                    {
                        actions.push(PanelAction::Step(true));
                    }
                    if ui
                        .small_button(egui_icons::icons::ICON_KEYBOARD_ARROW_UP.codepoint)
                        .on_hover_text("Previous problem")
                        .clicked()
                    {
                        actions.push(PanelAction::Step(false));
                    }
                }
                let mut on = tabular.live_diagnostics;
                if ui.checkbox(&mut on, "Check while typing").changed() {
                    actions.push(PanelAction::SetEnabled(on));
                }
            });
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .max_height(240.0)
            .show(ui, |ui| {
                for m in group.iter().copied() {
                    let pos = m.span.as_ref().map_or(0, |r| r.start);
                    let (line, col) = tabular.editor.offset_to_line_col(pos);
                    let resp = ui
                        .horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(icon(&m.severity))
                                    .color(color(&ctx, &m.severity)),
                            );
                            ui.vertical(|ui| {
                                ui.add(egui::Label::new(&m.message).wrap());
                                let id = m.code.map(|c| format!("{}  ·  ", c.id()));
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{}Ln {}, Col {}  ·  {}",
                                        id.unwrap_or_default(),
                                        line + 1,
                                        col + 1,
                                        m.source.label()
                                    ))
                                    .small()
                                    .weak(),
                                );
                                if let Some(hint) = &m.hint {
                                    ui.label(egui::RichText::new(hint).small().italics().weak());
                                }
                                if !m.suggestions.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        for s in m.suggestions.iter().take(3) {
                                            let label = match m.code {
                                                Some(c) => c.fix_label(s),
                                                None if s.is_empty() => "Remove".to_string(),
                                                None => format!("Use {s}"),
                                            };
                                            if ui
                                                .small_button(format!(
                                                    "{} {label}",
                                                    egui_icons::icons::ICON_LIGHTBULB.codepoint
                                                ))
                                                .clicked()
                                            {
                                                actions
                                                    .push(PanelAction::Fix(m.clone(), s.clone()));
                                            }
                                        }
                                    });
                                }
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if resp.clicked() {
                        actions.push(PanelAction::Goto(pos));
                    }
                    ui.add_space(2.0);
                }
            });
    });
}
