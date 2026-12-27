//! Tes Harness History: analisis, kluster JOIN, format file, merge, simpan,
//! prompt, dan validasi rekomendasi.

use std::collections::{HashMap, HashSet};

use super::file::{self, CaseSource, HarnessCase, HarnessFile};
use super::prompt::{self, RecommendSource, RecommendTarget, RecommendedCase};
use super::*;
use crate::query_stats::{ExecutionRecord, RunKind};

fn conns() -> HashMap<i64, ConnInfo> {
    HashMap::from([(
        1,
        ConnInfo {
            name: "Shop".into(),
            db_type: DatabaseType::PostgreSQL,
        },
    )])
}

fn raw(sql: &str, runs: usize) -> RawQuery {
    RawQuery {
        connection_id: 1,
        database: Some("shop".into()),
        fingerprint: crate::query_stats::fingerprint(sql),
        sql: sql.into(),
        runs,
        failures: 0,
        avg_ms: Some(10.0),
        last_run: "2026-11-30 10:00:00".into(),
    }
}

fn unique_temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tabular_harness_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ─── Analisis ────────────────────────────────────────────────────────────────

#[test]
fn join_menyatukan_tabel_ke_satu_file() {
    let rows = vec![
        raw("SELECT * FROM orders WHERE id = 5", 10),
        raw(
            "SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer_id",
            6,
        ),
        raw("SELECT * FROM customers WHERE email = 'a@b.c'", 4),
        raw("SELECT * FROM products", 3),
    ];
    let report = analyze(&rows, &conns(), &HashSet::new(), &AnalyzeOptions::default());
    assert_eq!(report.groups.len(), 2, "{:#?}", report.groups);
    let orders = &report.groups[0];
    assert_eq!(orders.primary_table, "orders");
    assert_eq!(orders.tables, vec!["orders", "customers"]);
    assert_eq!(orders.queries.len(), 3);
    assert_eq!(orders.total_runs, 20);
    assert_eq!(report.groups[1].primary_table, "products");
}

#[test]
fn kluster_tidak_melewati_batas_tabel() {
    let rows = vec![
        raw("SELECT * FROM a JOIN b ON a.id = b.a_id", 5),
        raw("SELECT * FROM c JOIN d ON c.id = d.c_id", 5),
        raw("SELECT * FROM a JOIN c ON a.id = c.a_id", 2),
    ];
    let opts = AnalyzeOptions {
        max_tables_per_file: 3,
        ..Default::default()
    };
    let report = analyze(&rows, &conns(), &HashSet::new(), &opts);
    // a+b dan c+d tidak boleh digabung (4 tabel > 3).
    assert_eq!(report.groups.len(), 2);
    assert!(report.groups.iter().all(|g| g.tables.len() <= 3));
}

#[test]
fn analisis_menyaring_jarang_terdokumentasi_dan_ddl() {
    let documented_sql = "SELECT * FROM orders WHERE status = 'open'";
    let rows = vec![
        raw("SELECT * FROM orders", 5),
        raw("SELECT * FROM refunds", 1),
        raw(documented_sql, 9),
        raw("CREATE TABLE x (id int)", 4),
    ];
    let documented = HashSet::from([crate::query_stats::fingerprint(documented_sql)]);
    let report = analyze(&rows, &conns(), &documented, &AnalyzeOptions::default());
    assert_eq!(report.total_queries, 4);
    assert_eq!(report.skipped_rare, 1);
    assert_eq!(report.skipped_documented, 1);
    assert_eq!(report.skipped_unparsed, 1);
    assert_eq!(report.groups.len(), 1);
}

#[test]
fn statement_tulis_ditandai_dan_target_jadi_tabel_utama() {
    let (kind, write, tables) = statement_tables(
        "UPDATE orders SET status = 'paid' WHERE customer_id IN (SELECT id FROM customers)",
        &DatabaseType::PostgreSQL,
    )
    .unwrap();
    assert_eq!(kind, "UPDATE");
    assert!(write);
    assert_eq!(tables[0], "orders");
}

#[test]
fn kata_sandi_disamarkan_di_kandidat() {
    let rows = vec![raw("UPDATE users SET password = 'hunter2' WHERE id = 1", 3)];
    let report = analyze(&rows, &conns(), &HashSet::new(), &AnalyzeOptions::default());
    let sql = &report.groups[0].queries[0].sql;
    assert!(!sql.contains("hunter2"), "{sql}");
}

#[tokio::test]
async fn load_raw_menggabungkan_stats_dan_history_tanpa_agent() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE query_history (id INTEGER PRIMARY KEY AUTOINCREMENT, query_text TEXT NOT NULL, \
         connection_id INTEGER NOT NULL, connection_name TEXT NOT NULL, \
         executed_at DATETIME DEFAULT CURRENT_TIMESTAMP)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (sql, ok) in [
        ("SELECT * FROM orders WHERE id = 1", true),
        ("SELECT * FROM orders WHERE id = 2", false),
        ("SELECT * FROM orders WHERE id = 3", true),
    ] {
        crate::query_stats::record(
            &pool,
            &ExecutionRecord {
                connection_id: 1,
                database_name: Some("shop".into()),
                kind: RunKind::Query,
                query_text: sql.into(),
                table_name: None,
                success: ok,
                duration_ms: 20.0,
                row_count: Some(1),
                timing: None,
            },
        )
        .await
        .unwrap();
    }
    for (sql, name) in [
        ("SELECT * FROM orders WHERE id = 9", "Shop"),
        ("SELECT * FROM customers", "Shop"),
        ("SELECT * FROM secrets", "Shop (agent)"),
    ] {
        sqlx::query(
            "INSERT INTO query_history (query_text, connection_id, connection_name) VALUES (?, 1, ?)",
        )
        .bind(sql)
        .bind(name)
        .execute(&pool)
        .await
        .unwrap();
    }
    let rows = load_raw_queries(&pool, Some(1), 30).await.unwrap();
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert_eq!(rows[0].runs, 3);
    assert_eq!(rows[0].failures, 1);
    assert_eq!(rows[0].database.as_deref(), Some("shop"));
    assert_eq!(rows[0].avg_ms, Some(20.0));
    assert_eq!(rows[1].runs, 1);
    assert!(rows.iter().all(|r| !r.sql.contains("secrets")));
}

#[tokio::test]
async fn load_raw_for_connections_isolates_projects() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::query(
        "CREATE TABLE query_history (id INTEGER PRIMARY KEY AUTOINCREMENT, query_text TEXT NOT NULL, \
         connection_id INTEGER NOT NULL, connection_name TEXT NOT NULL, \
         executed_at DATETIME DEFAULT CURRENT_TIMESTAMP)",
    )
    .execute(&pool)
    .await
    .unwrap();

    // Koneksi 1 milik project voltunes, koneksi 2 milik project lain.
    for (cid, sql) in [
        (1, "SELECT * FROM tracks WHERE id = 1"),
        (2, "SELECT * FROM invoices WHERE id = 99"),
    ] {
        crate::query_stats::record(
            &pool,
            &ExecutionRecord {
                connection_id: cid,
                database_name: Some("db".into()),
                kind: RunKind::Query,
                query_text: sql.into(),
                table_name: None,
                success: true,
                duration_ms: 15.0,
                row_count: Some(1),
                timing: None,
            },
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO query_history (query_text, connection_id, connection_name) VALUES (?, ?, ?)",
        )
        .bind(format!("{sql} /* hist */"))
        .bind(cid)
        .bind(format!("Conn {cid}"))
        .execute(&pool)
        .await
        .unwrap();
    }

    let voltunes_only = HashSet::from([1_i64]);
    let rows = load_raw_queries_for_connections(&pool, Some(&voltunes_only), None, 30)
        .await
        .unwrap();
    assert!(!rows.is_empty());
    assert!(
        rows.iter().all(|r| r.connection_id == 1),
        "query dari project lain bocor: {rows:#?}"
    );
    assert!(rows.iter().all(|r| !r.sql.contains("invoices")));

    // Filter eksplisit ke koneksi project lain juga harus kosong.
    let cross = load_raw_queries_for_connections(&pool, Some(&voltunes_only), Some(2), 30)
        .await
        .unwrap();
    assert!(cross.is_empty());

    // Project tanpa koneksi (set kosong) tidak boleh jatuh ke semua koneksi.
    let empty = HashSet::new();
    let none_rows = load_raw_queries_for_connections(&pool, Some(&empty), None, 30)
        .await
        .unwrap();
    assert!(none_rows.is_empty());
}

// ─── Format file ─────────────────────────────────────────────────────────────

fn sample_file() -> HarnessFile {
    HarnessFile {
        connection_id: Some(4),
        connection_name: "Shop".into(),
        database: Some("shop".into()),
        tables: vec!["orders".into(), "customers".into()],
        summary: "Orders and the customers who placed them.".into(),
        updated: "2026-12-03 10:15".into(),
        cases: vec![
            HarnessCase {
                label: "Unpaid Orders of a Customer".into(),
                purpose: "Lists open orders of one customer, newest first. "
                    .repeat(4)
                    .trim()
                    .to_string(),
                use_case: "Support checks what a customer still has to pay.".into(),
                notes: "Change the customer id.".into(),
                sql: "SELECT *\nFROM orders o\nJOIN customers c ON c.id = o.customer_id\nWHERE c.id = 1;"
                    .into(),
                fingerprint: "0a1b2c3d4e5f6071".into(),
                source: CaseSource::History {
                    runs: 14,
                    last_run: "2026-11-30".into(),
                },
                write: false,
            },
            HarnessCase {
                label: "Mark Order Paid".into(),
                sql: "UPDATE orders SET status = 'paid' WHERE id = 1;".into(),
                fingerprint: "ffff000011112222".into(),
                source: CaseSource::Recommended {
                    origin: "git: src/orders.rs:42".into(),
                },
                write: true,
                ..Default::default()
            },
        ],
    }
}

#[test]
fn render_parse_bolak_balik() {
    let f = sample_file();
    let text = file::render(&f);
    assert!(text.starts_with("-- tabular: connection_id=4\n"));
    assert!(text.contains("-- ## Case 2: Mark Order Paid"));
    assert!(text.contains("-- (Not documented yet."));
    assert!(text.lines().all(|l| l.chars().count() <= 110), "{text}");
    assert_eq!(file::parse(&text), f, "{text}");
}

#[test]
fn merge_tidak_menggandakan_dan_mengisi_dokumentasi() {
    let mut old = sample_file();
    old.cases[0].purpose.clear();
    old.cases[0].use_case.clear();
    let mut incoming = sample_file();
    incoming.tables = vec!["orders".into(), "payments".into()];
    incoming.cases[0].source = CaseSource::History {
        runs: 20,
        last_run: "2026-12-02".into(),
    };
    incoming.cases.push(HarnessCase {
        label: "New".into(),
        sql: "SELECT 1 FROM payments".into(),
        ..Default::default()
    });
    let (merged, stats) = file::merge(&old, &incoming);
    assert_eq!(stats.added, 1);
    assert_eq!(stats.updated, 1);
    assert_eq!(stats.unchanged, 1);
    assert_eq!(merged.cases.len(), 3);
    assert!(merged.cases[0].is_documented());
    assert_eq!(merged.tables, vec!["orders", "customers", "payments"]);
    assert!(!merged.cases[2].fingerprint.is_empty());
}

#[test]
fn simpan_membuat_lalu_menggabung_file_yang_memuat_tabel() {
    let root = unique_temp_dir("save");
    let f = sample_file();
    let first = file::save(&root, &f).unwrap();
    assert!(first.created);
    assert!(first.path.ends_with("Shop/shop/orders.sql"));

    // File baru dengan tabel utama `customers` masuk ke file yang sudah memuatnya.
    let other = HarnessFile {
        tables: vec!["customers".into()],
        cases: vec![HarnessCase {
            label: "Customer by Email".into(),
            sql: "SELECT * FROM customers WHERE email = 'x'".into(),
            ..Default::default()
        }],
        ..f.clone()
    };
    let second = file::save(&root, &other).unwrap();
    assert!(!second.created);
    assert_eq!(second.path, first.path);
    assert_eq!(second.stats.added, 1);
    let text = std::fs::read_to_string(&first.path).unwrap();
    assert_eq!(file::parse(&text).cases.len(), 3);
    assert_eq!(file::documented_fingerprints(&root).len(), 3);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn lokasi_folder_mengikuti_project() {
    let q = std::path::Path::new("/q");
    assert_eq!(
        file::harness_root(q, Some("Acme")),
        std::path::Path::new("/q/Acme/Harness History")
    );
    assert_eq!(
        file::harness_root(q, None),
        std::path::Path::new("/q/Harness History")
    );
    assert_eq!(file::safe_segment("a/b:c"), "a_b_c");
    assert_eq!(file::safe_segment(".."), "unnamed");
}

// ─── Prompt ──────────────────────────────────────────────────────────────────

#[test]
fn literal_string_disamarkan() {
    assert_eq!(
        prompt::mask_literals("SELECT * FROM t WHERE a = 'it''s' AND b = 3 -- 'x'"),
        "SELECT * FROM t WHERE a = '?' AND b = 3 -- 'x'"
    );
}

#[test]
fn kurasi_menerapkan_label_per_id() {
    let rows = vec![
        raw("SELECT * FROM orders WHERE id = 5", 10),
        raw("SELECT count(*) FROM orders", 3),
    ];
    let report = analyze(&rows, &conns(), &HashSet::new(), &AnalyzeOptions::default());
    let group = &report.groups[0];
    let user = prompt::curation_user_prompt(group, "PostgreSQL", "- orders(id int PK)\n", "");
    assert!(user.contains("### q1 (run 10 times"));
    assert!(user.contains("### q2"));

    let reply = prompt::parse_curation_reply(
        "Here you go:\n```json\n{\"summary\": \"Orders.\", \"cases\": [\
         {\"id\": \"q2\", \"label\": \"Order Count\", \"purpose\": \"Counts orders.\", \
         \"use_case\": \"Daily report.\"}, {\"id\": \"q9\", \"label\": \"Ghost\"}]}\n```",
    )
    .unwrap();
    let (f, documented) = prompt::apply_curation(group, &reply, "2026-12-03 10:00");
    assert_eq!(documented, 1);
    assert_eq!(f.summary, "Orders.");
    assert_eq!(f.cases[1].label, "Order Count");
    assert_eq!(f.cases[0].label, "Select from orders");
    assert!(prompt::parse_curation_reply("no json").is_err());
}

#[test]
fn rekomendasi_divalidasi_terhadap_skema() {
    let target = RecommendTarget {
        connection_id: 1,
        connection_name: "Shop".into(),
        database: Some("shop".into()),
        db_type: DatabaseType::PostgreSQL,
    };
    let known: HashSet<String> = ["orders", "customers"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let existing = HashSet::from([crate::query_stats::fingerprint("SELECT * FROM orders")]);
    let cases = vec![
        RecommendedCase {
            label: "Orders With Customer".into(),
            sql: "SELECT o.id, c.name FROM orders o JOIN customers c ON c.id = o.customer_id LIMIT 50"
                .into(),
            origin: "fk orders.customer_id".into(),
            ..Default::default()
        },
        RecommendedCase {
            label: "Ghost".into(),
            sql: "SELECT * FROM ghosts".into(),
            ..Default::default()
        },
        RecommendedCase {
            label: "Dup".into(),
            sql: "select *  from orders;".into(),
            ..Default::default()
        },
        RecommendedCase {
            label: "Broken".into(),
            sql: "SELEC oops".into(),
            ..Default::default()
        },
    ];
    let v = prompt::validate_recommendations(
        &cases,
        &target,
        &known,
        &existing,
        RecommendSource::Table,
        "2026-12-03 10:00",
    );
    assert_eq!(v.files.len(), 1);
    assert_eq!(v.files[0].tables, vec!["orders", "customers"]);
    assert_eq!(
        v.files[0].cases[0].source,
        CaseSource::Recommended {
            origin: "table: fk orders.customer_id".into()
        }
    );
    assert_eq!(v.rejected.len(), 3, "{:?}", v.rejected);
}
