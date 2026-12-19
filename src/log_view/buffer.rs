//! Ring buffer baris log dengan nomor urut stabil dan filter level/teks.
//!
//! Baris disimpan sebagai `Arc<str>` sehingga snapshot untuk filter di thread
//! latar hanya menyalin pointer. Nomor urut (`seq`) tetap walaupun baris
//! terlama dibuang, jadi indeks hasil filter tidak bergeser.

use std::collections::VecDeque;
use std::sync::Arc;

use super::parse::{self, ALL_LEVELS, Level};

/// Batas baris di memori per tab log.
pub const MAX_LINES: usize = 200_000;

/// Baris tanpa newline lebih panjang dari ini dipotong menjadi baris sendiri.
pub const MAX_LINE_BYTES: usize = 64 * 1024;

/// Satu baris log.
#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub seq: i64,
    /// Teks asli (ANSI masih ada; dibuang saat render/match).
    pub text: Arc<str>,
    /// Level yang tertulis di baris ini.
    pub level: Option<Level>,
    /// Level entri: baris lanjutan (stack trace) mewarisi level baris pertama.
    pub entry_level: Option<Level>,
    /// Penanda dari viewer (file terpotong, rotasi), bukan isi file.
    pub marker: bool,
    /// Lebar tampilan dalam karakter (tanpa ANSI, tab = 4), untuk tata letak.
    pub chars: u32,
}

/// Lebar tampilan baris: karakter tanpa ANSI, tab dihitung 4.
pub fn display_chars(raw: &str) -> u32 {
    let n: usize = parse::strip_ansi(raw)
        .chars()
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Ring buffer baris log.
#[derive(Debug)]
pub struct LogBuffer {
    lines: VecDeque<LogLine>,
    cap: usize,
    next_seq: i64,
    /// Sisa teks tanpa newline dari chunk terakhir.
    partial: String,
    dropped: u64,
    /// Lebar baris terpanjang yang pernah masuk (untuk scroll horizontal).
    max_chars: u32,
}

impl Default for LogBuffer {
    fn default() -> Self {
        Self::new(MAX_LINES)
    }
}

impl LogBuffer {
    pub fn new(cap: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            cap: cap.max(1),
            next_seq: 0,
            partial: String::new(),
            dropped: 0,
            max_chars: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    /// Jumlah baris terlama yang sudah dibuang karena batas.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn max_chars(&self) -> usize {
        self.max_chars as usize
    }

    pub fn first_seq(&self) -> Option<i64> {
        self.lines.front().map(|l| l.seq)
    }

    pub fn last_seq(&self) -> Option<i64> {
        self.lines.back().map(|l| l.seq)
    }

    pub fn get(&self, index: usize) -> Option<&LogLine> {
        self.lines.get(index)
    }

    /// Baris dengan nomor urut `seq`, bila masih di buffer.
    pub fn by_seq(&self, seq: i64) -> Option<&LogLine> {
        let first = self.first_seq()?;
        let idx = usize::try_from(seq.checked_sub(first)?).ok()?;
        self.lines.get(idx)
    }

    pub fn iter(&self) -> impl Iterator<Item = &LogLine> {
        self.lines.iter()
    }

    /// Salinan murah (pointer) untuk filter di thread latar.
    pub fn snapshot(&self) -> Vec<LogLine> {
        self.lines.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.partial.clear();
    }

    /// Tambah teks mentah; baris terakhir tanpa newline ditahan sampai chunk
    /// berikutnya (atau [`Self::flush_partial`]). Mengembalikan jumlah baris
    /// yang ditambahkan.
    pub fn push_text(&mut self, chunk: &str) -> usize {
        let mut added = 0;
        let mut rest = chunk;
        while let Some(pos) = rest.find('\n') {
            let piece = &rest[..pos];
            rest = &rest[pos + 1..];
            if self.partial.is_empty() {
                self.push_line(piece);
            } else {
                let mut line = std::mem::take(&mut self.partial);
                line.push_str(piece);
                self.push_line(&line);
            }
            added += 1;
        }
        self.partial.push_str(rest);
        if self.partial.len() > MAX_LINE_BYTES {
            let line = std::mem::take(&mut self.partial);
            self.push_line(&line);
            added += 1;
        }
        added
    }

    /// Jadikan sisa teks tanpa newline sebagai baris.
    pub fn flush_partial(&mut self) -> bool {
        if self.partial.is_empty() {
            return false;
        }
        let line = std::mem::take(&mut self.partial);
        self.push_line(&line);
        true
    }

    /// Tambah beberapa baris utuh.
    pub fn push_lines<I, S>(&mut self, lines: I) -> usize
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut n = 0;
        for line in lines {
            self.push_line(line.as_ref());
            n += 1;
        }
        n
    }

    /// Tambah baris penanda dari viewer (mis. "File truncated").
    pub fn push_marker(&mut self, text: &str) {
        self.flush_partial();
        let seq = self.take_seq();
        self.lines.push_back(LogLine {
            seq,
            text: Arc::from(text),
            level: None,
            entry_level: None,
            marker: true,
            chars: display_chars(text),
        });
        self.enforce_cap();
    }

    fn take_seq(&mut self) -> i64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        seq
    }

    fn push_line(&mut self, raw: &str) {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let level = parse::level_of(raw);
        let prev = self
            .lines
            .back()
            .filter(|l| !l.marker)
            .and_then(|l| l.entry_level);
        let entry_level = level.or_else(|| continuation_level(raw, prev));
        let seq = self.take_seq();
        let chars = display_chars(raw);
        self.max_chars = self.max_chars.max(chars);
        self.lines.push_back(LogLine {
            seq,
            text: Arc::from(raw),
            level,
            entry_level,
            marker: false,
            chars,
        });
        self.enforce_cap();
    }

    fn enforce_cap(&mut self) {
        while self.lines.len() > self.cap {
            self.lines.pop_front();
            self.dropped += 1;
        }
    }

    /// Ruang tersisa sebelum batas (untuk "Load earlier").
    pub fn room(&self) -> usize {
        self.cap.saturating_sub(self.lines.len())
    }

    /// Sisipkan baris lebih lama di depan ("Load earlier"). Hanya sebanyak
    /// ruang tersisa; yang paling dekat dengan isi sekarang dipertahankan.
    /// Mengembalikan jumlah baris yang disisipkan.
    pub fn prepend_lines(&mut self, older: &[String]) -> usize {
        let room = self.room();
        let take = older.len().min(room);
        let slice = &older[older.len() - take..];
        let mut seq = self.first_seq().unwrap_or(self.next_seq);
        // Bangun dulu urut maju agar pewarisan level benar.
        let mut built: Vec<LogLine> = Vec::with_capacity(take);
        let mut prev: Option<Level> = None;
        for raw in slice {
            let raw = raw.strip_suffix('\r').unwrap_or(raw);
            let level = parse::level_of(raw);
            let entry_level = level.or_else(|| continuation_level(raw, prev));
            prev = entry_level;
            let chars = display_chars(raw);
            self.max_chars = self.max_chars.max(chars);
            built.push(LogLine {
                seq: 0,
                text: Arc::from(raw),
                level,
                entry_level,
                marker: false,
                chars,
            });
        }
        for line in built.iter_mut().rev() {
            seq -= 1;
            line.seq = seq;
        }
        // Baris lanjutan di awal isi lama kini bisa mewarisi level halaman baru.
        let mut inherited = prev;
        for line in self.lines.iter_mut() {
            if line.marker || line.level.is_some() || !is_continuation(&line.text) {
                break;
            }
            line.entry_level = inherited;
            inherited = line.entry_level;
        }
        for line in built.into_iter().rev() {
            self.lines.push_front(line);
        }
        take
    }
}

/// Baris tanpa level dianggap lanjutan entri sebelumnya kecuali dimulai
/// dengan stempel waktu (entri baru tanpa level).
fn is_continuation(raw: &str) -> bool {
    !parse::starts_new_entry(raw)
}

fn continuation_level(raw: &str, prev: Option<Level>) -> Option<Level> {
    if is_continuation(raw) { prev } else { None }
}

/// Kriteria filter.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Filter {
    /// Mask [`Level::bit`]. Baris tanpa level entri selalu tampil.
    pub levels: u8,
    pub text: String,
    pub regex: bool,
    pub case_sensitive: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            levels: ALL_LEVELS,
            text: String::new(),
            regex: false,
            case_sensitive: false,
        }
    }
}

impl Filter {
    /// Tidak menyaring apa pun.
    pub fn is_pass_all(&self) -> bool {
        self.levels & ALL_LEVELS == ALL_LEVELS && self.text.is_empty()
    }

    /// Siapkan pencocok; `Err` berisi pesan regex tidak valid.
    pub fn compile(&self) -> Result<Matcher, String> {
        let text = if self.text.is_empty() {
            TextMatch::Any
        } else if self.regex {
            let re = regex::RegexBuilder::new(&self.text)
                .case_insensitive(!self.case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| e.to_string())?;
            TextMatch::Regex(re)
        } else if self.case_sensitive {
            TextMatch::Exact(self.text.clone())
        } else {
            TextMatch::Folded(self.text.to_lowercase())
        };
        Ok(Matcher {
            levels: self.levels,
            text,
        })
    }
}

#[derive(Clone, Debug)]
enum TextMatch {
    Any,
    Exact(String),
    Folded(String),
    Regex(regex::Regex),
}

/// Filter yang sudah dikompilasi.
#[derive(Clone, Debug)]
pub struct Matcher {
    levels: u8,
    text: TextMatch,
}

impl Matcher {
    pub fn matches(&self, line: &LogLine) -> bool {
        if line.marker {
            return true;
        }
        if let Some(level) = line.entry_level
            && self.levels & level.bit() == 0
        {
            return false;
        }
        match &self.text {
            TextMatch::Any => true,
            TextMatch::Exact(s) => parse::strip_ansi(&line.text).contains(s.as_str()),
            TextMatch::Folded(s) => parse::strip_ansi(&line.text)
                .to_lowercase()
                .contains(s.as_str()),
            TextMatch::Regex(re) => re.is_match(&parse::strip_ansi(&line.text)),
        }
    }
}

/// Nomor urut baris yang lolos filter.
pub fn filter<'a>(lines: impl IntoIterator<Item = &'a LogLine>, m: &Matcher) -> Vec<i64> {
    lines
        .into_iter()
        .filter(|l| m.matches(l))
        .map(|l| l.seq)
        .collect()
}

impl LogBuffer {
    /// Filter seluruh buffer (versi sinkron, untuk tes dan buffer kecil).
    pub fn filter(&self, f: &Filter) -> Result<Vec<i64>, String> {
        let m = f.compile()?;
        Ok(filter(self.lines.iter(), &m))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_drops_oldest() {
        let mut b = LogBuffer::new(3);
        b.push_lines(["a", "b", "c", "d", "e"]);
        assert_eq!(b.len(), 3);
        assert_eq!(b.dropped(), 2);
        let texts: Vec<&str> = b.iter().map(|l| &*l.text).collect();
        assert_eq!(texts, ["c", "d", "e"]);
        assert_eq!(b.first_seq(), Some(2));
        assert_eq!(b.by_seq(3).map(|l| &*l.text), Some("d"));
        assert!(b.by_seq(1).is_none());
    }

    #[test]
    fn push_text_keeps_partial_lines() {
        let mut b = LogBuffer::new(10);
        assert_eq!(b.push_text("one\ntw"), 1);
        assert_eq!(b.push_text("o\r\nthree"), 1);
        assert_eq!(b.len(), 2);
        assert_eq!(&*b.get(1).unwrap().text, "two");
        assert!(b.flush_partial());
        assert_eq!(&*b.get(2).unwrap().text, "three");
    }

    #[test]
    fn filter_by_level_keeps_continuations() {
        let mut b = LogBuffer::new(100);
        b.push_lines([
            "2024-01-01 10:00:00 INFO started",
            "2024-01-01 10:00:01 ERROR java.lang.IllegalStateException: boom",
            "    at com.shop.Order.place(Order.java:42)",
            "    at com.shop.Api.post(Api.java:7)",
            "Caused by: java.io.IOException: closed",
            "2024-01-01 10:00:02 INFO recovered",
            "2024-01-01 10:00:03 no level here",
        ]);
        let only_errors = Filter {
            levels: Level::Error.bit(),
            ..Default::default()
        };
        let seqs = b.filter(&only_errors).unwrap();
        // Entri ERROR beserta stack trace-nya, ditambah baris tanpa level.
        assert_eq!(seqs, vec![1, 2, 3, 4, 6]);
        let info = Filter {
            levels: Level::Info.bit(),
            ..Default::default()
        };
        assert_eq!(b.filter(&info).unwrap(), vec![0, 5, 6]);
    }

    #[test]
    fn filter_by_text_and_regex() {
        let mut b = LogBuffer::new(100);
        b.push_lines(["GET /orders 200", "POST /Orders 500", "GET /users 200"]);
        let plain = Filter {
            text: "orders".into(),
            ..Default::default()
        };
        assert_eq!(b.filter(&plain).unwrap(), vec![0, 1]);
        let exact = Filter {
            text: "orders".into(),
            case_sensitive: true,
            ..Default::default()
        };
        assert_eq!(b.filter(&exact).unwrap(), vec![0]);
        let re = Filter {
            text: r"\s5\d\d$".into(),
            regex: true,
            ..Default::default()
        };
        assert_eq!(b.filter(&re).unwrap(), vec![1]);
        let bad = Filter {
            text: "(".into(),
            regex: true,
            ..Default::default()
        };
        assert!(b.filter(&bad).is_err());
    }

    #[test]
    fn prepend_respects_room_and_seq_order() {
        let mut b = LogBuffer::new(4);
        b.push_lines(["    at x", "c"]);
        let older: Vec<String> = ["a1", "a2", "2024-01-01 ERROR b"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(b.prepend_lines(&older), 2);
        let texts: Vec<&str> = b.iter().map(|l| &*l.text).collect();
        assert_eq!(texts, ["a2", "2024-01-01 ERROR b", "    at x", "c"]);
        let seqs: Vec<i64> = b.iter().map(|l| l.seq).collect();
        assert_eq!(seqs, vec![-2, -1, 0, 1]);
        // Lanjutan di awal isi lama mewarisi level halaman yang disisipkan.
        assert_eq!(b.get(2).unwrap().entry_level, Some(Level::Error));
        assert_eq!(b.prepend_lines(&older), 0);
    }

    #[test]
    fn markers_always_pass_the_filter() {
        let mut b = LogBuffer::new(10);
        b.push_lines(["2024-01-01 DEBUG x"]);
        b.push_marker("File truncated");
        let f = Filter {
            levels: Level::Error.bit(),
            ..Default::default()
        };
        assert_eq!(b.filter(&f).unwrap(), vec![1]);
    }
}
