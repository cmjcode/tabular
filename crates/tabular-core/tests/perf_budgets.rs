//! Anggaran waktu jalur panas yang dijalankan tiap ketikan atau tiap Run:
//! pemecah statement, rentang statement editor, analisis diagnostik lokal, dan
//! formatter. Tiap tes mengambil waktu terbaik dari beberapa putaran supaya
//! mesin CI yang sibuk tidak membuatnya gagal palsu; anggarannya beberapa kali
//! hasil ukur debug di mesin pengembang, jadi yang tertangkap adalah regresi
//! kompleksitas (mis. O(n²)), bukan derau.

use std::time::{Duration, Instant};

use tabular_core::autocomplete::lexer::Dialect;
use tabular_core::connection::sql::split_sql_segments;
use tabular_core::query_diagnostics::{QueryLanguage, SchemaSnapshot, analyze, statement_spans};
use tabular_core::query_tools::format_sql;

/// Waktu terbaik dari `runs` putaran.
fn best_of(runs: usize, mut f: impl FnMut()) -> Duration {
    (0..runs)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed()
        })
        .min()
        .unwrap_or_default()
}

/// Anggaran debug; build release jauh lebih cepat jadi memakai sepersepuluhnya.
fn budget(debug_ms: u64) -> Duration {
    let ms = if cfg!(debug_assertions) {
        debug_ms
    } else {
        (debug_ms / 10).max(5)
    };
    Duration::from_millis(ms)
}

/// Skrip SQL realistis: `n` statement dengan string, komentar, dan JOIN.
fn script(n: usize) -> String {
    let mut s = String::new();
    for i in 0..n {
        s.push_str(&format!(
            "-- report {i}; with a semicolon in a comment\n\
             SELECT u.id, u.name, o.total, 'it''s; quoted' AS note\n\
             FROM users u JOIN orders o ON o.user_id = u.id\n\
             WHERE o.created_at > '2026-01-01' AND u.status IN ('a', 'b') /* ; */\n\
             ORDER BY o.total DESC LIMIT {i};\n"
        ));
    }
    s
}

fn report(name: &str, bytes: usize, took: Duration, limit: Duration) {
    eprintln!("[perf] {name}: {bytes} bytes in {took:?} (budget {limit:?})");
    assert!(took < limit, "{name} took {took:?}, budget {limit:?}");
}

#[test]
fn splitting_a_large_script_stays_linear() {
    let sql = script(5_000);
    let limit = budget(MEASURE_SPLIT);
    let took = best_of(3, || {
        // Segmen menutupi seluruh teks: newline terakhir jadi segmen kosong.
        let segs = split_sql_segments(&sql, false);
        let statements = segs
            .iter()
            .filter(|s| !sql[s.raw.clone()].trim().is_empty())
            .count();
        assert_eq!(statements, 5_000);
    });
    report("split_sql_segments", sql.len(), took, limit);
}

#[test]
fn editor_statement_spans_on_a_large_document() {
    let sql = script(5_000);
    let limit = budget(MEASURE_SPANS);
    let took = best_of(3, || {
        let spans = statement_spans(&sql, Dialect::Postgres);
        assert_eq!(spans.len(), 5_000);
    });
    report("statement_spans", sql.len(), took, limit);
}

#[test]
fn local_diagnostics_on_the_largest_analyzed_document() {
    // Sedikit di bawah MAX_ANALYZED_BYTES: dokumen terbesar yang masih dianalisis.
    let max = tabular_core::query_diagnostics::MAX_ANALYZED_BYTES;
    let one = script(1);
    let sql = one.repeat((max - 1) / one.len());
    assert!(sql.len() < max && sql.len() > max - one.len());
    let schema = SchemaSnapshot::default();
    let limit = budget(MEASURE_ANALYZE);
    let took = best_of(3, || {
        let _ = analyze(&sql, QueryLanguage::Sql(Dialect::Postgres), &schema);
    });
    report("query_diagnostics::analyze", sql.len(), took, limit);
}

#[test]
fn formatting_a_long_script() {
    // 600 statement: format per statement ~0,35 s di debug; versi lama
    // (sqlformat atas seluruh dokumen, superlinear) > 3 s.
    let sql = script(600);
    let limit = budget(MEASURE_FORMAT);
    let took = best_of(3, || {
        let out = format_sql(&sql).expect("formats");
        assert!(out.len() > sql.len() / 2);
    });
    report("format_sql", sql.len(), took, limit);
}

// Anggaran debug (ms), sekitar 4-5x hasil ukur di mesin pengembang
// (2026-12-29: split 38 ms, spans 35 ms, analyze 1,98 s, format 600 stmt ~0,35 s).
const MEASURE_SPLIT: u64 = 200;
const MEASURE_SPANS: u64 = 200;
const MEASURE_ANALYZE: u64 = 8_000;
const MEASURE_FORMAT: u64 = 1_500;
