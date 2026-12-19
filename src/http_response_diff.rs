//! Perbandingan dua respons HTTP dari riwayat (headless).
//!
//! Body JSON dinormalkan dulu (kunci diurutkan rekursif, pretty-print) karena
//! `serde_json` dibangun dengan `preserve_order`: tanpa itu urutan kunci dari
//! server akan terhitung sebagai perubahan. Diff per baris memakai
//! [`crate::ai_query_fix::line_diff`].

use crate::ai_query_fix::{DiffKind, DiffLine, line_diff_checked};
use crate::http_history::HistoryEntry;

/// Hasil perbandingan respons `a` (lama) dengan `b` (baru).
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseDiff {
    /// `Some((a, b))` hanya bila status berbeda.
    pub status: Option<(u16, u16)>,
    pub headers: Vec<DiffLine>,
    pub body: Vec<DiffLine>,
    pub identical: bool,
    /// Bagian yang berbeda terlalu besar untuk diff per baris yang presisi:
    /// semua baris lama tampil terhapus dan semua baris baru tampil ditambah.
    pub too_large: bool,
    /// Ada baris yang dipendekkan ke [`MAX_LINE_CHARS`] untuk tampilan.
    pub lines_shortened: bool,
}

/// Panjang maksimal satu baris diff yang ditampilkan (karakter).
pub const MAX_LINE_CHARS: usize = 2_000;

/// Pendekkan baris yang terlalu panjang; `true` bila ada yang dipendekkan.
fn shorten_lines(lines: &mut [DiffLine]) -> bool {
    let mut any = false;
    for l in lines.iter_mut() {
        if let Some((cut, _)) = l.text.char_indices().nth(MAX_LINE_CHARS) {
            l.text.truncate(cut);
            l.text.push('…');
            any = true;
        }
    }
    any
}

fn sort_keys(v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, sort_keys(v)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_keys).collect()),
        other => other,
    }
}

/// JSON: kunci diurutkan rekursif lalu pretty-print; selain JSON apa adanya.
pub fn normalize_body(body: &str) -> String {
    let trimmed = body.trim_start();
    if !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return body.to_string();
    }
    match serde_json::from_str::<serde_json::Value>(body) {
        Ok(v) => serde_json::to_string_pretty(&sort_keys(v)).unwrap_or_else(|_| body.to_string()),
        Err(_) => body.to_string(),
    }
}

/// Header sebagai baris `nama: nilai` dengan nama huruf kecil, terurut.
fn header_lines(headers: &[(String, String)]) -> String {
    let mut lines: Vec<String> = headers
        .iter()
        .map(|(k, v)| format!("{}: {}", k.to_ascii_lowercase(), v))
        .collect();
    lines.sort();
    lines.join("\n")
}

/// Bandingkan dua entri riwayat.
pub fn diff(a: &HistoryEntry, b: &HistoryEntry) -> ResponseDiff {
    let status = (a.status != b.status).then_some((a.status, b.status));
    let (mut headers, headers_precise) =
        line_diff_checked(&header_lines(&a.headers), &header_lines(&b.headers));
    let (mut body, body_precise) =
        line_diff_checked(&normalize_body(&a.body), &normalize_body(&b.body));
    let unchanged = |lines: &[DiffLine]| lines.iter().all(|l| l.kind == DiffKind::Same);
    let identical = status.is_none() && unchanged(&headers) && unchanged(&body);
    let lines_shortened = shorten_lines(&mut headers) | shorten_lines(&mut body);
    ResponseDiff {
        status,
        headers,
        body,
        identical,
        too_large: !(headers_precise && body_precise),
        lines_shortened,
    }
}

/// Baris tampilan diff: satu baris, atau sederet baris sama yang dilipat.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffRow {
    Line(DiffLine),
    Folded(usize),
}

/// Baris sama berturut-turut lebih dari ini dilipat.
pub const FOLD_ABOVE: usize = 6;
/// Baris konteks yang tetap tampil di tiap sisi lipatan.
const CONTEXT: usize = 3;

/// Lipat deretan baris sama: lebih dari [`FOLD_ABOVE`] baris menjadi
/// "… N unchanged lines" dengan konteks di kedua sisi; `only_changes`
/// melipat semua baris sama.
pub fn fold_unchanged(lines: &[DiffLine], only_changes: bool) -> Vec<DiffRow> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].kind != DiffKind::Same {
            out.push(DiffRow::Line(lines[i].clone()));
            i += 1;
            continue;
        }
        let start = i;
        while i < lines.len() && lines[i].kind == DiffKind::Same {
            i += 1;
        }
        let run = &lines[start..i];
        if only_changes {
            out.push(DiffRow::Folded(run.len()));
        } else if run.len() > FOLD_ABOVE {
            // Konteks hanya di sisi yang berbatasan dengan perubahan.
            let head = if start == 0 { 0 } else { CONTEXT };
            let tail = if i == lines.len() { 0 } else { CONTEXT };
            out.extend(run[..head].iter().cloned().map(DiffRow::Line));
            out.push(DiffRow::Folded(run.len() - head - tail));
            out.extend(run[run.len() - tail..].iter().cloned().map(DiffRow::Line));
        } else {
            out.extend(run.iter().cloned().map(DiffRow::Line));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(status: u16, headers: &[(&str, &str)], body: &str) -> HistoryEntry {
        HistoryEntry {
            at_ms: 0,
            method: "GET".into(),
            url: "https://h/".into(),
            status,
            error: None,
            time_ms: 1,
            size_bytes: body.len(),
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: body.into(),
            body_truncated: false,
        }
    }

    fn changes(lines: &[DiffLine]) -> Vec<(DiffKind, String)> {
        lines
            .iter()
            .filter(|l| l.kind != DiffKind::Same)
            .map(|l| (l.kind, l.text.trim().to_string()))
            .collect()
    }

    #[test]
    fn key_order_does_not_count_as_change() {
        let d = diff(
            &entry(200, &[], r#"{"a":1,"b":{"y":2,"x":1}}"#),
            &entry(200, &[], r#"{"b":{"x":1,"y":2},"a":1}"#),
        );
        assert!(changes(&d.body).is_empty(), "{:?}", d.body);
        assert!(d.identical);
    }

    #[test]
    fn value_change_is_one_removed_one_added() {
        let d = diff(
            &entry(200, &[], r#"{"a":1}"#),
            &entry(200, &[], r#"{"a":2}"#),
        );
        assert_eq!(
            changes(&d.body),
            vec![
                (DiffKind::Removed, "\"a\": 1".to_string()),
                (DiffKind::Added, "\"a\": 2".to_string()),
            ]
        );
        assert!(!d.identical);
    }

    #[test]
    fn non_json_falls_back_to_text() {
        assert_eq!(normalize_body("hello\nworld"), "hello\nworld");
        assert_eq!(normalize_body("{broken"), "{broken");
        let d = diff(&entry(200, &[], "a\nb"), &entry(200, &[], "a\nc"));
        assert_eq!(
            changes(&d.body),
            vec![
                (DiffKind::Removed, "b".to_string()),
                (DiffKind::Added, "c".to_string()),
            ]
        );
    }

    #[test]
    fn status_difference_is_reported() {
        let d = diff(&entry(200, &[], "x"), &entry(500, &[], "x"));
        assert_eq!(d.status, Some((200, 500)));
        assert!(!d.identical);
        assert_eq!(
            diff(&entry(200, &[], "x"), &entry(200, &[], "x")).status,
            None
        );
    }

    #[test]
    fn unchanged_runs_are_folded() {
        let same = |n: usize| {
            (0..n).map(|i| DiffLine {
                kind: DiffKind::Same,
                text: i.to_string(),
            })
        };
        let added = DiffLine {
            kind: DiffKind::Added,
            text: "x".into(),
        };
        let mut lines: Vec<DiffLine> = same(10).collect();
        lines.push(added.clone());
        lines.extend(same(4));
        let rows = fold_unchanged(&lines, false);
        // 10 sama di awal → lipat 7, sisakan 3 konteks; 4 sama di akhir tetap.
        assert_eq!(rows[0], DiffRow::Folded(7));
        assert_eq!(rows.len(), 1 + 3 + 1 + 4);
        let only = fold_unchanged(&lines, true);
        assert_eq!(
            only,
            vec![
                DiffRow::Folded(10),
                DiffRow::Line(added),
                DiffRow::Folded(4)
            ]
        );
    }

    #[test]
    fn huge_change_is_flagged_not_precise() {
        let a: String = (0..3000).map(|i| format!("a{i}\n")).collect();
        let b: String = (0..3000).map(|i| format!("b{i}\n")).collect();
        let d = diff(&entry(200, &[], &a), &entry(200, &[], &b));
        assert!(d.too_large);
        let small = diff(&entry(200, &[], "x\ny"), &entry(200, &[], "x\nz"));
        assert!(!small.too_large);
        assert!(!small.lines_shortened);
    }

    #[test]
    fn long_lines_are_shortened() {
        let long = "x".repeat(MAX_LINE_CHARS + 50);
        let d = diff(&entry(200, &[], &long), &entry(200, &[], "y"));
        assert!(d.lines_shortened);
        assert!(
            d.body
                .iter()
                .all(|l| l.text.chars().count() <= MAX_LINE_CHARS + 1)
        );
    }

    #[test]
    fn header_case_is_ignored() {
        let d = diff(
            &entry(200, &[("Content-Type", "json"), ("X-A", "1")], ""),
            &entry(200, &[("x-a", "1"), ("content-type", "json")], ""),
        );
        assert!(changes(&d.headers).is_empty(), "{:?}", d.headers);
        assert!(d.identical);
    }
}
