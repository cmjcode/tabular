//! Parser `text/event-stream` inkremental mengikuti WHATWG HTML "event
//! stream interpretation". Byte datang per potongan (chunk) dari jaringan;
//! baris dan event boleh terpotong di mana saja.

/// Satu event yang sudah di-dispatch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SseEvent {
    /// Tipe event (`event:`); `None` = tipe bawaan "message".
    pub event: Option<String>,
    pub data: String,
    /// `id:` yang ditulis di blok event ini.
    pub id: Option<String>,
    /// `retry:` (milidetik) di blok event ini.
    pub retry: Option<u64>,
    /// Data atau baris melebihi `MAX_MESSAGE_TEXT` dan dipotong.
    pub truncated: bool,
}

/// Batas byte satu baris dan data satu event; sisanya dibuang supaya server
/// yang tidak pernah mengirim baris baru/baris kosong tidak menghabiskan memori.
const MAX_BUFFER: usize = super::MAX_MESSAGE_TEXT;

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

#[derive(Default)]
pub struct SseParser {
    /// Baris yang belum berakhir.
    line: Vec<u8>,
    /// Chunk sebelumnya berakhir di CR: LF pertama berikutnya bagian dari CRLF.
    pending_cr: bool,
    bom_checked: bool,
    data: String,
    event: String,
    id: Option<String>,
    retry: Option<u64>,
    /// Last event ID yang bertahan antar event (untuk `Last-Event-ID`).
    last_id: Option<String>,
    /// Baris yang sedang dibaca sudah dipotong.
    line_truncated: bool,
    /// Data event yang sedang dikumpulkan sudah dipotong.
    truncated: bool,
}

impl SseParser {
    /// Masukkan byte berikutnya; kembalikan event yang selesai.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        for &b in bytes {
            if self.pending_cr {
                self.pending_cr = false;
                if b == b'\n' {
                    continue;
                }
            }
            match b {
                b'\n' => self.end_line(&mut out),
                b'\r' => {
                    self.end_line(&mut out);
                    self.pending_cr = true;
                }
                _ => {
                    if self.line.len() >= MAX_BUFFER {
                        // Baris kepanjangan: byte sisanya dibuang sampai baris baru.
                        self.line_truncated = true;
                        continue;
                    }
                    self.line.push(b);
                    if !self.bom_checked && self.line.len() >= BOM.len() {
                        self.check_bom();
                    }
                }
            }
        }
        out
    }

    /// Id event terakhir yang diterima (kosong dianggap tidak ada).
    pub fn last_event_id(&self) -> Option<&str> {
        self.last_id.as_deref().filter(|s| !s.is_empty())
    }

    /// BOM UTF-8 dibuang sekali, hanya di awal stream.
    fn check_bom(&mut self) {
        if self.line.starts_with(&BOM) {
            self.line.drain(..BOM.len());
        }
        self.bom_checked = true;
    }

    fn end_line(&mut self, out: &mut Vec<SseEvent>) {
        if !self.bom_checked {
            self.check_bom();
        }
        let raw = std::mem::take(&mut self.line);
        let line_cut = std::mem::take(&mut self.line_truncated);
        let line = String::from_utf8_lossy(&raw);
        if line.is_empty() {
            if let Some(ev) = self.dispatch() {
                out.push(ev);
            }
            return;
        }
        if line.starts_with(':') {
            return; // komentar
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line.as_ref(), ""),
        };
        match field {
            "event" => self.event = value.to_string(),
            "data" => {
                if line_cut {
                    self.truncated = true;
                }
                let room = MAX_BUFFER.saturating_sub(self.data.len());
                if value.len() < room {
                    self.data.push_str(value);
                    self.data.push('\n');
                } else {
                    // Potong di batas karakter; data berikutnya diabaikan.
                    let mut cut = room.min(value.len());
                    while cut > 0 && !value.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    self.data.push_str(&value[..cut]);
                    self.truncated = true;
                }
            }
            "id" => {
                if !value.contains('\0') {
                    self.id = Some(value.to_string());
                    self.last_id = Some(value.to_string());
                }
            }
            "retry" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                self.retry = value.parse().ok();
            }
            _ => {} // field tak dikenal diabaikan
        }
    }

    fn dispatch(&mut self) -> Option<SseEvent> {
        let event = std::mem::take(&mut self.event);
        let id = self.id.take();
        let retry = self.retry.take();
        let truncated = std::mem::take(&mut self.truncated);
        if self.data.is_empty() {
            return None;
        }
        let mut data = std::mem::take(&mut self.data);
        if data.ends_with('\n') {
            data.pop();
        }
        Some(SseEvent {
            event: (!event.is_empty()).then_some(event),
            data,
            id,
            retry,
            truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(chunks: &[&[u8]]) -> (Vec<SseEvent>, SseParser) {
        let mut p = SseParser::default();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(p.push(c));
        }
        (out, p)
    }

    fn data_of(events: &[SseEvent]) -> Vec<&str> {
        events.iter().map(|e| e.data.as_str()).collect()
    }

    #[test]
    fn dispatches_on_blank_line() {
        let (ev, _) = parse(&[b"data: hello\n\n"]);
        assert_eq!(
            ev,
            vec![SseEvent {
                data: "hello".into(),
                ..Default::default()
            }]
        );
    }

    #[test]
    fn multi_line_data_joined_with_newline() {
        let (ev, _) = parse(&[b"data: a\ndata:b\ndata:  c\n\n"]);
        // Hanya satu spasi di depan yang dibuang.
        assert_eq!(data_of(&ev), vec!["a\nb\n c"]);
    }

    #[test]
    fn comments_and_unknown_fields_ignored() {
        let (ev, _) = parse(&[b": keep-alive\nfoo: bar\nnodata\ndata: x\n\n:\n\n"]);
        assert_eq!(data_of(&ev), vec!["x"]);
        assert_eq!(ev[0].event, None);
    }

    #[test]
    fn crlf_split_across_chunks() {
        let (ev, _) = parse(&[b"data: 1\r", b"\n\r", b"\ndata: 2\r\r"]);
        assert_eq!(data_of(&ev), vec!["1", "2"]);
        // CR saja juga mengakhiri baris; LF yang sendirian tetap baris kosong.
        let (ev, _) = parse(&[b"data: a\r\rdata: b\n\n"]);
        assert_eq!(data_of(&ev), vec!["a", "b"]);
    }

    #[test]
    fn event_type_and_id() {
        let (ev, p) = parse(&[b"event: update\nid: 7\ndata: {}\n\ndata: next\n\n"]);
        assert_eq!(ev[0].event.as_deref(), Some("update"));
        assert_eq!(ev[0].id.as_deref(), Some("7"));
        assert_eq!(ev[1].event, None);
        assert_eq!(ev[1].id, None);
        assert_eq!(p.last_event_id(), Some("7"));
        // Id dengan NUL diabaikan.
        let (_, p) = parse(&[b"id: 1\0x\ndata: a\n\n"]);
        assert_eq!(p.last_event_id(), None);
    }

    #[test]
    fn retry_only_digits() {
        let (ev, _) = parse(&[b"retry: 3000\ndata: a\n\nretry: 3s\ndata: b\n\n"]);
        assert_eq!(ev[0].retry, Some(3000));
        assert_eq!(ev[1].retry, None);
    }

    #[test]
    fn empty_data_does_not_dispatch() {
        let (ev, _) = parse(&[b"event: ping\n\nid: 3\n\n"]);
        assert!(ev.is_empty());
        // Tipe event direset: event berikutnya bertipe bawaan.
        let (ev, _) = parse(&[b"event: ping\n\ndata: x\n\n"]);
        assert_eq!(ev[0].event, None);
        // `data:` kosong tetap event dengan data kosong.
        let (ev, _) = parse(&[b"data:\n\n"]);
        assert_eq!(data_of(&ev), vec![""]);
    }

    #[test]
    fn bom_is_stripped() {
        let (ev, _) = parse(&[&[0xEF, 0xBB], &[0xBF], b"data: a\n\n"]);
        assert_eq!(data_of(&ev), vec!["a"]);
        // BOM di tengah stream tidak dibuang (masuk nama field tak dikenal).
        let mut later = b"data: a\n\n".to_vec();
        later.extend_from_slice(&BOM);
        later.extend_from_slice(b"data: b\n\n");
        let (ev, _) = parse(&[&later]);
        assert_eq!(data_of(&ev), vec!["a"]);
    }

    #[test]
    fn endless_line_and_data_are_capped() {
        // Baris tanpa baris baru: buffer tidak tumbuh melewati batas.
        let mut p = SseParser::default();
        let chunk = vec![b'x'; 64 * 1024];
        let mut line = b"data: ".to_vec();
        line.extend_from_slice(&chunk);
        assert!(p.push(&line).is_empty());
        for _ in 0..40 {
            assert!(p.push(&chunk).is_empty());
        }
        assert!(p.line.len() <= MAX_BUFFER);
        let ev = p.push(b"\n\n");
        assert_eq!(ev.len(), 1);
        assert!(ev[0].truncated);
        assert!(ev[0].data.len() <= MAX_BUFFER);

        // Banyak baris data tanpa baris kosong: data dibatasi.
        let mut p = SseParser::default();
        let mut row = b"data: ".to_vec();
        row.extend_from_slice(&vec![b'y'; 1000]);
        row.push(b'\n');
        for _ in 0..3_000 {
            assert!(p.push(&row).is_empty());
        }
        assert!(p.data.len() <= MAX_BUFFER);
        let ev = p.push(b"\n");
        assert_eq!(ev.len(), 1);
        assert!(ev[0].truncated);
        assert!(ev[0].data.len() <= MAX_BUFFER);

        // Event berikutnya normal lagi.
        let ev = p.push(b"data: ok\n\n");
        assert_eq!(data_of(&ev), vec!["ok"]);
        assert!(!ev[0].truncated);
    }

    #[test]
    fn no_dispatch_without_trailing_blank_line() {
        let (ev, mut p) = parse(&[b"data: a\n", b"data: b"]);
        assert!(ev.is_empty());
        let ev = p.push(b"\n\n");
        assert_eq!(data_of(&ev), vec!["a\nb"]);
        // UTF-8 rusak didekode lossy.
        let ev = p.push(b"data: \xFF\n\n");
        assert_eq!(data_of(&ev), vec!["\u{FFFD}"]);
    }
}
