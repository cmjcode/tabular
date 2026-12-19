//! Tab log viewer: tail file log (atau stream log container dari panel
//! Docker), filter level/teks/regex di thread latar, Follow/Pause, dan
//! lompat dari baris stack trace ke file di File Viewer.
//!
//! Logika headless ada di `crate::log_view`. State berat (buffer, handle
//! tail) dibagi lewat `Arc<Mutex<..>>`: salinan `QueryTab` berbagi state
//! yang sama, dan tail berhenti saat salinan terakhir (tab) di-drop.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eframe::egui;
use egui_icons::icons;

use super::Tabular;
use super::style::{self, Tone, tokens};
use crate::log_view::buffer::{self, Filter, LogBuffer, LogLine, Matcher};
use crate::log_view::links::{self, RepoIndex};
use crate::log_view::parse::{self, Level};
use crate::log_view::source::{self, Chunk, TailHandle};

/// Batas karakter satu baris yang ditampilkan (salin tetap baris penuh).
pub const DISPLAY_MAX_CHARS: usize = 2000;
/// Baris baru di atas jumlah ini difilter ulang di thread latar.
const INLINE_FILTER_MAX: usize = 20_000;
/// Batas pesan channel yang diproses per frame agar UI tetap responsif.
const MAX_CHUNKS_PER_FRAME: usize = 64;
/// Batas cache tautan per baris.
const LINK_CACHE_MAX: usize = 10_000;

/// Asal log sebuah tab.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LogSourceKey {
    /// File lokal (path kanonik).
    File(PathBuf),
    /// Stream lain (mis. log container `compose:<project>/<service>`).
    Stream(String),
}

/// Status sumber untuk baris status.
#[derive(Clone, Debug, PartialEq)]
enum Status {
    Starting,
    Following,
    Missing,
    Error(String),
    Ended,
}

/// Tautan di satu baris tampilan.
#[derive(Clone, Debug)]
struct RowLink {
    /// Rentang byte di teks tampilan.
    span: std::ops::Range<usize>,
    target: PathBuf,
    line: u32,
    label: String,
}

struct FilterJob {
    generation: u64,
    filter: Filter,
    matcher: Matcher,
    rx: Receiver<(Vec<i64>, i64)>,
}

/// State hidup satu tab log (tidak di-clone).
struct LogView {
    buffer: LogBuffer,
    tail: Option<TailHandle>,
    status: Status,
    /// Offset byte awal isi yang sudah dibaca (file); > 0 = ada isi lebih awal.
    first_offset: Option<u64>,
    file_size: Option<u64>,
    earlier_job: Option<Receiver<Result<(u64, Vec<String>), String>>>,
    // Filter
    filter: Filter,
    applied: Option<Filter>,
    matcher: Option<Matcher>,
    filtered: Option<Vec<i64>>,
    matched_upto: i64,
    generation: u64,
    job: Option<FilterJob>,
    filter_error: Option<String>,
    // Tampilan
    follow: bool,
    wrap: bool,
    paused_at: Option<i64>,
    // Tautan stack trace
    index: Option<Arc<RepoIndex>>,
    index_job: Option<Receiver<RepoIndex>>,
    link_cache: HashMap<i64, Arc<Vec<RowLink>>>,
}

impl LogView {
    fn new(tail: Option<TailHandle>) -> Self {
        Self {
            buffer: LogBuffer::default(),
            tail,
            status: Status::Starting,
            first_offset: None,
            file_size: None,
            earlier_job: None,
            filter: Filter::default(),
            applied: None,
            matcher: None,
            filtered: None,
            matched_upto: -1,
            generation: 0,
            job: None,
            filter_error: None,
            follow: true,
            wrap: false,
            paused_at: None,
            index: None,
            index_job: None,
            link_cache: HashMap::new(),
        }
    }

    /// Ambil pesan dari sumber; `true` bila ada perubahan.
    fn pump(&mut self) -> bool {
        let Some(tail) = &self.tail else {
            return false;
        };
        let mut changed = false;
        let mut ended = false;
        for _ in 0..MAX_CHUNKS_PER_FRAME {
            match tail.rx.try_recv() {
                Ok(chunk) => {
                    changed = true;
                    match chunk {
                        Chunk::Started { start, size } => {
                            if self.first_offset.is_none() {
                                self.first_offset = Some(start);
                            }
                            self.file_size = Some(size);
                            self.status = Status::Following;
                        }
                        Chunk::Text(text) => {
                            self.buffer.push_text(&text);
                            self.status = Status::Following;
                        }
                        Chunk::Truncated => {
                            self.buffer
                                .push_marker("File truncated, reading from the start");
                        }
                        Chunk::Rotated => {
                            self.buffer
                                .push_marker("File rotated, following the new file");
                            // Isi lebih awal kini milik file lama.
                            self.first_offset = Some(0);
                        }
                        Chunk::Missing => self.status = Status::Missing,
                        Chunk::Error(e) => self.status = Status::Error(e),
                        Chunk::Ended => {
                            self.buffer.flush_partial();
                            self.status = Status::Ended;
                            ended = true;
                            break;
                        }
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.buffer.flush_partial();
                    if !matches!(self.status, Status::Error(_)) {
                        self.status = Status::Ended;
                    }
                    ended = true;
                    changed = true;
                    break;
                }
            }
        }
        if ended {
            self.tail = None;
        }
        changed
    }

    /// Terapkan filter: pass-all langsung, perubahan filter di thread latar
    /// (dengan generasi; hasil basi dibuang), baris baru secara inkremental.
    fn refresh_filter(&mut self) {
        if self.filter.is_pass_all() {
            self.filtered = None;
            self.applied = Some(self.filter.clone());
            self.matcher = None;
            self.job = None;
            self.filter_error = None;
            return;
        }
        // Hasil job yang selesai.
        if let Some(job) = &self.job {
            match job.rx.try_recv() {
                Ok((seqs, upto)) => {
                    if let Some(job) = self.job.take()
                        && job.generation == self.generation
                    {
                        self.filtered = Some(seqs);
                        self.applied = Some(job.filter);
                        self.matcher = Some(job.matcher);
                        self.matched_upto = upto;
                    }
                }
                Err(TryRecvError::Disconnected) => self.job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let wanted_running = self.job.as_ref().is_some_and(|j| j.filter == self.filter);
        if self.applied.as_ref() != Some(&self.filter) && !wanted_running {
            match self.filter.compile() {
                Ok(m) => {
                    self.filter_error = None;
                    self.start_job(m);
                }
                Err(e) => self.filter_error = Some(e),
            }
            return;
        }
        if self.job.is_some() {
            return;
        }
        // Inkremental untuk baris baru.
        let Some(last) = self.buffer.last_seq() else {
            return;
        };
        if last <= self.matched_upto {
            self.trim_filtered();
            return;
        }
        let first = self.buffer.first_seq().unwrap_or(0);
        let from = (self.matched_upto + 1).max(first);
        let new_count = usize::try_from(last - from + 1).unwrap_or(usize::MAX);
        if new_count > INLINE_FILTER_MAX {
            if let Some(m) = self.matcher.clone() {
                self.start_job(m);
            }
            return;
        }
        if let (Some(m), Some(list)) = (&self.matcher, self.filtered.as_mut()) {
            for seq in from..=last {
                if let Some(line) = self.buffer.by_seq(seq)
                    && m.matches(line)
                {
                    list.push(seq);
                }
            }
            self.matched_upto = last;
        }
        self.trim_filtered();
    }

    fn start_job(&mut self, matcher: Matcher) {
        self.generation += 1;
        let generation = self.generation;
        let snapshot = self.buffer.snapshot();
        let upto = self.buffer.last_seq().unwrap_or(-1);
        let (tx, rx) = channel();
        let m = matcher.clone();
        let spawned = std::thread::Builder::new()
            .name("log-filter".into())
            .spawn(move || {
                let seqs = buffer::filter(snapshot.iter(), &m);
                let _ = tx.send((seqs, upto));
            });
        match spawned {
            Ok(_) => {
                self.job = Some(FilterJob {
                    generation,
                    filter: self.filter.clone(),
                    matcher,
                    rx,
                });
            }
            Err(e) => {
                log::warn!("[LOG_VIEW] cannot start filter thread: {e}");
                self.filter_error = Some(format!("Cannot filter: {e}"));
            }
        }
    }

    /// Buang nomor urut yang barisnya sudah keluar dari ring buffer.
    fn trim_filtered(&mut self) {
        let Some(first) = self.buffer.first_seq() else {
            return;
        };
        if let Some(list) = self.filtered.as_mut() {
            let cut = list.partition_point(|s| *s < first);
            if cut > 0 {
                list.drain(..cut);
            }
        }
    }

    /// Paksa filter dihitung ulang (setelah Clear / Load earlier).
    fn invalidate_filter(&mut self) {
        self.applied = None;
        self.job = None;
        self.matched_upto = -1;
        self.link_cache.clear();
    }

    /// Jumlah baris yang tampil.
    fn row_count(&self) -> usize {
        match (&self.filtered, self.paused_at) {
            (Some(list), Some(p)) => list.partition_point(|s| *s <= p),
            (Some(list), None) => list.len(),
            (None, Some(p)) => match self.buffer.first_seq() {
                Some(first) if p >= first => {
                    usize::try_from(p - first + 1).map_or(0, |n| n.min(self.buffer.len()))
                }
                _ => 0,
            },
            (None, None) => self.buffer.len(),
        }
    }

    fn row(&self, i: usize) -> Option<&LogLine> {
        match &self.filtered {
            Some(list) => list.get(i).and_then(|s| self.buffer.by_seq(*s)),
            None => self.buffer.get(i),
        }
    }

    /// Baris baru yang ditahan selama Pause.
    fn held_back(&self) -> usize {
        let (Some(p), Some(last)) = (self.paused_at, self.buffer.last_seq()) else {
            return 0;
        };
        usize::try_from(last - p).unwrap_or(0)
    }

    fn poll_index(&mut self) {
        if let Some(rx) = &self.index_job {
            match rx.try_recv() {
                Ok(idx) => {
                    self.index = Some(Arc::new(idx));
                    self.index_job = None;
                    self.link_cache.clear();
                }
                Err(TryRecvError::Disconnected) => self.index_job = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn poll_earlier(&mut self) -> Option<String> {
        let rx = self.earlier_job.as_ref()?;
        match rx.try_recv() {
            Ok(Ok((start, lines))) => {
                self.earlier_job = None;
                let added = self.buffer.prepend_lines(&lines);
                // Bila tidak semua muat, sisa awal tetap bisa dimuat nanti
                // hanya bila ada ruang; offset disetel ke awal halaman.
                self.first_offset = Some(if added < lines.len() {
                    // Tidak tahu offset byte baris yang dibuang; anggap habis.
                    0
                } else {
                    start
                });
                self.follow = false;
                self.invalidate_filter();
                None
            }
            Ok(Err(e)) => {
                self.earlier_job = None;
                Some(e)
            }
            Err(TryRecvError::Disconnected) => {
                self.earlier_job = None;
                None
            }
            Err(TryRecvError::Empty) => None,
        }
    }

    /// Tautan untuk satu baris tampilan (di-cache per nomor urut).
    fn links_for(&mut self, seq: i64, display: &str) -> Arc<Vec<RowLink>> {
        if let Some(hit) = self.link_cache.get(&seq) {
            return hit.clone();
        }
        let Some(index) = self.index.clone() else {
            return Arc::new(Vec::new());
        };
        let found: Vec<RowLink> = links::locations(display)
            .into_iter()
            .filter_map(|loc| {
                let target = index.resolve(&loc.path)?;
                Some(RowLink {
                    label: format!("{}:{}", target.display(), loc.line),
                    span: loc.span,
                    target,
                    line: loc.line,
                })
            })
            .collect();
        if self.link_cache.len() >= LINK_CACHE_MAX {
            self.link_cache.clear();
        }
        let found = Arc::new(found);
        self.link_cache.insert(seq, found.clone());
        found
    }
}

/// State tab log di `QueryTab`.
#[derive(Clone)]
pub struct LogViewerTabState {
    pub source: LogSourceKey,
    /// Nama yang ditampilkan (nama file / service).
    pub name: String,
    view: Arc<Mutex<LogView>>,
}

impl std::fmt::Debug for LogViewerTabState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogViewerTabState")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl LogViewerTabState {
    fn new(source: LogSourceKey, name: String, tail: Option<TailHandle>) -> Self {
        Self {
            source,
            name,
            view: Arc::new(Mutex::new(LogView::new(tail))),
        }
    }

    fn lock(&self) -> MutexGuard<'_, LogView> {
        self.view.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Path file sumber, bila sumbernya file.
    pub fn file_path(&self) -> Option<&Path> {
        match &self.source {
            LogSourceKey::File(p) => Some(p),
            LogSourceKey::Stream(_) => None,
        }
    }

    /// Flag berhenti tail yang sedang berjalan (untuk tes).
    #[cfg(test)]
    fn tail_stop_flag(&self) -> Option<Arc<std::sync::atomic::AtomicBool>> {
        self.lock().tail.as_ref().map(|t| t.stop_flag())
    }
}

fn tab_title(name: &str) -> String {
    format!("{} Logs: {name}", icons::ICON_RECEIPT_LONG.codepoint)
}

/// Root repository project aktif, untuk resolusi tautan stack trace.
fn project_roots(t: &mut Tabular) -> Vec<PathBuf> {
    super::project_ui::ensure_loaded(t);
    let Some(pid) = super::project_ui::active(t).map(|p| p.id.clone()) else {
        return Vec::new();
    };
    if !t.git.repos_loaded {
        super::git_jobs::reload_repos(t);
    }
    t.git
        .repos
        .iter()
        .filter(|r| r.in_project(&pid))
        .filter_map(|r| r.path.clone())
        .collect()
}

/// Bangun indeks repository di thread latar; root git yang memuat file log
/// ikut diindeks.
fn start_index(view: &mut LogView, mut roots: Vec<PathBuf>, log_path: Option<PathBuf>) {
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new()
        .name("log-repo-index".into())
        .spawn(move || {
            if let Some(root) = log_path.as_deref().and_then(links::git_root_of)
                && !roots.contains(&root)
            {
                roots.push(root);
            }
            roots.retain(|r| r.is_dir());
            let _ = tx.send(RepoIndex::build(&roots));
        });
    match spawned {
        Ok(_) => view.index_job = Some(rx),
        Err(e) => log::warn!("[LOG_VIEW] cannot start repository index: {e}"),
    }
}

/// Buka `path` sebagai log (atau aktifkan tab yang sudah mengikutinya).
pub fn open_file(t: &mut Tabular, path: &Path) {
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if path.is_dir() {
        t.toasts
            .warning(format!("{} is a folder, not a log file", path.display()));
        return;
    }
    let key = LogSourceKey::File(path.clone());
    if let Some(idx) = find_tab(t, &key) {
        crate::editor::switch_to_tab(t, idx);
        return;
    }
    let tail = match source::spawn_tail(path.clone(), source::INITIAL_TAIL_BYTES) {
        Ok(h) => h,
        Err(e) => {
            t.toasts
                .error(format!("Cannot follow {}: {e}", path.display()));
            return;
        }
    };
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let st = LogViewerTabState::new(key, name.clone(), Some(tail));
    let roots = project_roots(t);
    start_index(&mut st.lock(), roots, Some(path.clone()));
    log::debug!("[LOG_VIEW] open {}", path.display());
    crate::editor::create_new_tab(t, tab_title(&name), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.log_viewer_state = Some(st);
    }
}

/// Buka stream log non-file (log container dari panel Docker, Wave 7E).
/// `key` unik per sumber; membuka ulang key yang sama mengganti stream di
/// tab yang ada. Pengirim menulis [`Chunk`] dan memeriksa flag stop handle.
pub fn open_stream(t: &mut Tabular, key: &str, name: &str, handle: TailHandle) {
    let source = LogSourceKey::Stream(key.to_string());
    if let Some(idx) = find_tab(t, &source) {
        crate::editor::switch_to_tab(t, idx);
        if let Some(st) = t
            .query_tabs
            .get(idx)
            .and_then(|tab| tab.log_viewer_state.as_ref())
        {
            let mut v = st.lock();
            v.tail = Some(handle);
            v.status = Status::Starting;
            v.buffer.push_marker("Stream restarted");
        }
        return;
    }
    let st = LogViewerTabState::new(source, name.to_string(), Some(handle));
    let roots = project_roots(t);
    start_index(&mut st.lock(), roots, None);
    crate::editor::create_new_tab(t, tab_title(name), String::new());
    if let Some(tab) = t.query_tabs.get_mut(t.active_tab_index) {
        tab.log_viewer_state = Some(st);
    }
}

fn find_tab(t: &Tabular, key: &LogSourceKey) -> Option<usize> {
    t.query_tabs.iter().position(|tab| {
        tab.log_viewer_state
            .as_ref()
            .is_some_and(|s| &s.source == key)
    })
}

/// Dialog "Open Log File…".
pub fn open_dialog(t: &mut Tabular) {
    // Tes menjalankan semua perintah palette; dialog native tidak boleh muncul.
    if cfg!(test) {
        return;
    }
    let Some(path) = crate::rfd::FileDialog::new()
        .set_title("Open Log File")
        .add_filter(
            "Log files",
            &["log", "txt", "out", "err", "jsonl", "ndjson"],
        )
        .add_filter("All files", &["*"])
        .pick_file()
    else {
        return;
    };
    open_file(t, &path);
}

/// Buka file yang sedang dilihat di File Viewer sebagai log.
pub fn open_active_file_as_log(t: &mut Tabular) {
    let path = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.file_viewer_state.as_ref())
        .map(|s| s.path.clone());
    match path {
        Some(p) => open_file(t, &p),
        None => t
            .toasts
            .info("Open a file in the File Viewer first, or use File > Open Log File…"),
    }
}

// ─── Render ──────────────────────────────────────────────────────────────────

fn level_tone(level: Level) -> Tone {
    match level {
        Level::Error => Tone::Danger,
        Level::Warn => Tone::Warning,
        Level::Info => Tone::Info,
        Level::Debug | Level::Trace => Tone::Muted,
    }
}

/// Teks tampilan: tanpa ANSI, tab jadi spasi, dipotong di batas tampilan.
fn display_text(raw: &str) -> String {
    let clean = parse::strip_ansi(raw);
    let mut out = String::with_capacity(clean.len().min(DISPLAY_MAX_CHARS + 8));
    for (n, c) in clean.chars().enumerate() {
        if n >= DISPLAY_MAX_CHARS {
            out.push('…');
            break;
        }
        if c == '\t' {
            out.push_str("    ");
        } else {
            out.push(c);
        }
    }
    out
}

pub fn render_active_tab(t: &mut Tabular, ui: &mut egui::Ui) {
    let Some(st) = t
        .query_tabs
        .get(t.active_tab_index)
        .and_then(|tab| tab.log_viewer_state.clone())
    else {
        return;
    };
    let ctx = ui.ctx().clone();
    let mut open_target: Option<(PathBuf, u32)> = None;
    let mut toast_error: Option<String> = None;
    {
        let mut v = st.lock();
        v.pump();
        v.poll_index();
        if let Some(e) = v.poll_earlier() {
            toast_error = Some(e);
        }
        v.refresh_filter();

        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                render_toolbar(ui, &st, &mut v);
                ui.add_space(tokens::SPACE_XS);
                egui::TopBottomPanel::bottom(egui::Id::new(("log_status", &st.source)))
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(0, 4)))
                    .show_inside(ui, |ui| render_status(ui, &v));
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show_inside(ui, |ui| {
                        if v.row_count() == 0 {
                            render_empty(ui, &v);
                        } else {
                            open_target = render_rows(ui, &st, &mut v);
                        }
                    });
            });

        if v.tail.is_some() {
            ctx.request_repaint_after(source::POLL_INTERVAL);
        }
        if v.job.is_some() || v.index_job.is_some() || v.earlier_job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
    if let Some(e) = toast_error {
        t.toasts.error(e);
    }
    if let Some((path, line)) = open_target {
        super::file_viewer_ui::open_path_at(t, &path, line);
    }
}

fn render_toolbar(ui: &mut egui::Ui, st: &LogViewerTabState, v: &mut LogView) {
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_XS;
        ui.label(
            egui::RichText::new(icons::ICON_RECEIPT_LONG.codepoint)
                .size(tokens::ICON_INLINE)
                .color(style::nav_text_muted(&ctx)),
        );
        let title = ui.label(
            egui::RichText::new(&st.name)
                .strong()
                .size(tokens::TEXT_TITLE),
        );
        if let Some(p) = st.file_path() {
            title.on_hover_text(p.display().to_string());
        }
        ui.add_space(tokens::SPACE_MD);
        for level in Level::ALL {
            let on = v.filter.levels & level.bit() != 0;
            let color = if on {
                style::tone_color(&ctx, level_tone(level))
            } else {
                style::theme_muted_text(&ctx).gamma_multiply(0.6)
            };
            let resp = ui
                .selectable_label(
                    on,
                    egui::RichText::new(level.label())
                        .size(tokens::TEXT_SMALL)
                        .strong()
                        .color(color),
                )
                .on_hover_text(format!(
                    "Show {} lines (click), only {} (Shift+click)",
                    level.label(),
                    level.label()
                ));
            if resp.clicked() {
                if ui.input(|i| i.modifiers.shift) {
                    v.filter.levels = level.bit();
                } else {
                    v.filter.levels ^= level.bit();
                }
            }
        }
        ui.add_space(tokens::SPACE_MD);
        let search = egui::TextEdit::singleline(&mut v.filter.text)
            .hint_text(if v.filter.regex {
                "Filter (regular expression)"
            } else {
                "Filter lines"
            })
            .desired_width(220.0)
            .font(egui::FontId::new(
                tokens::TEXT_BODY,
                egui::FontFamily::Monospace,
            ));
        let resp = ui.add(search);
        if let Some(err) = &v.filter_error {
            resp.on_hover_text(err.clone());
            ui.label(
                egui::RichText::new(icons::ICON_ERROR.codepoint)
                    .color(style::tone_color(&ctx, Tone::Danger)),
            )
            .on_hover_text(err.clone());
        }
        if style::icon_toggle(
            ui,
            icons::ICON_REGULAR_EXPRESSION.codepoint,
            "Regular expression",
            v.filter.regex,
        )
        .clicked()
        {
            v.filter.regex = !v.filter.regex;
        }
        if style::icon_toggle(
            ui,
            icons::ICON_MATCH_CASE.codepoint,
            "Match case",
            v.filter.case_sensitive,
        )
        .clicked()
        {
            v.filter.case_sensitive = !v.filter.case_sensitive;
        }
        if v.job.is_some() {
            ui.spinner();
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if style::ai_icon_button(ui, icons::ICON_DELETE_SWEEP.codepoint, "Clear").clicked() {
                v.buffer.clear();
                v.first_offset = Some(0);
                v.paused_at = None;
                v.invalidate_filter();
            }
            if style::icon_toggle(ui, icons::ICON_WRAP_TEXT.codepoint, "Wrap lines", v.wrap)
                .clicked()
            {
                v.wrap = !v.wrap;
            }
            let paused = v.paused_at.is_some();
            let (icon, tip) = if paused {
                (icons::ICON_PLAY_ARROW.codepoint, "Resume")
            } else {
                (
                    icons::ICON_PAUSE.codepoint,
                    "Pause: freeze the view while new lines keep arriving",
                )
            };
            if style::icon_toggle(ui, icon, tip, paused).clicked() {
                v.paused_at = if paused {
                    None
                } else {
                    Some(v.buffer.last_seq().unwrap_or(-1))
                };
            }
            if style::icon_toggle(
                ui,
                icons::ICON_VERTICAL_ALIGN_BOTTOM.codepoint,
                "Follow: keep the newest line in view",
                v.follow,
            )
            .clicked()
            {
                v.follow = !v.follow;
            }
            let can_earlier = st.file_path().is_some()
                && v.first_offset.is_some_and(|o| o > 0)
                && v.earlier_job.is_none();
            if can_earlier {
                let room = v.buffer.room();
                let resp = ui.add_enabled(
                    room > 0,
                    egui::Button::new(
                        egui::RichText::new(format!(
                            "{}  Load earlier",
                            icons::ICON_HISTORY.codepoint
                        ))
                        .size(tokens::TEXT_SMALL),
                    ),
                );
                let resp = if room == 0 {
                    resp.on_disabled_hover_text(format!(
                        "The line limit ({}) is reached",
                        buffer::MAX_LINES
                    ))
                } else {
                    resp.on_hover_text("Read the previous part of the file")
                };
                if resp.clicked()
                    && let (Some(path), Some(before)) = (st.file_path(), v.first_offset)
                {
                    let path = path.to_path_buf();
                    let (tx, rx) = channel();
                    let spawned = std::thread::Builder::new()
                        .name("log-earlier".into())
                        .spawn(move || {
                            let res =
                                source::read_earlier(&path, before, source::EARLIER_PAGE_BYTES)
                                    .map_err(|e| format!("Cannot read {}: {e}", path.display()));
                            let _ = tx.send(res);
                        });
                    if spawned.is_ok() {
                        v.earlier_job = Some(rx);
                    }
                }
            } else if v.earlier_job.is_some() {
                ui.spinner();
            }
        });
    });
}

fn render_status(ui: &mut egui::Ui, v: &LogView) {
    let ctx = ui.ctx().clone();
    let muted = style::theme_muted_text(&ctx);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = tokens::SPACE_MD;
        let total = v.buffer.len();
        let shown = v.row_count();
        let lines = if v.filtered.is_some() || v.paused_at.is_some() {
            format!("{shown} of {total} lines")
        } else {
            format!("{total} lines")
        };
        ui.label(
            egui::RichText::new(lines)
                .size(tokens::TEXT_CAPTION)
                .color(muted),
        );
        if v.buffer.dropped() > 0 {
            ui.label(
                egui::RichText::new(format!(
                    "oldest {} dropped (limit {})",
                    v.buffer.dropped(),
                    buffer::MAX_LINES
                ))
                .size(tokens::TEXT_CAPTION)
                .color(muted),
            );
        }
        let (text, tone) = match &v.status {
            Status::Starting => ("Opening…".to_string(), Tone::Muted),
            Status::Following if v.tail.is_some() => ("Following".to_string(), Tone::Success),
            Status::Following | Status::Ended => ("Stopped".to_string(), Tone::Muted),
            Status::Missing => ("File not found, waiting for it".to_string(), Tone::Warning),
            Status::Error(e) => (e.clone(), Tone::Danger),
        };
        ui.label(
            egui::RichText::new(text)
                .size(tokens::TEXT_CAPTION)
                .color(style::tone_color(&ctx, tone)),
        );
        let held = v.held_back();
        if held > 0 {
            style::pill(
                ui,
                Some(icons::ICON_PAUSE.codepoint),
                &format!("{held} new lines"),
                style::tone_color(&ctx, Tone::Info),
            );
        }
        if v.index.as_ref().is_some_and(|i| i.truncated) {
            ui.label(
                egui::RichText::new("Repository too large: some stack-trace links are missing")
                    .size(tokens::TEXT_CAPTION)
                    .color(muted),
            );
        }
    });
}

fn render_empty(ui: &mut egui::Ui, v: &LogView) {
    ui.add_space(tokens::SPACE_2XL);
    let (title, subtitle) = if !v.buffer.is_empty() {
        (
            "No matching lines",
            "Change the level toggles or the filter text.",
        )
    } else if v.status == Status::Missing {
        (
            "Waiting for the file",
            "The file does not exist yet; it is opened when it appears.",
        )
    } else {
        ("No lines yet", "New lines appear here as they are written.")
    };
    style::empty_state(ui, icons::ICON_RECEIPT_LONG.codepoint, title, subtitle);
}

/// Gambar baris yang terlihat. Mengembalikan target tautan yang diklik.
fn render_rows(
    ui: &mut egui::Ui,
    st: &LogViewerTabState,
    v: &mut LogView,
) -> Option<(PathBuf, u32)> {
    let ctx = ui.ctx().clone();
    let font = egui::FontId::new(tokens::TEXT_SMALL, egui::FontFamily::Monospace);
    let (row_h, char_w) = ui.fonts_mut(|f| (f.row_height(&font), f.glyph_width(&font, '0')));
    let char_w = char_w.max(1.0);
    let count = v.row_count();
    let text_color = ui.visuals().text_color();
    let link_color = style::tone_color(&ctx, Tone::Info);
    let marker_color = style::tone_color(&ctx, Tone::Info);
    let wrap = v.wrap;
    let mut clicked: Option<(PathBuf, u32)> = None;

    let avail_w = ui.available_width().max(100.0);
    let cols = ((avail_w - tokens::SPACE_MD) / char_w).floor().max(10.0) as usize;
    // Tinggi tiap baris: satu baris tanpa wrap; perkiraan monospace bila wrap.
    let prefix: Option<Vec<f32>> = wrap.then(|| {
        let mut acc = 0.0;
        let mut out = Vec::with_capacity(count + 1);
        out.push(0.0);
        for i in 0..count {
            let chars = v
                .row(i)
                .map_or(1, |l| (l.chars as usize).min(DISPLAY_MAX_CHARS));
            let lines = chars.div_ceil(cols).max(1);
            acc += lines as f32 * row_h;
            out.push(acc);
        }
        out
    });
    let total_h = prefix
        .as_ref()
        .and_then(|p| p.last().copied())
        .unwrap_or(count as f32 * row_h);
    let content_w = if wrap {
        avail_w
    } else {
        (v.buffer.max_chars().min(DISPLAY_MAX_CHARS) as f32 * char_w + tokens::SPACE_XL)
            .max(avail_w)
    };

    egui::ScrollArea::new([!wrap, true])
        .id_salt(("log_rows", &st.source))
        .auto_shrink([false; 2])
        .stick_to_bottom(v.follow && v.paused_at.is_none())
        .show_viewport(ui, |ui, viewport| {
            ui.set_min_size(egui::vec2(content_w, total_h));
            let (first, last) = match &prefix {
                Some(p) => {
                    let first = p
                        .partition_point(|y| *y <= viewport.min.y)
                        .saturating_sub(1);
                    let last = p.partition_point(|y| *y < viewport.max.y).min(count);
                    (first, last)
                }
                None => {
                    let first = (viewport.min.y / row_h).floor().max(0.0) as usize;
                    let last = ((viewport.max.y / row_h).ceil() as usize + 1).min(count);
                    (first.min(count), last)
                }
            };
            let origin = ui.max_rect().min;
            for i in first..last {
                let Some(line) = v.row(i).cloned() else {
                    continue;
                };
                let y = prefix.as_ref().map_or(i as f32 * row_h, |p| p[i]);
                let h = prefix.as_ref().map_or(row_h, |p| p[i + 1] - p[i]);
                let rect = egui::Rect::from_min_size(
                    origin + egui::vec2(0.0, y),
                    egui::vec2(content_w, h),
                );
                let display = display_text(&line.text);
                let row_links = if line.marker {
                    Arc::new(Vec::new())
                } else {
                    v.links_for(line.seq, &display)
                };
                let base = if line.marker {
                    marker_color
                } else {
                    match line.entry_level {
                        Some(Level::Error) => style::tone_color(&ctx, Tone::Danger),
                        Some(Level::Warn) => style::tone_color(&ctx, Tone::Warning),
                        Some(Level::Debug | Level::Trace) => style::theme_muted_text(&ctx),
                        _ => text_color,
                    }
                };
                let mut job = egui::text::LayoutJob::default();
                job.wrap.max_width = if wrap { content_w } else { f32::INFINITY };
                let plain = egui::TextFormat {
                    font_id: font.clone(),
                    color: base,
                    italics: line.marker,
                    ..Default::default()
                };
                let linked = egui::TextFormat {
                    font_id: font.clone(),
                    color: link_color,
                    underline: egui::Stroke::new(1.0, link_color),
                    ..Default::default()
                };
                let mut at = 0;
                for l in row_links.iter() {
                    if l.span.start < at || l.span.end > display.len() {
                        continue;
                    }
                    job.append(&display[at..l.span.start], 0.0, plain.clone());
                    job.append(&display[l.span.clone()], 0.0, linked.clone());
                    at = l.span.end;
                }
                job.append(&display[at..], 0.0, plain);
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let resp = ui.interact(
                    rect,
                    egui::Id::new(("log_row", &st.source, line.seq)),
                    egui::Sense::click(),
                );
                ui.painter_at(rect.intersect(ui.clip_rect())).galley(
                    rect.min,
                    galley.clone(),
                    base,
                );
                // Tautan di bawah pointer.
                let hovered_link = resp.hover_pos().and_then(|pos| {
                    let cursor = galley.cursor_from_pos(pos - rect.min);
                    let byte = display
                        .char_indices()
                        .nth(cursor.index.into())
                        .map_or(display.len(), |(b, _)| b);
                    row_links.iter().find(|l| l.span.contains(&byte)).cloned()
                });
                let resp = match &hovered_link {
                    Some(link) => {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        if resp.clicked() {
                            clicked = Some((link.target.clone(), link.line));
                        }
                        resp.on_hover_text(format!("Open {}", link.label))
                    }
                    None => resp,
                };
                resp.context_menu(|ui| {
                    if ui
                        .button(format!("{}  Copy line", icons::ICON_CONTENT_COPY.codepoint))
                        .clicked()
                    {
                        ui.ctx()
                            .copy_text(parse::strip_ansi(&line.text).into_owned());
                        ui.close();
                    }
                    for link in row_links.iter() {
                        if ui
                            .button(format!(
                                "{}  Open {}",
                                icons::ICON_OPEN_IN_NEW.codepoint,
                                link.label
                            ))
                            .clicked()
                        {
                            clicked = Some((link.target.clone(), link.line));
                            ui.close();
                        }
                    }
                });
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn log_tabs(t: &Tabular) -> usize {
        t.query_tabs
            .iter()
            .filter(|q| q.log_viewer_state.is_some())
            .count()
    }

    #[test]
    fn opening_same_file_reuses_tab() {
        let dir = crate::log_view::TestDir::new();
        let path = dir.path().join("app.log");
        std::fs::write(&path, "2024-01-01 INFO hello\n").expect("write log");
        let mut t = Tabular::new();
        open_file(&mut t, &path);
        let first = t.active_tab_index;
        assert_eq!(log_tabs(&t), 1);
        crate::editor::create_new_tab(&mut t, "Other".into(), String::new());
        open_file(&mut t, &path);
        assert_eq!(log_tabs(&t), 1);
        assert_eq!(t.active_tab_index, first);
        let title = &t.query_tabs[first].title;
        assert!(title.ends_with("Logs: app.log"), "{title}");
    }

    #[test]
    fn closing_the_tab_stops_following() {
        let dir = crate::log_view::TestDir::new();
        let path = dir.path().join("app.log");
        std::fs::write(&path, "x\n").expect("write log");
        let mut t = Tabular::new();
        open_file(&mut t, &path);
        let idx = t.active_tab_index;
        let flag = t.query_tabs[idx]
            .log_viewer_state
            .as_ref()
            .and_then(|s| s.tail_stop_flag())
            .expect("tail running");
        assert!(!flag.load(Ordering::SeqCst));
        crate::editor::close_tab(&mut t, idx);
        assert_eq!(log_tabs(&t), 0);
        assert!(flag.load(Ordering::SeqCst), "tail stops with the tab");
    }

    #[test]
    fn filter_runs_in_background_and_drops_stale_results() {
        let mut v = LogView::new(None);
        for i in 0..1000 {
            let level = if i % 10 == 0 { "ERROR" } else { "INFO" };
            v.buffer
                .push_lines([format!("2024-01-01 {level} line {i}")]);
        }
        v.filter.levels = Level::Error.bit();
        v.refresh_filter();
        let first_gen = v.generation;
        assert!(v.job.is_some(), "filter change starts a job");
        // Filter berubah lagi sebelum hasil pertama diterapkan.
        v.filter.text = "line 50".into();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while v.applied.as_ref() != Some(&v.filter) && std::time::Instant::now() < deadline {
            v.refresh_filter();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(v.generation > first_gen);
        // "line 50" (ERROR) dan "line 500" (ERROR); bukan "line 51".
        assert_eq!(v.filtered.as_deref(), Some(&[50_i64, 500][..]));
        // Baris baru difilter inkremental.
        v.buffer.push_lines(["2024-01-01 ERROR line 5000"]);
        v.refresh_filter();
        assert_eq!(v.filtered.as_deref(), Some(&[50_i64, 500, 1000][..]));
        // Pass-all tidak membuat daftar.
        v.filter = Filter::default();
        v.refresh_filter();
        assert!(v.filtered.is_none());
        assert_eq!(v.row_count(), 1001);
    }

    #[test]
    fn pause_freezes_the_visible_rows() {
        let mut v = LogView::new(None);
        v.buffer.push_lines(["a", "b"]);
        v.paused_at = v.buffer.last_seq();
        v.buffer.push_lines(["c", "d", "e"]);
        assert_eq!(v.row_count(), 2);
        assert_eq!(v.held_back(), 3);
        v.paused_at = None;
        assert_eq!(v.row_count(), 5);
    }

    #[test]
    fn display_text_strips_ansi_and_caps() {
        assert_eq!(display_text("\u{1b}[31mERR\u{1b}[0m\tx"), "ERR    x");
        let long = "a".repeat(DISPLAY_MAX_CHARS + 10);
        assert_eq!(display_text(&long).chars().count(), DISPLAY_MAX_CHARS + 1);
    }
}
