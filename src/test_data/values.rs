//! Generator nilai per kolom: dipilih dari tipe kolom lalu heuristik nama
//! kolom (`email`, `phone`, `first_name`, `city`, `*_at`, `price`, ...).
//! Semua acak lewat `StdRng` ber-seed sehingga seed yang sama memberi baris
//! yang sama (D3).

use chrono::{Duration, NaiveDate};
use rand::RngExt;
use rand::rngs::StdRng;

use super::ColumnSchema;
use super::words;
use crate::models::enums::DatabaseType;

/// Nilai yang sudah dibuat, dirender per dialek oleh [`super::sql::literal`].
#[derive(Clone, Debug, PartialEq)]
pub enum Lit {
    Null,
    Int(i64),
    /// Angka desimal yang sudah diformat (`12.50`).
    Num(String),
    Text(String),
    Bool(bool),
    /// `YYYY-MM-DD`.
    Date(String),
    /// `YYYY-MM-DD HH:MM:SS`.
    DateTime(String),
    /// `HH:MM:SS`.
    Time(String),
    Uuid(String),
    Json(String),
    Bytes(Vec<u8>),
}

/// Jenis generator untuk satu kolom. Bisa diganti user per kolom di dialog.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Gen {
    /// Kolom tidak ditulis: nilai default database dipakai.
    Default,
    Null,
    /// `start + nomor baris`; `start` dari MAX yang sudah ada + 1.
    Sequence,
    Integer {
        min: i64,
        max: i64,
    },
    Decimal {
        max: i64,
        scale: u32,
    },
    Bool,
    Words,
    Sentence,
    FullName,
    FirstName,
    LastName,
    Username,
    Email,
    Phone,
    City,
    Street,
    Country,
    Company,
    Url,
    Date,
    DateTime,
    Time,
    Year,
    Uuid,
    Json,
    /// Array PostgreSQL kosong (`'{}'`).
    EmptyArray,
    Bytes,
    /// Salah satu nilai ENUM/SET/enum.
    Choice(Vec<String>),
}

/// Konteks satu baris untuk [`Gen::value`].
#[derive(Clone, Copy, Debug)]
pub struct Ctx<'a> {
    pub row: usize,
    /// Awal untuk [`Gen::Sequence`].
    pub seq_start: i64,
    /// Penanda pendek per run; dipakai sufiks nilai teks unik.
    pub run_tag: &'a str,
    pub unique: bool,
    pub max_len: Option<usize>,
}

/// Golongan tipe kolom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Bool,
    Int { max: i64 },
    Decimal { precision: u32, scale: u32 },
    Float,
    Uuid,
    Date,
    DateTime,
    Time,
    Year,
    Json,
    Text,
    Bytes,
    Array,
    Other,
}

/// Golongkan tipe kolom. `db` membedakan `tinyint(1)`/`bit` sebagai boolean.
pub fn family(data_type: &str, db: &DatabaseType) -> Family {
    let t = data_type.trim().to_lowercase();
    if t.ends_with("[]") || t.starts_with("array") || t.starts_with('_') {
        return Family::Array;
    }
    let base = t.split('(').next().unwrap_or("").trim();
    let base = base
        .trim_end_matches(" unsigned")
        .trim_end_matches(" zerofill")
        .trim();
    let args: Vec<u32> = t
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(inside, _)| {
            inside
                .split(',')
                .filter_map(|p| p.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default();
    let mysql = matches!(db, DatabaseType::MySQL);
    if base == "bool"
        || base == "boolean"
        || base == "bit"
        || (mysql && t.starts_with("tinyint(1)"))
    {
        return Family::Bool;
    }
    if base.starts_with("interval") {
        return Family::Other;
    }
    if base == "year" {
        return Family::Year;
    }
    if base.contains("serial") || base.contains("int") {
        let max = if base.starts_with("tinyint") {
            if matches!(db, DatabaseType::MsSQL) {
                255
            } else {
                127
            }
        } else if base.starts_with("smallint") || base == "int2" || base == "smallserial" {
            32_767
        } else if base.starts_with("mediumint") {
            8_388_607
        } else if base.contains("big") || base == "int8" {
            i64::MAX
        } else {
            i32::MAX as i64
        };
        return Family::Int { max };
    }
    if base.starts_with("decimal")
        || base.starts_with("numeric")
        || base == "number"
        || base.contains("money")
    {
        let precision = args.first().copied().unwrap_or(12).clamp(1, 18);
        let scale = args
            .get(1)
            .copied()
            .unwrap_or(if base.contains("money") { 2 } else { 0 })
            .min(precision.saturating_sub(1));
        return Family::Decimal { precision, scale };
    }
    if base.starts_with("real")
        || base.starts_with("float")
        || base.starts_with("double")
        || base.contains("floa")
        || base.contains("doub")
    {
        return Family::Float;
    }
    if base == "uuid" || base == "uniqueidentifier" {
        return Family::Uuid;
    }
    if base == "date" {
        return Family::Date;
    }
    if base.starts_with("datetime")
        || base.starts_with("smalldatetime")
        || base.starts_with("timestamp")
    {
        return Family::DateTime;
    }
    if base.starts_with("time") {
        return Family::Time;
    }
    if base == "json" || base == "jsonb" {
        return Family::Json;
    }
    if base.contains("blob") || base == "bytea" || base.ends_with("binary") || base == "image" {
        return Family::Bytes;
    }
    if base.is_empty()
        || base.contains("char")
        || base.contains("text")
        || base.contains("clob")
        || base == "string"
        || base == "citext"
        || base == "enum"
        || base == "set"
        || base == "xml"
    {
        return Family::Text;
    }
    Family::Other
}

fn name_is(n: &str, names: &[&str]) -> bool {
    names.contains(&n)
}

/// Generator bawaan untuk satu kolom.
pub fn generator_for(col: &ColumnSchema, db: &DatabaseType) -> Gen {
    let fam = family(&col.data_type, db);
    let n = col.name.to_lowercase();
    if col.generated {
        return Gen::Default;
    }
    if col.auto {
        return match fam {
            Family::Int { .. } => Gen::Sequence,
            Family::Uuid => Gen::Uuid,
            _ => Gen::Default,
        };
    }
    if !col.enum_values.is_empty() {
        return Gen::Choice(col.enum_values.clone());
    }
    if (col.primary_key || col.unique) && matches!(fam, Family::Int { .. }) {
        return Gen::Sequence;
    }
    match fam {
        Family::Bool => Gen::Bool,
        Family::Int { max } => {
            let (min, hi) = if n == "age" {
                (18, 90)
            } else if n == "year" || n.ends_with("_year") {
                (1990, 2026)
            } else if name_is(&n, &["qty", "quantity", "count", "stock"]) || n.ends_with("_count") {
                (0, 500)
            } else if n == "rating" || n == "score" {
                (1, 5)
            } else {
                (0, 1_000_000)
            };
            Gen::Integer {
                min: min.min(max),
                max: hi.min(max),
            }
        }
        Family::Decimal { precision, scale } => {
            let room = 10_i64.saturating_pow(precision.saturating_sub(scale)) - 1;
            let money = [
                "price", "amount", "total", "cost", "salary", "balance", "fee",
            ]
            .iter()
            .any(|w| n.contains(w));
            Gen::Decimal {
                max: room.clamp(0, if money { 1_000 } else { 1_000_000 }),
                scale: scale.min(4),
            }
        }
        Family::Float => Gen::Decimal {
            max: 1_000,
            scale: 2,
        },
        Family::Uuid => Gen::Uuid,
        Family::Date => Gen::Date,
        Family::DateTime => Gen::DateTime,
        Family::Time => Gen::Time,
        Family::Year => Gen::Year,
        Family::Json => Gen::Json,
        Family::Bytes => Gen::Bytes,
        Family::Array => Gen::EmptyArray,
        Family::Text => text_generator(&n, col.max_len),
        Family::Other => {
            if col.nullable {
                Gen::Null
            } else if col.has_default {
                Gen::Default
            } else {
                Gen::Words
            }
        }
    }
}

fn text_generator(n: &str, max_len: Option<usize>) -> Gen {
    let ends = |s: &str| n.ends_with(s);
    if name_is(n, &["email", "e_mail", "mail", "email_address"]) || ends("_email") {
        Gen::Email
    } else if name_is(
        n,
        &["phone", "mobile", "tel", "telephone", "fax", "phone_number"],
    ) || ends("_phone")
    {
        Gen::Phone
    } else if name_is(n, &["first_name", "firstname", "given_name", "fname"]) {
        Gen::FirstName
    } else if name_is(
        n,
        &["last_name", "lastname", "surname", "family_name", "lname"],
    ) {
        Gen::LastName
    } else if name_is(n, &["username", "user_name", "login", "handle", "nickname"]) {
        Gen::Username
    } else if name_is(
        n,
        &[
            "name",
            "full_name",
            "fullname",
            "display_name",
            "contact_name",
            "customer_name",
            "author",
        ],
    ) {
        Gen::FullName
    } else if [
        "company",
        "organization",
        "organisation",
        "employer",
        "vendor",
        "supplier",
    ]
    .iter()
    .any(|w| n.contains(w))
    {
        Gen::Company
    } else if name_is(n, &["city", "town"]) || ends("_city") {
        Gen::City
    } else if name_is(
        n,
        &[
            "street",
            "address",
            "address1",
            "address_line1",
            "street_address",
        ],
    ) {
        Gen::Street
    } else if n == "country" || ends("_country") {
        Gen::Country
    } else if name_is(n, &["url", "website", "homepage", "link"]) || ends("_url") {
        Gen::Url
    } else if (name_is(n, &["uuid", "guid"]) || ends("_uuid") || ends("_guid"))
        && max_len.is_none_or(|m| m >= 36)
    {
        Gen::Uuid
    } else if (ends("_at") || ends("_date") || name_is(n, &["created", "updated", "date"]))
        && max_len.is_none_or(|m| m >= 19)
    {
        Gen::DateTime
    } else if name_is(
        n,
        &[
            "description",
            "comment",
            "comments",
            "notes",
            "note",
            "bio",
            "summary",
            "body",
            "content",
            "message",
        ],
    ) {
        Gen::Sentence
    } else {
        Gen::Words
    }
}

impl Gen {
    /// Label untuk dropdown override.
    pub fn label(&self) -> String {
        match self {
            Gen::Default => "Database default".into(),
            Gen::Null => "NULL".into(),
            Gen::Sequence => "Sequence (after the current maximum)".into(),
            Gen::Integer { min, max } => format!("Integer {min}..{max}"),
            Gen::Decimal { max, scale } => format!("Decimal 0..{max} ({scale} places)"),
            Gen::Bool => "True / false".into(),
            Gen::Words => "Words".into(),
            Gen::Sentence => "Sentence".into(),
            Gen::FullName => "Full name".into(),
            Gen::FirstName => "First name".into(),
            Gen::LastName => "Last name".into(),
            Gen::Username => "Username".into(),
            Gen::Email => "Email (example.com)".into(),
            Gen::Phone => "Phone (555 numbers)".into(),
            Gen::City => "City".into(),
            Gen::Street => "Street address".into(),
            Gen::Country => "Country".into(),
            Gen::Company => "Company".into(),
            Gen::Url => "URL (example.com)".into(),
            Gen::Date => "Date".into(),
            Gen::DateTime => "Date and time".into(),
            Gen::Time => "Time".into(),
            Gen::Year => "Year".into(),
            Gen::Uuid => "UUID".into(),
            Gen::Json => "JSON object".into(),
            Gen::EmptyArray => "Empty array".into(),
            Gen::Bytes => "Random bytes".into(),
            Gen::Choice(values) => format!("One of {} values", values.len()),
        }
    }

    /// Kolom tidak ikut di daftar kolom `INSERT`.
    pub fn omitted(&self) -> bool {
        matches!(self, Gen::Default)
    }

    /// Pilihan override untuk kolom: generator bawaan dulu, lalu jenis lain
    /// yang masuk akal. `NULL` hanya untuk kolom nullable, default hanya bila
    /// kolom punya default, nullable, atau auto.
    pub fn choices_for(col: &ColumnSchema, db: &DatabaseType) -> Vec<Gen> {
        let mut out = vec![generator_for(col, db)];
        let mut push = |g: Gen| {
            if !out.contains(&g) {
                out.push(g);
            }
        };
        if col.has_default || col.nullable || col.auto {
            push(Gen::Default);
        }
        if col.nullable {
            push(Gen::Null);
        }
        match family(&col.data_type, db) {
            Family::Int { max } => {
                push(Gen::Sequence);
                push(Gen::Integer {
                    min: 0,
                    max: 1_000_000.min(max),
                });
            }
            Family::Decimal { .. } | Family::Float => {}
            Family::Text | Family::Other => {
                for g in [
                    Gen::Words,
                    Gen::Sentence,
                    Gen::FullName,
                    Gen::FirstName,
                    Gen::LastName,
                    Gen::Username,
                    Gen::Email,
                    Gen::Phone,
                    Gen::City,
                    Gen::Street,
                    Gen::Country,
                    Gen::Company,
                    Gen::Url,
                    Gen::Uuid,
                    Gen::DateTime,
                ] {
                    push(g);
                }
            }
            _ => {}
        }
        out
    }

    /// Buat satu nilai.
    pub fn value(&self, rng: &mut StdRng, ctx: &Ctx) -> Lit {
        match self {
            Gen::Default | Gen::Null => Lit::Null,
            Gen::Sequence => Lit::Int(ctx.seq_start.saturating_add(ctx.row as i64)),
            Gen::Integer { min, max } => {
                let (lo, hi) = (*min.min(max), *max.max(min));
                Lit::Int(rng.random_range(lo..=hi))
            }
            Gen::Decimal { max, scale } => {
                let whole = rng.random_range(0..=(*max).max(0));
                if *scale == 0 {
                    Lit::Num(whole.to_string())
                } else {
                    let frac = rng.random_range(0..10_i64.pow(*scale));
                    Lit::Num(format!("{whole}.{frac:0width$}", width = *scale as usize))
                }
            }
            Gen::Bool => Lit::Bool(rng.random_bool(0.5)),
            Gen::Words => text(ctx, words_text(rng, 2)),
            Gen::Sentence => text(ctx, sentence(rng)),
            Gen::FullName => text(
                ctx,
                format!(
                    "{} {}",
                    pick(rng, words::FIRST_NAMES),
                    pick(rng, words::LAST_NAMES)
                ),
            ),
            Gen::FirstName => text(ctx, pick(rng, words::FIRST_NAMES).to_string()),
            Gen::LastName => text(ctx, pick(rng, words::LAST_NAMES).to_string()),
            Gen::Username => {
                let base = format!(
                    "{}{}",
                    pick(rng, words::FIRST_NAMES).to_lowercase(),
                    pick(rng, words::LAST_NAMES).to_lowercase()
                );
                if ctx.unique {
                    text(ctx, base)
                } else {
                    let n: u32 = rng.random_range(1..1000);
                    text(ctx, format!("{base}{n}"))
                }
            }
            Gen::Email => {
                let local = format!(
                    "{}.{}",
                    pick(rng, words::FIRST_NAMES).to_lowercase(),
                    pick(rng, words::LAST_NAMES).to_lowercase()
                );
                let domain = pick(rng, words::DOMAINS);
                let local = if ctx.unique {
                    format!("{local}.{}{}", ctx.run_tag, ctx.row)
                } else {
                    let n: u32 = rng.random_range(1..1000);
                    format!("{local}{n}")
                };
                // Batas panjang memotong bagian lokal, domain tetap utuh.
                let full = format!("{local}@{domain}");
                match ctx.max_len {
                    Some(max) if full.chars().count() > max => {
                        let keep = max.saturating_sub(domain.len() + 1);
                        let local: String = if ctx.unique {
                            keep_tail(&local, keep)
                        } else {
                            local.chars().take(keep).collect()
                        };
                        Lit::Text(format!("{local}@{domain}"))
                    }
                    _ => Lit::Text(full),
                }
            }
            Gen::Phone => {
                if ctx.unique {
                    fit(ctx, format!("+1-555-{:07}", ctx.row))
                } else {
                    let n: u32 = rng.random_range(100..200);
                    fit(ctx, format!("+1-555-0{n}"))
                }
            }
            Gen::City => text(ctx, pick(rng, words::CITIES).to_string()),
            Gen::Street => {
                let n: u32 = rng.random_range(1..400);
                text(ctx, format!("{n} {}", pick(rng, words::STREETS)))
            }
            Gen::Country => text(ctx, pick(rng, words::COUNTRIES).to_string()),
            Gen::Company => text(
                ctx,
                format!(
                    "{} {}",
                    pick(rng, words::COMPANY_PREFIXES),
                    pick(rng, words::COMPANY_SUFFIXES)
                ),
            ),
            Gen::Url => {
                let path = if ctx.unique {
                    format!("{}-{}{}", pick(rng, words::WORDS), ctx.run_tag, ctx.row)
                } else {
                    pick(rng, words::WORDS).to_string()
                };
                fit(
                    ctx,
                    format!("https://www.{}/{path}", pick(rng, words::DOMAINS)),
                )
            }
            Gen::Date => Lit::Date(random_date(rng).format("%Y-%m-%d").to_string()),
            Gen::DateTime => {
                let date = random_date(rng);
                let secs: i64 = rng.random_range(0..86_400);
                let at = date
                    .and_hms_opt(0, 0, 0)
                    .map(|d| d + Duration::seconds(secs));
                let s = at
                    .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
                    .unwrap_or_else(|| "2024-01-01 00:00:00".into());
                Lit::DateTime(s)
            }
            Gen::Time => {
                let secs: u32 = rng.random_range(0..86_400);
                Lit::Time(format!(
                    "{:02}:{:02}:{:02}",
                    secs / 3600,
                    secs / 60 % 60,
                    secs % 60
                ))
            }
            Gen::Year => Lit::Int(rng.random_range(1990..=2026)),
            Gen::Uuid => {
                let mut bytes = [0u8; 16];
                rng.fill(&mut bytes[..]);
                Lit::Uuid(
                    uuid::Builder::from_random_bytes(bytes)
                        .into_uuid()
                        .to_string(),
                )
            }
            Gen::Json => {
                let n: u32 = rng.random_range(1..10_000);
                Lit::Json(format!(
                    "{{\"id\": {n}, \"label\": \"{}\", \"active\": {}}}",
                    pick(rng, words::WORDS),
                    rng.random_bool(0.5)
                ))
            }
            Gen::EmptyArray => Lit::Text("{}".into()),
            Gen::Bytes => {
                let mut bytes = vec![0u8; 8];
                rng.fill(bytes.as_mut_slice());
                Lit::Bytes(bytes)
            }
            Gen::Choice(values) => {
                if values.is_empty() {
                    Lit::Null
                } else if ctx.unique {
                    Lit::Text(values[ctx.row % values.len()].clone())
                } else {
                    Lit::Text(values[rng.random_range(0..values.len())].clone())
                }
            }
        }
    }
}

fn pick<'a>(rng: &mut StdRng, list: &'a [&'a str]) -> &'a str {
    list[rng.random_range(0..list.len())]
}

fn words_text(rng: &mut StdRng, n: usize) -> String {
    (0..n)
        .map(|_| pick(rng, words::WORDS))
        .collect::<Vec<_>>()
        .join(" ")
}

fn sentence(rng: &mut StdRng) -> String {
    let n = rng.random_range(4..10);
    let mut s = words_text(rng, n);
    if let Some(first) = s.chars().next() {
        let upper = first.to_uppercase().to_string();
        s.replace_range(..first.len_utf8(), &upper);
    }
    s.push('.');
    s
}

fn random_date(rng: &mut StdRng) -> NaiveDate {
    let start = NaiveDate::from_ymd_opt(2020, 1, 1).unwrap_or_default();
    start + Duration::days(rng.random_range(0..2557))
}

/// Teks biasa: sufiks unik per run bila kolom unik, lalu dipotong ke panjang
/// maksimum (sufiks dipertahankan agar tetap unik).
fn text(ctx: &Ctx, base: String) -> Lit {
    if ctx.unique {
        let suffix = format!("-{}{}", ctx.run_tag, ctx.row);
        let full = format!("{base}{suffix}");
        match ctx.max_len {
            Some(max) if full.chars().count() > max => Lit::Text(keep_tail(&full, max)),
            _ => Lit::Text(full),
        }
    } else {
        fit(ctx, base)
    }
}

/// Potong ke panjang maksimum dari depan.
fn fit(ctx: &Ctx, s: String) -> Lit {
    match ctx.max_len {
        Some(max) if s.chars().count() > max => Lit::Text(s.chars().take(max).collect()),
        _ => Lit::Text(s),
    }
}

/// Simpan `max` karakter terakhir (bagian sufiks unik).
fn keep_tail(s: &str, max: usize) -> String {
    let n = s.chars().count();
    s.chars().skip(n.saturating_sub(max)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::col;
    use super::*;
    use rand::SeedableRng;

    fn ctx(row: usize) -> Ctx<'static> {
        Ctx {
            row,
            seq_start: 1,
            run_tag: "t1",
            unique: false,
            max_len: None,
        }
    }

    #[test]
    fn type_families_per_driver() {
        let my = DatabaseType::MySQL;
        let pg = DatabaseType::PostgreSQL;
        let ms = DatabaseType::MsSQL;
        let lite = DatabaseType::SQLite;
        assert_eq!(family("tinyint(1)", &my), Family::Bool);
        assert_eq!(family("tinyint(4)", &my), Family::Int { max: 127 });
        assert_eq!(family("bit", &ms), Family::Bool);
        assert_eq!(
            family("int unsigned", &my),
            Family::Int {
                max: i32::MAX as i64
            }
        );
        assert_eq!(family("bigint", &pg), Family::Int { max: i64::MAX });
        assert_eq!(
            family("numeric(10,2)", &pg),
            Family::Decimal {
                precision: 10,
                scale: 2
            }
        );
        assert_eq!(family("jsonb", &pg), Family::Json);
        assert_eq!(family("integer[]", &pg), Family::Array);
        assert_eq!(family("uniqueidentifier", &ms), Family::Uuid);
        assert_eq!(family("datetime2", &ms), Family::DateTime);
        assert_eq!(family("timestamp with time zone", &pg), Family::DateTime);
        assert_eq!(family("time without time zone", &pg), Family::Time);
        assert_eq!(family("character varying(40)", &pg), Family::Text);
        assert_eq!(family("nvarchar(max)", &ms), Family::Text);
        assert_eq!(family("enum('a','b')", &my), Family::Text);
        assert_eq!(family("bytea", &pg), Family::Bytes);
        assert_eq!(family("interval", &pg), Family::Other);
        // Afinitas SQLite.
        assert_eq!(family("", &lite), Family::Text);
        assert_eq!(
            family("UNSIGNED BIG INT", &lite),
            Family::Int { max: i64::MAX }
        );
        assert_eq!(family("DOUBLE PRECISION", &lite), Family::Float);
        assert_eq!(family("BLOB", &lite), Family::Bytes);
    }

    #[test]
    fn name_heuristics_pick_generators() {
        let db = DatabaseType::PostgreSQL;
        let g = |name: &str, ty: &str| generator_for(&col(name, ty), &db);
        assert_eq!(g("email", "text"), Gen::Email);
        assert_eq!(g("contact_email", "varchar(200)"), Gen::Email);
        assert_eq!(g("phone", "text"), Gen::Phone);
        assert_eq!(g("first_name", "text"), Gen::FirstName);
        assert_eq!(g("surname", "text"), Gen::LastName);
        assert_eq!(g("name", "text"), Gen::FullName);
        assert_eq!(g("city", "text"), Gen::City);
        assert_eq!(g("website", "text"), Gen::Url);
        assert_eq!(g("created_at", "text"), Gen::DateTime);
        assert_eq!(g("created_at", "timestamp"), Gen::DateTime);
        assert_eq!(g("company_name", "text"), Gen::Company);
        assert_eq!(g("product_name", "text"), Gen::Words);
        assert!(matches!(
            g("price", "numeric(10,2)"),
            Gen::Decimal {
                max: 1_000,
                scale: 2
            }
        ));
        assert_eq!(g("age", "integer"), Gen::Integer { min: 18, max: 90 });
        let status = ColumnSchema {
            enum_values: vec!["new".into(), "paid".into()],
            ..col("status", "order_status")
        };
        assert_eq!(
            generator_for(&status, &db),
            Gen::Choice(vec!["new".into(), "paid".into()])
        );
        let id = super::super::fixtures::pk("id");
        assert_eq!(generator_for(&id, &db), Gen::Sequence);
    }

    #[test]
    fn unknown_types_fall_back_safely() {
        let db = DatabaseType::PostgreSQL;
        let mut c = col("span", "interval");
        c.nullable = true;
        assert_eq!(generator_for(&c, &db), Gen::Null);
        c.nullable = false;
        c.has_default = true;
        assert_eq!(generator_for(&c, &db), Gen::Default);
    }

    #[test]
    fn same_seed_same_rows() {
        let gens = [
            Gen::FullName,
            Gen::Email,
            Gen::Decimal { max: 100, scale: 2 },
            Gen::DateTime,
            Gen::Uuid,
            Gen::Integer { min: 0, max: 50 },
        ];
        let rows = |seed: u64| {
            let mut rng = StdRng::seed_from_u64(seed);
            (0..20)
                .map(|r| {
                    gens.iter()
                        .map(|g| g.value(&mut rng, &ctx(r)))
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(rows(42), rows(42));
        assert_ne!(rows(42), rows(43));
    }

    #[test]
    fn unique_text_gets_run_suffix_within_max_len() {
        let mut rng = StdRng::seed_from_u64(1);
        let c = Ctx {
            unique: true,
            max_len: Some(12),
            ..ctx(7)
        };
        let Lit::Text(v) = Gen::Words.value(&mut rng, &c) else {
            panic!("text");
        };
        assert!(v.ends_with("-t17"), "{v}");
        assert!(v.chars().count() <= 12);
        let Lit::Text(e) = Gen::Email.value(&mut rng, &Ctx { max_len: None, ..c }) else {
            panic!("text");
        };
        assert!(e.contains(".t17@example."), "{e}");
    }

    #[test]
    fn values_have_expected_shapes() {
        let mut rng = StdRng::seed_from_u64(9);
        let c = ctx(3);
        assert_eq!(
            Gen::Sequence.value(
                &mut rng,
                &Ctx {
                    seq_start: 100,
                    ..c
                }
            ),
            Lit::Int(103)
        );
        let Lit::Date(d) = Gen::Date.value(&mut rng, &c) else {
            panic!()
        };
        assert!(NaiveDate::parse_from_str(&d, "%Y-%m-%d").is_ok());
        let Lit::DateTime(dt) = Gen::DateTime.value(&mut rng, &c) else {
            panic!()
        };
        assert!(chrono::NaiveDateTime::parse_from_str(&dt, "%Y-%m-%d %H:%M:%S").is_ok());
        let Lit::Uuid(u) = Gen::Uuid.value(&mut rng, &c) else {
            panic!()
        };
        assert!(uuid::Uuid::parse_str(&u).is_ok());
        let Lit::Json(j) = Gen::Json.value(&mut rng, &c) else {
            panic!()
        };
        assert!(serde_json::from_str::<serde_json::Value>(&j).is_ok());
        let Lit::Num(n) = Gen::Decimal { max: 9, scale: 2 }.value(&mut rng, &c) else {
            panic!()
        };
        assert_eq!(n.split('.').nth(1).map(str::len), Some(2));
        let Lit::Text(p) = Gen::Phone.value(&mut rng, &c) else {
            panic!()
        };
        assert!(p.starts_with("+1-555-"));
    }
}
