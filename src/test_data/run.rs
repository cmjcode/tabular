//! Generate baris dari rencana + sampel, render statement, dan jalankan
//! semuanya dalam satu transaksi. Setiap statement dinilai
//! `connection_safety::assess`; koneksi Production dan mode Read-only
//! ditolak (D2). Cancel membatalkan transaksi sehingga database tidak berubah.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

use super::plan::GenPlan;
use super::sample::Samples;
use super::sql;
use super::values::{Ctx, Family, Gen, Lit, family, generator_for};
use super::{BATCH_ROWS, FkRef, TableSchema, same_table, table_key};
use crate::connection_env::Environment;
use crate::connection_safety::{SafetyMode, Verdict, assess};
use crate::data_transfer::catalog::Endpoint;
use crate::models::enums::DatabaseType;

/// Pilihan user untuk satu run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GenOptions {
    pub seed: u64,
    /// `(table_key, kolom huruf kecil)` → generator pengganti.
    pub overrides: HashMap<(String, String), Gen>,
}

impl GenOptions {
    pub fn gen_for(&self, db: &DatabaseType, table: &str, col: &super::ColumnSchema) -> Gen {
        self.overrides
            .get(&(table_key(table), col.name.to_lowercase()))
            .cloned()
            .unwrap_or_else(|| generator_for(col, db))
    }
}

/// Baris yang sudah dibuat untuk satu tabel.
#[derive(Clone, Debug, PartialEq)]
pub struct TableRows {
    pub table: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Lit>>,
    /// Ada kolom identity/auto yang diisi eksplisit.
    pub explicit_identity: Vec<String>,
}

/// Hasil [`generate`].
#[derive(Clone, Debug, PartialEq)]
pub struct Generated {
    pub db: DatabaseType,
    pub tables: Vec<TableRows>,
    /// `UPDATE` pass kedua untuk FK yang ditunda.
    pub updates: Vec<String>,
    /// Catatan untuk user (mis. FK yang dibiarkan NULL).
    pub notes: Vec<String>,
}

impl Generated {
    pub fn total_rows(&self) -> usize {
        self.tables.iter().map(|t| t.rows.len()).sum()
    }
}

/// Kolom yang dibutuhkan sampling sebelum [`generate`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub seq_columns: Vec<(String, String)>,
    pub parents: Vec<(String, Vec<String>)>,
}

fn fk_columns(schema: &TableSchema) -> HashSet<String> {
    schema
        .fks
        .iter()
        .flat_map(|f| f.columns.iter().map(|c| c.to_lowercase()))
        .collect()
}

/// Kolom urutan (MAX) dan kunci induk yang perlu dibaca untuk rencana ini.
pub fn needs(
    db: &DatabaseType,
    plan: &GenPlan,
    schemas: &[TableSchema],
    opts: &GenOptions,
) -> Needs {
    let mut out = Needs::default();
    for step in &plan.steps {
        let Some(schema) = schemas.iter().find(|s| same_table(&s.name, &step.table)) else {
            continue;
        };
        let fk_cols = fk_columns(schema);
        for col in schema.columns.iter().filter(|c| !c.generated) {
            if fk_cols.contains(&col.name.to_lowercase()) {
                continue;
            }
            if opts.gen_for(db, &schema.name, col) == Gen::Sequence {
                out.seq_columns
                    .push((schema.name.clone(), col.name.clone()));
            }
        }
        for fk in &schema.fks {
            let entry = (fk.ref_table.clone(), fk.ref_columns.clone());
            if !out.parents.contains(&entry) {
                out.parents.push(entry);
            }
        }
    }
    out
}

/// Penanda run 6 digit heksadesimal dari seed (lebar tetap agar sufiks unik
/// `-<tag><baris>` tidak ambigu).
pub fn run_tag(seed: u64) -> String {
    format!("{:06x}", seed & 0x00ff_ffff)
}

/// FNV-1a: seed per tabel agar urutan tabel tidak mengubah baris tabel lain.
fn table_seed(seed: u64, table: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in table_key(table).bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    seed ^ h
}

/// Kunci induk sebagai literal: kolom anak integer → angka, lainnya teks.
fn key_lit(value: &str, fam: Family) -> Lit {
    match fam {
        Family::Int { .. } | Family::Year => value
            .trim()
            .parse()
            .map(Lit::Int)
            .unwrap_or_else(|_| Lit::Text(value.to_string())),
        Family::Decimal { .. } | Family::Float if super::sql::is_numeric_literal(value.trim()) => {
            Lit::Num(value.trim().to_string())
        }
        Family::Decimal { .. } | Family::Float => Lit::Text(value.to_string()),
        Family::Bool => Lit::Bool(value == "1" || value.eq_ignore_ascii_case("true")),
        _ => Lit::Text(value.to_string()),
    }
}

fn lit_key(v: &Lit) -> String {
    format!("{v:?}")
}

/// Kumpulan tupel kunci induk untuk satu FK: baris yang dibuat di run ini
/// (bila induk ikut diisi dan kolom kuncinya ditulis) ditambah baris yang
/// sudah ada.
fn parent_pool(
    db: &DatabaseType,
    child: &TableSchema,
    fk: &FkRef,
    generated: &[TableRows],
    samples: &Samples,
    include_generated: bool,
) -> Vec<Vec<Lit>> {
    let mut pool: Vec<Vec<Lit>> = Vec::new();
    if include_generated
        && let Some(parent) = generated
            .iter()
            .find(|t| same_table(&t.table, &fk.ref_table))
    {
        let idx: Option<Vec<usize>> = fk
            .ref_columns
            .iter()
            .map(|rc| {
                parent
                    .columns
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(rc))
            })
            .collect();
        if let Some(idx) = idx {
            pool.extend(
                parent
                    .rows
                    .iter()
                    .map(|r| idx.iter().map(|&i| r[i].clone()).collect::<Vec<_>>())
                    .filter(|t| !t.contains(&Lit::Null)),
            );
        }
    }
    let fams: Vec<Family> = fk
        .columns
        .iter()
        .map(|c| {
            child
                .column(c)
                .map(|col| family(&col.data_type, db))
                .unwrap_or(Family::Text)
        })
        .collect();
    for tuple in samples.parents(&fk.ref_table, &fk.ref_columns) {
        if tuple.len() == fams.len() {
            pool.push(
                tuple
                    .iter()
                    .zip(&fams)
                    .map(|(v, f)| key_lit(v, *f))
                    .collect(),
            );
        }
    }
    pool
}

fn missing_parent(table: &str, parent: &str) -> String {
    format!(
        "\"{table}\" needs existing rows in \"{parent}\", which has none. \
         Add \"{parent}\" to the tables to fill, or insert at least one row there first"
    )
}

/// Buat semua baris. Murni (tanpa I/O); seed yang sama + sampel yang sama
/// memberi hasil yang sama.
pub fn generate(
    db: &DatabaseType,
    plan: &GenPlan,
    schemas: &[TableSchema],
    samples: &Samples,
    opts: &GenOptions,
) -> Result<Generated, String> {
    let tag = run_tag(opts.seed);
    let mut tables: Vec<TableRows> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    for step in &plan.steps {
        let schema = schemas
            .iter()
            .find(|s| same_table(&s.name, &step.table))
            .ok_or_else(|| format!("Table \"{}\" was not found", step.table))?;
        let mut rng = StdRng::seed_from_u64(table_seed(opts.seed, &schema.name));
        let fk_cols = fk_columns(schema);

        // Kolom yang ditulis, urut definisi tabel.
        enum Source {
            /// Generator, unik, panjang maksimum, awal urutan.
            Value(Gen, bool, Option<usize>, i64),
            Fk(usize, usize),
        }
        let mut columns: Vec<String> = Vec::new();
        let mut sources: Vec<Source> = Vec::new();
        let mut explicit_identity = Vec::new();
        for col in schema.columns.iter().filter(|c| !c.generated) {
            let lower = col.name.to_lowercase();
            if fk_cols.contains(&lower) {
                // Kolom pertama FK yang memuatnya menentukan nilainya.
                let (f, pos) = schema
                    .fks
                    .iter()
                    .enumerate()
                    .find_map(|(f, fk)| {
                        fk.columns
                            .iter()
                            .position(|c| c.eq_ignore_ascii_case(&col.name))
                            .map(|p| (f, p))
                    })
                    .unwrap_or((0, 0));
                columns.push(col.name.clone());
                sources.push(Source::Fk(f, pos));
                continue;
            }
            let generator = opts.gen_for(db, &schema.name, col);
            if generator.omitted() {
                continue;
            }
            if col.auto {
                explicit_identity.push(col.name.clone());
            }
            columns.push(col.name.clone());
            let start = samples.start_for(&schema.name, &col.name);
            sources.push(Source::Value(
                generator,
                col.unique || col.primary_key,
                col.max_len,
                start,
            ));
        }

        // Kumpulan kunci induk per FK yang diisi saat INSERT.
        // Vec (bukan HashMap) agar urutan pemakaian rng tetap per seed.
        let mut pools: Vec<(usize, Vec<Vec<Lit>>)> = Vec::new();
        for &f in &step.insert_fks {
            let fk = &schema.fks[f];
            let pool = parent_pool(db, schema, fk, &tables, samples, true);
            if pool.is_empty() && !schema.fk_nullable(fk) {
                return Err(missing_parent(&schema.name, &fk.ref_table));
            }
            pools.push((f, pool));
        }
        let unique_fk: HashSet<usize> = step
            .insert_fks
            .iter()
            .copied()
            .filter(|f| {
                let fk = &schema.fks[*f];
                fk.columns.len() == 1
                    && schema.column(&fk.columns[0]).is_some_and(|c| {
                        c.unique || (c.primary_key && schema.primary_key().len() == 1)
                    })
            })
            .collect();

        // PK yang memuat kolom FK (mis. tabel penghubung) harus unik per baris.
        let pk_idx: Vec<usize> = schema
            .primary_key()
            .iter()
            .filter_map(|pk| {
                columns
                    .iter()
                    .position(|c| c.eq_ignore_ascii_case(&pk.name))
            })
            .collect();
        let pk_has_fk = schema
            .primary_key()
            .iter()
            .any(|pk| fk_cols.contains(&pk.name.to_lowercase()));
        let mut seen_pk: HashSet<String> = HashSet::new();

        let mut rows: Vec<Vec<Lit>> = Vec::with_capacity(step.rows);
        for r in 0..step.rows {
            let mut attempt = 0;
            loop {
                let mut picked: HashMap<usize, Vec<Lit>> = HashMap::new();
                for (f, pool) in &pools {
                    let f = *f;
                    let tuple = if pool.is_empty() {
                        vec![Lit::Null; schema.fks[f].columns.len()]
                    } else if unique_fk.contains(&f) {
                        if r >= pool.len() {
                            return Err(format!(
                                "\"{}\" can hold only one row per \"{}\" row, and there are only {} of them. \
                                 Lower the row count",
                                schema.name,
                                schema.fks[f].ref_table,
                                pool.len()
                            ));
                        }
                        pool[r].clone()
                    } else {
                        pool[rng.random_range(0..pool.len())].clone()
                    };
                    picked.insert(f, tuple);
                }
                let row: Vec<Lit> = sources
                    .iter()
                    .map(|s| match s {
                        Source::Value(generator, unique, max_len, start) => generator.value(
                            &mut rng,
                            &Ctx {
                                row: r,
                                seq_start: *start,
                                run_tag: &tag,
                                unique: *unique,
                                max_len: *max_len,
                            },
                        ),
                        Source::Fk(f, pos) => picked
                            .get(f)
                            .and_then(|t| t.get(*pos))
                            .cloned()
                            .unwrap_or(Lit::Null),
                    })
                    .collect();
                if pk_has_fk && !pk_idx.is_empty() {
                    let key = pk_idx
                        .iter()
                        .map(|&i| lit_key(&row[i]))
                        .collect::<Vec<_>>()
                        .join("\u{1f}");
                    if !seen_pk.insert(key) {
                        attempt += 1;
                        if attempt > 200 {
                            return Err(format!(
                                "Not enough distinct parent key combinations for the primary key of \"{}\". \
                                 Lower the row count or fill the parent tables with more rows",
                                schema.name
                            ));
                        }
                        continue;
                    }
                }
                rows.push(row);
                break;
            }
        }
        tables.push(TableRows {
            table: schema.name.clone(),
            columns,
            rows,
            explicit_identity,
        });
    }

    // Pass kedua: FK yang ditunda.
    let mut updates = Vec::new();
    for step in &plan.steps {
        if step.deferred_fks.is_empty() {
            continue;
        }
        let Some(schema) = schemas.iter().find(|s| same_table(&s.name, &step.table)) else {
            continue;
        };
        let Some(own) = tables
            .iter()
            .position(|t| same_table(&t.table, &schema.name))
        else {
            continue;
        };
        let pk_idx: Option<Vec<(String, usize)>> = {
            let pk = schema.primary_key();
            if pk.is_empty() {
                None
            } else {
                pk.iter()
                    .map(|c| {
                        tables[own]
                            .columns
                            .iter()
                            .position(|x| x.eq_ignore_ascii_case(&c.name))
                            .map(|i| (c.name.clone(), i))
                    })
                    .collect()
            }
        };
        let Some(pk_idx) = pk_idx else {
            notes.push(format!(
                "\"{}\" has no primary key that this run writes, so its nullable foreign keys stay NULL",
                schema.name
            ));
            continue;
        };
        let mut rng = StdRng::seed_from_u64(table_seed(opts.seed ^ 0x5eed, &schema.name));
        for &f in &step.deferred_fks {
            let fk = &schema.fks[f];
            let self_ref = same_table(&fk.ref_table, &schema.name);
            let pool = parent_pool(db, schema, fk, &tables, samples, true);
            if pool.is_empty() {
                notes.push(format!(
                    "\"{}\".{} stays NULL: \"{}\" has no rows to reference",
                    schema.name,
                    fk.columns.join(", "),
                    fk.ref_table
                ));
                continue;
            }
            let existing = if self_ref {
                pool.len() - tables[own].rows.len().min(pool.len())
            } else {
                0
            };
            for (r, row) in tables[own].rows.iter().enumerate() {
                // Referensi diri: baris pertama jadi akar, baris lain menunjuk
                // baris sebelumnya atau baris yang sudah ada (membentuk pohon).
                let choice = if self_ref {
                    let candidates = r + existing;
                    if candidates == 0 {
                        continue;
                    }
                    let k = rng.random_range(0..candidates);
                    if k < r {
                        k
                    } else {
                        tables[own].rows.len() + (k - r)
                    }
                } else {
                    rng.random_range(0..pool.len())
                };
                let Some(tuple) = pool.get(choice) else {
                    continue;
                };
                let set: Vec<(String, Lit)> = fk
                    .columns
                    .iter()
                    .cloned()
                    .zip(tuple.iter().cloned())
                    .collect();
                let key: Vec<(String, Lit)> = pk_idx
                    .iter()
                    .map(|(n, i)| (n.clone(), row[*i].clone()))
                    .collect();
                updates.push(sql::update_row(db, &schema.name, &set, &key));
            }
        }
    }

    Ok(Generated {
        db: db.clone(),
        tables,
        updates,
        notes,
    })
}

/// Statement lengkap dalam urutan eksekusi.
pub fn statements(generator: &Generated) -> Vec<String> {
    let db = &generator.db;
    let mut out = Vec::new();
    for t in &generator.tables {
        if t.rows.is_empty() {
            continue;
        }
        let identity = !t.explicit_identity.is_empty();
        if identity && matches!(db, DatabaseType::MsSQL) {
            out.push(sql::mssql_identity_insert(&t.table, true));
        }
        out.extend(sql::insert_batches(
            db, &t.table, &t.columns, &t.rows, BATCH_ROWS, identity,
        ));
        if identity && matches!(db, DatabaseType::MsSQL) {
            out.push(sql::mssql_identity_insert(&t.table, false));
        }
    }
    out.extend(generator.updates.iter().cloned());
    if matches!(db, DatabaseType::PostgreSQL) {
        for t in &generator.tables {
            for c in &t.explicit_identity {
                out.push(sql::pg_sync_sequence(&t.table, c));
            }
        }
    }
    out
}

/// Alasan penolakan sebelum apa pun dibaca atau ditulis (D2).
pub fn refusal(env: Option<Environment>, mode: SafetyMode) -> Option<String> {
    if env == Some(Environment::Production) {
        return Some(
            "Test data is never generated on a Production connection. \
             Use a local, development or test database"
                .into(),
        );
    }
    if mode == SafetyMode::ReadOnly {
        return Some(
            "This connection is in Read-only Safety mode, so no rows can be written".into(),
        );
    }
    None
}

/// Nilai setiap statement dengan mode Safety. `Err` = diblokir; `Ok` berisi
/// konfirmasi `(judul, alasan)` unik yang harus disetujui user.
pub fn preflight(
    db: &DatabaseType,
    statements: &[String],
    mode: SafetyMode,
) -> Result<Vec<(String, String)>, String> {
    let mut confirms: Vec<(String, String)> = Vec::new();
    for st in statements {
        match assess(db, st, mode) {
            Verdict::Allow => {}
            Verdict::Confirm { title, reason } => {
                if !confirms.iter().any(|(t, _)| t == &title) {
                    confirms.push((title, reason));
                }
            }
            Verdict::Block { reason } => return Err(reason),
        }
    }
    Ok(confirms)
}

/// Kendali run dari UI: tombol Cancel dan progres.
#[derive(Debug, Default)]
pub struct RunControl {
    pub cancel: AtomicBool,
    /// Statement yang sudah diserahkan ke database.
    pub done: AtomicUsize,
    pub total: AtomicUsize,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RunError {
    #[error("{0}")]
    Refused(String),
    #[error("These statements need your confirmation first: {}", .0.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join(", "))]
    NeedsConfirmation(Vec<(String, String)>),
    #[error("Cancelled. Nothing was written: the transaction was rolled back")]
    Cancelled,
    #[error("Generating test data failed and nothing was written: {0}")]
    Failed(String),
}

const CANCELLED: &str = "\u{1f}tabular-test-data-cancelled";

/// Jalankan `statements` dalam satu transaksi. Endpoint harus sudah
/// tersambung. Pemeriksaan [`refusal`] dan [`preflight`] diulang di sini agar
/// bug UI tidak bisa melewatinya.
pub async fn execute(
    ep: &Endpoint,
    statements: Vec<String>,
    env: Option<Environment>,
    mode: SafetyMode,
    confirmed: bool,
    control: Arc<RunControl>,
) -> Result<usize, RunError> {
    if let Some(reason) = refusal(env, mode) {
        return Err(RunError::Refused(reason));
    }
    let confirms = preflight(ep.db_type(), &statements, mode).map_err(RunError::Refused)?;
    if !confirms.is_empty() && !confirmed {
        return Err(RunError::NeedsConfirmation(confirms));
    }
    run_atomic(ep, statements, control, |_, _| {}).await
}

/// Inti [`execute`]: `after_each(i, control)` dipanggil sebelum statement
/// ke-`i` (i ≥ 1) diserahkan, yaitu setelah `i` statement berjalan.
pub(crate) async fn run_atomic<F>(
    ep: &Endpoint,
    statements: Vec<String>,
    control: Arc<RunControl>,
    after_each: F,
) -> Result<usize, RunError>
where
    F: Fn(usize, &RunControl) + Send + 'static,
{
    control.total.store(statements.len(), Ordering::Relaxed);
    control.done.store(0, Ordering::Relaxed);
    let c = control.clone();
    let iter = statements.into_iter().enumerate().map(move |(i, s)| {
        if i > 0 {
            after_each(i, &c);
        }
        c.done.store(i, Ordering::Relaxed);
        if c.cancel.load(Ordering::Relaxed) {
            Err(CANCELLED.to_string())
        } else {
            Ok(s)
        }
    });
    match ep.execute_atomic_checked(iter).await {
        Ok(n) => {
            control.done.store(n, Ordering::Relaxed);
            Ok(n)
        }
        Err(e) if e == CANCELLED => Err(RunError::Cancelled),
        Err(e) => Err(RunError::Failed(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::*;
    use super::super::meta::fetch_schemas;
    use super::super::plan::build_plan;
    use super::super::sample::sample;
    use super::*;
    use crate::schema_compare::fetch::tests::sqlite_endpoint;

    const SHOP: &str = "
        CREATE TABLE teams (id INTEGER PRIMARY KEY, name TEXT NOT NULL, code VARCHAR(12) NOT NULL UNIQUE);
        INSERT INTO teams (id, name, code) VALUES (5, 'existing', 'X1');
        CREATE TABLE people (
          id INTEGER PRIMARY KEY,
          email TEXT NOT NULL UNIQUE,
          team_id INTEGER NOT NULL REFERENCES teams(id),
          manager_id INTEGER REFERENCES people(id),
          joined_at TEXT,
          salary NUMERIC(10,2)
        );";

    async fn prepared(ep: &Endpoint, seed: u64, people: usize) -> Generated {
        let names = vec!["people".to_string(), "teams".to_string()];
        let schemas = fetch_schemas(ep, &names).await.expect("schemas");
        let plan =
            build_plan(&schemas, &[("people".into(), people), ("teams".into(), 3)]).expect("plan");
        let opts = GenOptions {
            seed,
            ..Default::default()
        };
        let n = needs(ep.db_type(), &plan, &schemas, &opts);
        let samples = sample(ep, &n.seq_columns, &n.parents)
            .await
            .expect("sample");
        generate(ep.db_type(), &plan, &schemas, &samples, &opts).expect("generate")
    }

    async fn count(ep: &Endpoint, sql: &str) -> i64 {
        ep.query(sql)
            .await
            .expect("count")
            .first_value()
            .and_then(|v| v.parse().ok())
            .expect("number")
    }

    #[tokio::test]
    async fn run_inserts_and_rolls_back_on_cancel() {
        let ep = sqlite_endpoint(SHOP).await;
        let generator = prepared(&ep, 7, 1200).await;
        let stmts = statements(&generator);
        // teams: 1 insert; people: 3 batch (500) + UPDATE manager_id.
        assert!(stmts.len() > 4);

        // Cancel setelah dua statement berjalan: tidak ada yang tersimpan.
        let control = Arc::new(RunControl::default());
        let res = run_atomic(&ep, stmts.clone(), control.clone(), |i, c| {
            if i == 2 {
                c.cancel.store(true, Ordering::Relaxed);
            }
        })
        .await;
        assert_eq!(res, Err(RunError::Cancelled));
        assert_eq!(count(&ep, "SELECT COUNT(*) FROM people").await, 0);
        assert_eq!(count(&ep, "SELECT COUNT(*) FROM teams").await, 1);

        let control = Arc::new(RunControl::default());
        let n = execute(
            &ep,
            stmts.clone(),
            None,
            SafetyMode::Standard,
            true,
            control.clone(),
        )
        .await
        .expect("run");
        assert_eq!(n, stmts.len());
        assert_eq!(control.done.load(Ordering::Relaxed), stmts.len());
        assert_eq!(count(&ep, "SELECT COUNT(*) FROM people").await, 1200);
        assert_eq!(count(&ep, "SELECT COUNT(*) FROM teams").await, 4);
        // Kunci baru mulai setelah MAX yang ada.
        assert_eq!(
            count(&ep, "SELECT MIN(id) FROM teams WHERE id <> 5").await,
            6
        );
        // Setiap FK menunjuk baris yang ada.
        assert_eq!(
            count(
                &ep,
                "SELECT COUNT(*) FROM people WHERE team_id NOT IN (SELECT id FROM teams)"
            )
            .await,
            0
        );
        assert_eq!(
            count(
                &ep,
                "SELECT COUNT(*) FROM people WHERE manager_id IS NOT NULL \
                 AND manager_id NOT IN (SELECT id FROM people)"
            )
            .await,
            0
        );
        assert_eq!(
            count(&ep, "SELECT COUNT(*) FROM people WHERE manager_id IS NULL").await,
            1
        );
        assert_eq!(
            count(&ep, "SELECT COUNT(DISTINCT email) FROM people").await,
            1200
        );
    }

    #[tokio::test]
    async fn same_seed_same_statements() {
        let ep = sqlite_endpoint(SHOP).await;
        let a = statements(&prepared(&ep, 11, 20).await);
        let b = statements(&prepared(&ep, 11, 20).await);
        let c = statements(&prepared(&ep, 12, 20).await);
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn production_and_read_only_are_refused() {
        assert!(refusal(Some(Environment::Production), SafetyMode::Standard).is_some());
        assert!(refusal(None, SafetyMode::ReadOnly).is_some());
        assert!(refusal(Some(Environment::Development), SafetyMode::ConfirmWrites).is_none());
        let db = DatabaseType::SQLite;
        let stmts = vec!["INSERT INTO t (a) VALUES (1)".to_string()];
        assert!(preflight(&db, &stmts, SafetyMode::ReadOnly).is_err());
        assert!(
            !preflight(&db, &stmts, SafetyMode::ConfirmWrites)
                .expect("not blocked")
                .is_empty()
        );
    }

    #[tokio::test]
    async fn execute_rechecks_refusals() {
        let ep = sqlite_endpoint("CREATE TABLE t (a INT);").await;
        let stmts = vec!["INSERT INTO t (a) VALUES (1)".to_string()];
        let control = Arc::new(RunControl::default());
        let res = execute(
            &ep,
            stmts.clone(),
            Some(Environment::Production),
            SafetyMode::Standard,
            true,
            control.clone(),
        )
        .await;
        assert!(matches!(res, Err(RunError::Refused(_))));
        let res = execute(&ep, stmts, None, SafetyMode::ConfirmWrites, false, control).await;
        assert!(matches!(res, Err(RunError::NeedsConfirmation(_))));
        assert_eq!(count(&ep, "SELECT COUNT(*) FROM t").await, 0);
    }

    #[test]
    fn missing_parent_rows_are_explained() {
        let tables = vec![table(
            "orders",
            vec![pk("id"), col("customer_id", "integer")],
            vec![fk("customer_id", "customers", "id")],
        )];
        let plan = build_plan(&tables, &[("orders".into(), 2)]).expect("plan");
        let err = generate(
            &DatabaseType::SQLite,
            &plan,
            &tables,
            &Samples::default(),
            &GenOptions::default(),
        )
        .unwrap_err();
        assert!(err.contains("\"customers\""), "{err}");
    }

    #[test]
    fn junction_primary_keys_stay_distinct() {
        let mut a = col("a_id", "integer");
        a.primary_key = true;
        let mut b = col("b_id", "integer");
        b.primary_key = true;
        let tables = vec![
            table("a", vec![pk("id")], vec![]),
            table("b", vec![pk("id")], vec![]),
            table(
                "ab",
                vec![a, b],
                vec![fk("a_id", "a", "id"), fk("b_id", "b", "id")],
            ),
        ];
        let plan = build_plan(
            &tables,
            &[("a".into(), 3), ("b".into(), 3), ("ab".into(), 9)],
        )
        .expect("plan");
        let opts = GenOptions {
            seed: 3,
            ..Default::default()
        };
        let generator = generate(
            &DatabaseType::SQLite,
            &plan,
            &tables,
            &Samples::default(),
            &opts,
        )
        .expect("gen");
        let ab = generator
            .tables
            .iter()
            .find(|t| t.table == "ab")
            .expect("ab");
        let keys: HashSet<String> = ab.rows.iter().map(|r| format!("{r:?}")).collect();
        assert_eq!(keys.len(), 9);
        let plan = build_plan(
            &tables,
            &[("a".into(), 2), ("b".into(), 2), ("ab".into(), 5)],
        )
        .expect("plan");
        assert!(
            generate(
                &DatabaseType::SQLite,
                &plan,
                &tables,
                &Samples::default(),
                &opts
            )
            .is_err()
        );
    }

    #[test]
    fn mssql_identity_and_postgres_sequences_wrap_inserts() {
        let tables = vec![table("t", vec![pk("id"), col("name", "text")], vec![])];
        let plan = build_plan(&tables, &[("t".into(), 2)]).expect("plan");
        for (db, first, last) in [
            (
                DatabaseType::MsSQL,
                "SET IDENTITY_INSERT [t] ON",
                "SET IDENTITY_INSERT [t] OFF",
            ),
            (
                DatabaseType::PostgreSQL,
                "INSERT INTO \"t\"",
                "SELECT setval(",
            ),
        ] {
            let generator = generate(
                &db,
                &plan,
                &tables,
                &Samples::default(),
                &GenOptions::default(),
            )
            .expect("gen");
            let s = statements(&generator);
            assert!(s[0].starts_with(first), "{db:?}: {}", s[0]);
            assert!(s.last().expect("last").starts_with(last), "{db:?}");
        }
    }
}
