//! Sumber data MongoDB untuk Multi-source Comparison: query JSON → dokumen →
//! tabel datar. Field bersarang menjadi kolom `a.b`; array dan nilai khusus
//! ditulis sebagai Extended JSON (relaxed).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use futures::TryStreamExt;
use mongodb::bson::{Bson, Document, doc};

use super::TableData;

/// Query MongoDB yang ditulis user sebagai JSON:
/// `{"collection": "orders", "filter": {...}, "projection": {...},
/// "sort": {...}, "limit": 100}` atau
/// `{"collection": "orders", "pipeline": [...]}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MongoQuery {
    pub collection: String,
    pub filter: Document,
    pub projection: Option<Document>,
    pub sort: Option<Document>,
    pub pipeline: Option<Vec<Document>>,
    pub limit: Option<u64>,
}

const QUERY_HINT: &str =
    "MongoDB query must be JSON like {\"collection\": \"orders\", \"filter\": {}}";

fn to_document(value: serde_json::Value, field: &str) -> Result<Document, String> {
    match Bson::try_from(value).map_err(|e| format!("\"{field}\": {e}"))? {
        Bson::Document(d) => Ok(d),
        _ => Err(format!("\"{field}\" must be a JSON object")),
    }
}

fn optional_document(
    map: &mut serde_json::Map<String, serde_json::Value>,
    field: &str,
) -> Result<Option<Document>, String> {
    match map.remove(field) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(v) => to_document(v, field).map(Some),
    }
}

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Teks → objek JSON tingkat atas.
fn parse_object(text: &str) -> Result<JsonMap, String> {
    use serde_json::Value;
    let value: Value =
        serde_json::from_str(text.trim()).map_err(|e| format!("{QUERY_HINT}: {e}"))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(QUERY_HINT.to_string()),
    }
}

fn take_collection(map: &mut JsonMap) -> Result<String, String> {
    match map.remove("collection") {
        Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Ok(s.trim().to_string()),
        _ => Err("MongoDB query needs a \"collection\" name".to_string()),
    }
}

/// Field `op`, bila ada.
fn take_op(map: &mut JsonMap) -> Result<Option<String>, String> {
    match map.remove("op") {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.trim().to_string())),
        Some(_) => Err("\"op\" must be a string such as \"find\"".to_string()),
    }
}

/// Field yang tersisa = salah ketik atau tidak berlaku untuk op ini.
fn reject_rest(map: &JsonMap, allowed: &str) -> Result<(), String> {
    match map.keys().next() {
        Some(field) => Err(format!("Unknown field \"{field}\"; use {allowed}")),
        None => Ok(()),
    }
}

fn take_u64(map: &mut JsonMap, field: &str) -> Result<Option<u64>, String> {
    match map.remove(field) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(n)) => Ok(n.as_u64()),
        Some(_) => Err(format!("\"{field}\" must be a number")),
    }
}

fn take_bool(map: &mut JsonMap, field: &str) -> Result<bool, String> {
    match map.remove(field) {
        None | Some(serde_json::Value::Null) => Ok(false),
        Some(serde_json::Value::Bool(b)) => Ok(b),
        Some(_) => Err(format!("\"{field}\" must be true or false")),
    }
}

fn take_pipeline(map: &mut JsonMap, field: &str) -> Result<Option<Vec<Document>>, String> {
    match map.remove(field) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Array(items)) => items
            .into_iter()
            .map(|stage| to_document(stage, field))
            .collect::<Result<_, _>>()
            .map(Some),
        Some(_) => Err(format!("\"{field}\" must be an array of stages")),
    }
}

/// Filter wajib untuk update/replace/delete: `{}` harus ditulis eksplisit.
fn required_filter(map: &mut JsonMap, op: &str) -> Result<Document, String> {
    optional_document(map, "filter")?
        .ok_or_else(|| format!("{op} needs a \"filter\"; use {{}} to match every document"))
}

/// Bagian find/aggregate dari objek (collection sudah diambil).
fn query_from_map(collection: String, map: &mut JsonMap) -> Result<MongoQuery, String> {
    let mut q = MongoQuery {
        collection,
        filter: optional_document(map, "filter")?.unwrap_or_default(),
        projection: optional_document(map, "projection")?,
        sort: optional_document(map, "sort")?,
        ..Default::default()
    };
    q.pipeline = take_pipeline(map, "pipeline")?;
    q.limit = take_u64(map, "limit")?.filter(|n| *n > 0);
    reject_rest(
        map,
        "collection, filter, projection, sort, limit or pipeline",
    )?;
    if q.pipeline.is_some() && (!q.filter.is_empty() || q.projection.is_some() || q.sort.is_some())
    {
        return Err("Use either \"pipeline\" or filter/projection/sort, not both".to_string());
    }
    Ok(q)
}

/// Baca teks query (setelah variabel diganti). Extended JSON didukung, mis.
/// `{"_id": {"$oid": "..."}}` atau `{"$date": "2026-01-01T00:00:00Z"}`.
/// Hanya baca: `"op"` boleh ada bila `find` atau `aggregate`.
pub fn parse_mongo_query(text: &str) -> Result<MongoQuery, String> {
    let mut map = parse_object(text)?;
    if let Some(op) = take_op(&mut map)?
        && op != "find"
        && op != "aggregate"
    {
        return Err("Only find and aggregate are allowed here".to_string());
    }
    let collection = take_collection(&mut map)?;
    let query = query_from_map(collection, &mut map)?;
    // Perbandingan hanya membaca: pipeline yang menulis (`$out`/`$merge`,
    // juga di dalam `$facet`/`$lookup`/`$unionWith`) ditolak.
    if pipeline_writes(query.pipeline.as_deref().unwrap_or_default()) {
        return Err("Only find and aggregate are allowed here".to_string());
    }
    Ok(query)
}

/// Bentuk `update`: dokumen operator (`$set`, …) atau pipeline update.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdateSpec {
    Document(Document),
    Pipeline(Vec<Document>),
}

/// Perintah MongoDB dari editor: superset [`MongoQuery`] dengan field
/// `"op"`. Lihat `docs/USER_GUIDE.md` "MongoDB queries".
#[derive(Clone, Debug, PartialEq)]
pub enum MongoCommand {
    Find {
        query: MongoQuery,
        skip: Option<u64>,
    },
    /// `query.pipeline` selalu `Some`.
    Aggregate { query: MongoQuery },
    Count {
        collection: String,
        filter: Document,
    },
    Distinct {
        collection: String,
        key: String,
        filter: Document,
    },
    InsertOne {
        collection: String,
        document: Document,
    },
    InsertMany {
        collection: String,
        documents: Vec<Document>,
    },
    Update {
        collection: String,
        filter: Document,
        update: UpdateSpec,
        many: bool,
        upsert: bool,
    },
    Replace {
        collection: String,
        filter: Document,
        replacement: Document,
        upsert: bool,
    },
    Delete {
        collection: String,
        filter: Document,
        many: bool,
    },
}

impl MongoCommand {
    pub fn collection(&self) -> &str {
        match self {
            MongoCommand::Find { query, .. } | MongoCommand::Aggregate { query } => {
                &query.collection
            }
            MongoCommand::Count { collection, .. }
            | MongoCommand::Distinct { collection, .. }
            | MongoCommand::InsertOne { collection, .. }
            | MongoCommand::InsertMany { collection, .. }
            | MongoCommand::Update { collection, .. }
            | MongoCommand::Replace { collection, .. }
            | MongoCommand::Delete { collection, .. } => collection,
        }
    }

    /// Menulis data: insert/update/replace/delete, atau aggregate dengan
    /// stage `$out`/`$merge`.
    pub fn is_write(&self) -> bool {
        match self {
            MongoCommand::Find { .. }
            | MongoCommand::Count { .. }
            | MongoCommand::Distinct { .. } => false,
            MongoCommand::Aggregate { query } => {
                pipeline_writes(query.pipeline.as_deref().unwrap_or_default())
            }
            _ => true,
        }
    }

    /// Update/replace/delete dengan filter `{}`: kena semua (atau sembarang) dokumen.
    pub fn has_empty_filter(&self) -> bool {
        match self {
            MongoCommand::Update { filter, .. }
            | MongoCommand::Replace { filter, .. }
            | MongoCommand::Delete { filter, .. } => filter.is_empty(),
            _ => false,
        }
    }

    pub fn op_name(&self) -> &'static str {
        match self {
            MongoCommand::Find { .. } => "find",
            MongoCommand::Aggregate { .. } => "aggregate",
            MongoCommand::Count { .. } => "count",
            MongoCommand::Distinct { .. } => "distinct",
            MongoCommand::InsertOne { .. } => "insertOne",
            MongoCommand::InsertMany { .. } => "insertMany",
            MongoCommand::Update { many: false, .. } => "updateOne",
            MongoCommand::Update { many: true, .. } => "updateMany",
            MongoCommand::Replace { .. } => "replaceOne",
            MongoCommand::Delete { many: false, .. } => "deleteOne",
            MongoCommand::Delete { many: true, .. } => "deleteMany",
        }
    }
}

/// Pipeline menulis data bila ada stage `$out`/`$merge` di level mana pun
/// (termasuk di dalam `$facet`, `$lookup` dan `$unionWith`).
pub fn pipeline_writes(pipeline: &[Document]) -> bool {
    fn doc_writes(d: &Document) -> bool {
        d.iter()
            .any(|(k, v)| k == "$out" || k == "$merge" || value_writes(v))
    }
    fn value_writes(v: &Bson) -> bool {
        match v {
            Bson::Document(d) => doc_writes(d),
            Bson::Array(items) => items.iter().any(value_writes),
            _ => false,
        }
    }
    pipeline.iter().any(doc_writes)
}

/// Sumber hasil find di grid: semua dari job yang menghasilkannya, agar
/// editor dokumen tidak mencampur kunci satu query dengan koleksi query lain.
#[derive(Clone, Debug, PartialEq)]
pub struct MongoFindSource {
    pub database: String,
    pub collection: String,
    /// Teks find yang menghasilkan grid (dijalankan ulang setelah simpan).
    pub find_text: String,
    /// `_id` tiap dokumen sebagai Extended JSON kanonik (lihat [`id_key`]).
    pub keys: Vec<String>,
}

/// Baca perintah editor (semua op). Extended JSON didukung di semua dokumen.
pub fn parse_mongo_command(text: &str) -> Result<MongoCommand, String> {
    use serde_json::Value;
    let mut map = parse_object(text)?;
    let op = take_op(&mut map)?;
    let collection = take_collection(&mut map)?;
    let op = op.unwrap_or_else(|| {
        if map.contains_key("pipeline") {
            "aggregate".to_string()
        } else {
            "find".to_string()
        }
    });
    let cmd = match op.as_str() {
        "find" => {
            let skip = take_u64(&mut map, "skip")?;
            if map.contains_key("pipeline") {
                return Err(
                    "find does not take a \"pipeline\"; use \"op\": \"aggregate\"".to_string(),
                );
            }
            MongoCommand::Find {
                query: query_from_map(collection, &mut map)?,
                skip,
            }
        }
        "aggregate" => {
            if map.contains_key("skip") {
                return Err("\"skip\" only works with find; use a $skip stage".to_string());
            }
            let query = query_from_map(collection, &mut map)?;
            if query.pipeline.is_none() {
                return Err("aggregate needs a \"pipeline\" array".to_string());
            }
            MongoCommand::Aggregate { query }
        }
        "count" => {
            let filter = optional_document(&mut map, "filter")?.unwrap_or_default();
            reject_rest(&map, "op, collection or filter")?;
            MongoCommand::Count { collection, filter }
        }
        "distinct" => {
            let key = match map.remove("key") {
                Some(Value::String(k)) if !k.trim().is_empty() => k.trim().to_string(),
                _ => return Err("distinct needs a \"key\" field name".to_string()),
            };
            let filter = optional_document(&mut map, "filter")?.unwrap_or_default();
            reject_rest(&map, "op, collection, key or filter")?;
            MongoCommand::Distinct {
                collection,
                key,
                filter,
            }
        }
        "insertOne" => {
            let document = optional_document(&mut map, "document")?
                .ok_or("insertOne needs a \"document\" object")?;
            reject_rest(&map, "op, collection or document")?;
            MongoCommand::InsertOne {
                collection,
                document,
            }
        }
        "insertMany" => {
            let documents = match map.remove("documents") {
                Some(Value::Array(items)) if !items.is_empty() => items
                    .into_iter()
                    .map(|d| to_document(d, "documents"))
                    .collect::<Result<Vec<_>, _>>()?,
                _ => {
                    return Err(
                        "insertMany needs \"documents\": a non-empty array of objects".to_string(),
                    );
                }
            };
            reject_rest(&map, "op, collection or documents")?;
            MongoCommand::InsertMany {
                collection,
                documents,
            }
        }
        "updateOne" | "updateMany" => {
            let filter = required_filter(&mut map, &op)?;
            let update = match map.remove("update") {
                Some(Value::Array(stages)) => UpdateSpec::Pipeline(
                    stages
                        .into_iter()
                        .map(|stage| to_document(stage, "update"))
                        .collect::<Result<_, _>>()?,
                ),
                Some(Value::Object(obj)) => {
                    let d = to_document(Value::Object(obj), "update")?;
                    if d.is_empty() || d.keys().any(|k| !k.starts_with('$')) {
                        return Err("update must use operators like $set".to_string());
                    }
                    UpdateSpec::Document(d)
                }
                _ => {
                    return Err(format!(
                        "{op} needs \"update\": an object with operators like $set, or a pipeline array"
                    ));
                }
            };
            let upsert = take_bool(&mut map, "upsert")?;
            reject_rest(&map, "op, collection, filter, update or upsert")?;
            MongoCommand::Update {
                collection,
                filter,
                update,
                many: op == "updateMany",
                upsert,
            }
        }
        "replaceOne" => {
            let filter = required_filter(&mut map, &op)?;
            let replacement = optional_document(&mut map, "replacement")?
                .ok_or("replaceOne needs a \"replacement\" object")?;
            if replacement.keys().any(|k| k.starts_with('$')) {
                return Err(
                    "replacement must be a whole document without operators like $set; use updateOne for operators"
                        .to_string(),
                );
            }
            let upsert = take_bool(&mut map, "upsert")?;
            reject_rest(&map, "op, collection, filter, replacement or upsert")?;
            MongoCommand::Replace {
                collection,
                filter,
                replacement,
                upsert,
            }
        }
        "deleteOne" | "deleteMany" => {
            let filter = required_filter(&mut map, &op)?;
            reject_rest(&map, "op, collection or filter")?;
            MongoCommand::Delete {
                collection,
                filter,
                many: op == "deleteMany",
            }
        }
        other => {
            return Err(format!(
                "Unknown op \"{other}\"; use find, aggregate, count, distinct, insertOne, \
                 insertMany, updateOne, updateMany, replaceOne, deleteOne or deleteMany"
            ));
        }
    };
    Ok(cmd)
}

fn format_datetime(dt: mongodb::bson::DateTime) -> String {
    let ms = dt.timestamp_millis();
    match chrono::DateTime::from_timestamp_millis(ms) {
        // Bentuk yang sama dengan timestamp SQL agar opsi toleran menyamakannya.
        Some(d) => d.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        None => ms.to_string(),
    }
}

/// Teks satu nilai BSON; `None` = null/undefined.
pub fn cell_text(value: &Bson) -> Option<String> {
    Some(match value {
        Bson::Null | Bson::Undefined => return None,
        Bson::String(s) => s.clone(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(d) => d.to_string(),
        Bson::ObjectId(oid) => oid.to_hex(),
        Bson::DateTime(dt) => format_datetime(*dt),
        Bson::Decimal128(d) => d.to_string(),
        other => other.clone().into_relaxed_extjson().to_string(),
    })
}

fn walk(prefix: &str, doc: &Document, out: &mut Vec<(String, Option<String>)>) {
    for (key, value) in doc {
        let name = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Bson::Document(inner) if !inner.is_empty() => walk(&name, inner, out),
            _ => out.push((name, cell_text(value))),
        }
    }
}

/// Ratakan dokumen menjadi tabel. Kolom urut kemunculan pertama; field yang
/// tidak ada di sebuah dokumen bernilai NULL.
pub fn flatten_documents(docs: &[Document]) -> TableData {
    let mut headers: Vec<String> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity(docs.len());
    let mut fields = Vec::new();
    for doc in docs {
        fields.clear();
        walk("", doc, &mut fields);
        let mut row: Vec<Option<String>> = vec![None; headers.len()];
        for (name, value) in fields.drain(..) {
            let idx = *positions.entry(name.clone()).or_insert_with(|| {
                headers.push(name);
                headers.len() - 1
            });
            if row.len() <= idx {
                row.resize(idx + 1, None);
            }
            row[idx] = value;
        }
        rows.push(row);
    }
    TableData::from_cells(headers, rows)
}

/// Jalankan query di `database` dan kembalikan tabelnya. `row_limit`
/// membatasi jumlah dokumen; `true` = ada dokumen yang terpotong.
pub async fn fetch(
    client: &mongodb::Client,
    database: &str,
    query: &MongoQuery,
    row_limit: Option<u64>,
    cancel: &AtomicBool,
) -> Result<(TableData, bool), String> {
    let (docs, truncated) =
        fetch_documents(client, database, query, None, row_limit, cancel).await?;
    Ok((flatten_documents(&docs), truncated))
}

/// Stage yang dikirim untuk aggregate: pipeline user plus `$limit` baris.
pub(crate) fn aggregate_pipeline(query: &MongoQuery, effective: Option<u64>) -> Vec<Document> {
    let mut stages = query.pipeline.clone().unwrap_or_default();
    // `$out`/`$merge` wajib stage terakhir: `$limit` sesudahnya ditolak server.
    if let Some(n) = effective
        && !pipeline_writes(&stages)
    {
        stages.push(doc! { "$limit": i64::try_from(n).unwrap_or(i64::MAX) });
    }
    stages
}

/// Dokumen hasil query (find dengan `skip` opsional, atau pipeline).
async fn fetch_documents(
    client: &mongodb::Client,
    database: &str,
    query: &MongoQuery,
    skip: Option<u64>,
    row_limit: Option<u64>,
    cancel: &AtomicBool,
) -> Result<(Vec<Document>, bool), String> {
    let database = database.trim();
    if database.is_empty() {
        return Err("Choose the MongoDB database".to_string());
    }
    let coll = client
        .database(database)
        .collection::<Document>(&query.collection);
    // Satu dokumen ekstra untuk tahu apakah batas memotong data.
    let cap = row_limit.map(|l| l.saturating_add(1));
    let effective = match (query.limit, cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    let as_i64 = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
    let mut cursor = match &query.pipeline {
        Some(_) => coll.aggregate(aggregate_pipeline(query, effective)).await,
        None => {
            let mut find = coll.find(query.filter.clone());
            if let Some(p) = &query.projection {
                find = find.projection(p.clone());
            }
            if let Some(s) = &query.sort {
                find = find.sort(s.clone());
            }
            if let Some(n) = skip {
                find = find.skip(n);
            }
            if let Some(n) = effective {
                find = find.limit(as_i64(n));
            }
            find.await
        }
    }
    .map_err(|e| e.to_string())?;

    let mut docs = Vec::new();
    while let Some(doc) = cursor.try_next().await.map_err(|e| e.to_string())? {
        docs.push(doc);
        if docs.len() % 1000 == 0 && cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".to_string());
        }
    }
    let truncated = match row_limit {
        Some(limit) => {
            let limit = usize::try_from(limit).unwrap_or(usize::MAX);
            let over = docs.len() > limit;
            docs.truncate(limit);
            over
        }
        None => false,
    };
    Ok((docs, truncated))
}

/// Hasil satu perintah editor. `row_keys`: `_id` tiap baris sebagai
/// Extended JSON kanonik (hanya find, dan hanya bila semua dokumen punya
/// `_id`), agar editor dokumen menarget dokumen yang tepat.
#[derive(Clone, Debug, Default)]
pub struct CommandOutput {
    pub table: TableData,
    pub row_keys: Option<Vec<String>>,
    pub truncated: bool,
    pub affected: Option<u64>,
}

/// Objek JSON tingkat atas di bawah kursor (atau yang terakhir sebelum
/// kursor), untuk Run tanpa seleksi di tab MongoDB yang berisi beberapa
/// perintah. `None` bila teks tidak berisi objek.
pub fn command_at_cursor(text: &str, cursor: usize) -> Option<&str> {
    let spans = object_spans(text);
    let cursor = cursor.min(text.len());
    spans
        .iter()
        .find(|(s, e)| cursor >= *s && cursor <= *e)
        .or_else(|| spans.iter().rev().find(|(_, e)| *e <= cursor))
        .or_else(|| spans.first())
        .map(|(s, e)| &text[*s..*e])
}

/// Pecah teks tab MongoDB menjadi perintah: satu per objek JSON tingkat
/// atas. Pemecah SQL tidak dipakai (`;` di dalam string JSON bukan batas).
/// Bila di luar objek ada teks selain spasi, `;` atau `,`, seluruh teks
/// menjadi satu perintah (yang lalu gagal dibaca, bukan dijalankan sebagian).
pub fn split_mongo_commands(text: &str) -> Vec<String> {
    let whole = text.trim();
    if whole.is_empty() {
        return Vec::new();
    }
    let spans = object_spans(text);
    let separator = |gap: &str| {
        gap.chars()
            .all(|c| c.is_whitespace() || c == ';' || c == ',')
    };
    let mut last = 0;
    let mut clean = !spans.is_empty();
    for (start, end) in &spans {
        clean &= separator(&text[last..*start]);
        last = *end;
    }
    clean &= separator(&text[last..]);
    if !clean {
        return vec![whole.to_string()];
    }
    spans
        .iter()
        .map(|(s, e)| text[*s..*e].to_string())
        .collect()
}

/// Rentang objek JSON tingkat atas; string JSON dilewati agar `{`/`}` di
/// dalamnya tidak terhitung. Objek yang belum ditutup berakhir di akhir teks.
fn object_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => {
                if depth == 0 {
                    start = i;
                }
                depth += 1;
            }
            '}' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    spans.push((start, i + 1));
                }
            }
            _ => {}
        }
    }
    if depth > 0 {
        spans.push((start, text.len()));
    }
    spans
}

/// `_id` dokumen sebagai Extended JSON kanonik.
pub fn id_key(doc: &Document) -> Option<String> {
    doc.get("_id")
        .map(|id| id.clone().into_canonical_extjson().to_string())
}

/// Sel grid untuk sebuah `_id`: kolom `_id`, atau `_id.<field>` untuk
/// `_id` berupa sub-dokumen (sama dengan [`flatten_documents`]).
pub fn id_cells(id: &Bson) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    walk("", &doc! {"_id": id.clone()}, &mut out);
    out
}

/// Kebalikan [`id_key`].
pub fn parse_id_key(key: &str) -> Result<Bson, String> {
    let value: serde_json::Value =
        serde_json::from_str(key).map_err(|e| format!("Invalid document id {key}: {e}"))?;
    Bson::try_from(value).map_err(|e| format!("Invalid document id {key}: {e}"))
}

/// Tabel satu kolom `Result` untuk hasil tulis.
fn result_lines(lines: Vec<String>, affected: u64) -> CommandOutput {
    CommandOutput {
        table: TableData::from_cells(
            vec!["Result".to_string()],
            lines.into_iter().map(|l| vec![Some(l)]).collect(),
        ),
        row_keys: None,
        truncated: false,
        affected: Some(affected),
    }
}

fn plural(n: u64) -> &'static str {
    if n == 1 { "document" } else { "documents" }
}

/// Jalankan perintah editor di `database`. Find/aggregate berhenti di
/// `max_rows` (satu dokumen ekstra menandai terpotong) dan memeriksa `cancel`
/// tiap 1000 dokumen.
pub async fn run_command(
    client: &mongodb::Client,
    database: &str,
    cmd: &MongoCommand,
    max_rows: u64,
    cancel: &AtomicBool,
) -> Result<CommandOutput, String> {
    let database = database.trim();
    if database.is_empty() {
        return Err("Choose the MongoDB database".to_string());
    }
    let coll = client
        .database(database)
        .collection::<Document>(cmd.collection());
    let err = |e: mongodb::error::Error| e.to_string();
    match cmd {
        MongoCommand::Find { query, skip } => {
            let (docs, truncated) =
                fetch_documents(client, database, query, *skip, Some(max_rows), cancel).await?;
            let row_keys = docs.iter().map(id_key).collect::<Option<Vec<_>>>();
            Ok(CommandOutput {
                table: flatten_documents(&docs),
                row_keys,
                truncated,
                affected: None,
            })
        }
        MongoCommand::Aggregate { query } if cmd.is_write() => {
            // `$out`/`$merge`: hasilnya ditulis server; kursor dihabiskan
            // tanpa `$limit` (lihat [`aggregate_pipeline`]).
            let mut cursor = coll
                .aggregate(aggregate_pipeline(query, None))
                .await
                .map_err(err)?;
            while cursor.try_next().await.map_err(err)?.is_some() {
                if cancel.load(Ordering::Relaxed) {
                    return Err("Cancelled".to_string());
                }
            }
            Ok(CommandOutput {
                table: TableData::from_cells(
                    vec!["Result".to_string()],
                    vec![vec![Some(
                        "Aggregate finished; its $out/$merge stage wrote the output".to_string(),
                    )]],
                ),
                ..Default::default()
            })
        }
        MongoCommand::Aggregate { query } => {
            // Baris aggregate bukan dokumen satu koleksi: tanpa row_keys.
            let (docs, truncated) =
                fetch_documents(client, database, query, None, Some(max_rows), cancel).await?;
            Ok(CommandOutput {
                table: flatten_documents(&docs),
                row_keys: None,
                truncated,
                affected: None,
            })
        }
        MongoCommand::Count { filter, .. } => {
            let n = coll.count_documents(filter.clone()).await.map_err(err)?;
            Ok(CommandOutput {
                table: TableData::from_cells(
                    vec!["count".to_string()],
                    vec![vec![Some(n.to_string())]],
                ),
                ..Default::default()
            })
        }
        MongoCommand::Distinct { key, filter, .. } => {
            let values = coll.distinct(key, filter.clone()).await.map_err(err)?;
            let limit = usize::try_from(max_rows).unwrap_or(usize::MAX);
            Ok(CommandOutput {
                truncated: values.len() > limit,
                table: TableData::from_cells(
                    vec!["value".to_string()],
                    values
                        .iter()
                        .take(limit)
                        .map(|v| vec![cell_text(v)])
                        .collect(),
                ),
                ..Default::default()
            })
        }
        MongoCommand::InsertOne { document, .. } => {
            let r = coll.insert_one(document).await.map_err(err)?;
            Ok(result_lines(
                vec![
                    "Inserted 1 document".to_string(),
                    format!("Inserted id: {}", r.inserted_id.into_relaxed_extjson()),
                ],
                1,
            ))
        }
        MongoCommand::InsertMany { documents, .. } => {
            let r = coll.insert_many(documents).await.map_err(err)?;
            let n = r.inserted_ids.len() as u64;
            Ok(result_lines(vec![format!("Inserted {n} {}", plural(n))], n))
        }
        MongoCommand::Update {
            filter,
            update,
            many,
            upsert,
            ..
        } => {
            let modifications: mongodb::options::UpdateModifications = match update {
                UpdateSpec::Document(d) => d.clone().into(),
                UpdateSpec::Pipeline(p) => p.clone().into(),
            };
            let action = if *many {
                coll.update_many(filter.clone(), modifications)
            } else {
                coll.update_one(filter.clone(), modifications)
            };
            let r = action.upsert(*upsert).await.map_err(err)?;
            Ok(update_lines(
                r.matched_count,
                r.modified_count,
                r.upserted_id,
            ))
        }
        MongoCommand::Replace {
            filter,
            replacement,
            upsert,
            ..
        } => {
            let r = coll
                .replace_one(filter.clone(), replacement)
                .upsert(*upsert)
                .await
                .map_err(err)?;
            Ok(update_lines(
                r.matched_count,
                r.modified_count,
                r.upserted_id,
            ))
        }
        MongoCommand::Delete { filter, many, .. } => {
            let action = if *many {
                coll.delete_many(filter.clone())
            } else {
                coll.delete_one(filter.clone())
            };
            let n = action.await.map_err(err)?.deleted_count;
            Ok(result_lines(vec![format!("Deleted {n} {}", plural(n))], n))
        }
    }
}

fn update_lines(matched: u64, modified: u64, upserted: Option<Bson>) -> CommandOutput {
    let mut lines = vec![format!(
        "Matched {matched} {}, modified {modified}",
        plural(matched)
    )];
    let mut affected = modified;
    if let Some(id) = upserted {
        lines.push(format!("Upserted id: {}", id.into_relaxed_extjson()));
        affected += 1;
    }
    result_lines(lines, affected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::bson::oid::ObjectId;

    #[test]
    fn parses_find_and_pipeline_queries() {
        let q = parse_mongo_query(
            r#"{"collection":"orders","filter":{"_id":{"$oid":"65a1b2c3d4e5f60718293a4b"}},"sort":{"x":1},"limit":5}"#,
        )
        .unwrap();
        assert_eq!(q.collection, "orders");
        assert!(matches!(q.filter.get("_id"), Some(Bson::ObjectId(_))));
        assert_eq!(q.limit, Some(5));
        assert!(q.sort.is_some());

        let p = parse_mongo_query(r#"{"collection":"o","pipeline":[{"$match":{"a":1}}]}"#).unwrap();
        assert_eq!(p.pipeline.unwrap().len(), 1);
    }

    #[test]
    fn rejects_bad_queries() {
        assert!(parse_mongo_query("db.orders.find()").is_err());
        assert!(parse_mongo_query(r#"{"filter":{}}"#).is_err());
        assert!(parse_mongo_query(r#"{"collection":"o","bogus":1}"#).is_err());
        assert!(parse_mongo_query(r#"{"collection":"o","filter":{"a":1},"pipeline":[]}"#).is_err());
        assert!(parse_mongo_query(r#"{"collection":"o","filter":[1]}"#).is_err());
    }

    #[test]
    fn flattens_nested_documents() {
        let oid = ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap();
        let docs = vec![
            doc! {
                "_id": oid,
                "total": 10.5,
                "customer": { "id": 7, "name": "Ann" },
                "tags": ["a", "b"],
                "at": mongodb::bson::DateTime::from_millis(1_767_225_600_000),
                "note": Bson::Null,
            },
            doc! { "_id": 2, "extra": true },
        ];
        let t = flatten_documents(&docs);
        assert_eq!(
            t.headers,
            vec![
                "_id",
                "total",
                "customer.id",
                "customer.name",
                "tags",
                "at",
                "note",
                "extra"
            ]
        );
        assert_eq!(t.value(0, 0), Some("65a1b2c3d4e5f60718293a4b"));
        assert_eq!(t.value(0, 1), Some("10.5"));
        assert_eq!(t.value(0, 2), Some("7"));
        assert_eq!(t.value(0, 4), Some(r#"["a","b"]"#));
        assert_eq!(t.value(0, 5), Some("2026-01-01 00:00:00.000"));
        assert_eq!(t.value(0, 6), None);
        assert_eq!(t.value(0, 7), None);
        assert_eq!(t.value(1, 0), Some("2"));
        assert_eq!(t.value(1, 1), None);
        assert_eq!(t.value(1, 7), Some("true"));
    }

    const OID: &str = "65a1b2c3d4e5f60718293a4b";

    #[test]
    fn command_at_cursor_picks_object_under_cursor() {
        let text = "{\"collection\": \"a\", \"filter\": {\"x\": \"}{\"}}\n\n{\"op\": \"count\", \"collection\": \"b\"}\n";
        let second = text.find("{\"op\"").unwrap();
        assert_eq!(
            command_at_cursor(text, 3),
            Some("{\"collection\": \"a\", \"filter\": {\"x\": \"}{\"}}")
        );
        assert_eq!(
            command_at_cursor(text, second + 5),
            Some("{\"op\": \"count\", \"collection\": \"b\"}")
        );
        // Kursor di baris kosong setelah objek kedua: objek terakhir sebelum kursor.
        assert_eq!(
            command_at_cursor(text, text.len()),
            Some("{\"op\": \"count\", \"collection\": \"b\"}")
        );
        // Di antara dua objek: yang sebelumnya.
        assert_eq!(
            command_at_cursor(text, second - 1).map(|s| &s[..3]),
            Some("{\"c")
        );
        assert_eq!(command_at_cursor("  ", 0), None);
        // Objek yang belum ditutup: sisa teks.
        assert_eq!(
            command_at_cursor("{\"collection\": ", 2),
            Some("{\"collection\": ")
        );
    }

    #[test]
    fn row_keys_round_trip_non_objectid_ids() {
        let uuid =
            mongodb::bson::Uuid::parse_str("00112233-4455-6677-8899-aabbccddeeff").expect("uuid");
        let ids = vec![
            Bson::ObjectId(ObjectId::parse_str(OID).unwrap()),
            Bson::String("abc".into()),
            Bson::Int64(5),
            Bson::Int32(7),
            Bson::Double(1.5),
            Bson::Binary(mongodb::bson::Binary::from_uuid(uuid)),
            Bson::Document(doc! {"a": 1, "b": "x"}),
            // Urutan field _id majemuk harus tetap (MongoDB membandingkan urutan).
            Bson::Document(doc! {"b": 1, "a": 2}),
        ];
        for id in ids {
            let d = doc! {"_id": id.clone(), "x": 1};
            let key = id_key(&d).expect("key");
            assert_eq!(parse_id_key(&key).unwrap(), id, "{key}");
        }
        // Int64 dan Int32 dengan angka sama tidak boleh tertukar.
        assert_ne!(id_key(&doc! {"_id": 5_i64}), id_key(&doc! {"_id": 5_i32}));
        assert_eq!(id_key(&doc! {"x": 1}), None);
        assert!(parse_id_key("not json").is_err());
        let key = id_key(&doc! {"_id": {"b": 1, "a": 2}}).unwrap();
        assert!(
            key.find("\"b\"").unwrap() < key.find("\"a\"").unwrap(),
            "{key}"
        );
    }

    #[test]
    fn find_with_skip_parses() {
        let c = parse_mongo_command(r#"{"collection":"o","filter":{"a":1},"skip":10,"limit":5}"#)
            .unwrap();
        match c {
            MongoCommand::Find { query, skip } => {
                assert_eq!(query.collection, "o");
                assert_eq!(query.limit, Some(5));
                assert_eq!(skip, Some(10));
            }
            other => panic!("{other:?}"),
        }
        assert!(
            parse_mongo_command(r#"{"collection":"o","pipeline":[],"skip":1}"#)
                .unwrap_err()
                .contains("skip")
        );
    }

    #[test]
    fn op_defaults_to_aggregate_with_pipeline() {
        let c = parse_mongo_command(r#"{"collection":"o","pipeline":[{"$match":{}}]}"#).unwrap();
        assert_eq!(c.op_name(), "aggregate");
        assert!(!c.is_write());
        let f = parse_mongo_command(r#"{"collection":"o"}"#).unwrap();
        assert_eq!(f.op_name(), "find");
        let explicit = parse_mongo_command(r#"{"op":"aggregate","collection":"o"}"#);
        assert!(explicit.unwrap_err().contains("pipeline"));
    }

    #[test]
    fn count_and_distinct_parse() {
        let c =
            parse_mongo_command(r#"{"op":"count","collection":"o","filter":{"s":"x"}}"#).unwrap();
        assert_eq!(
            c,
            MongoCommand::Count {
                collection: "o".into(),
                filter: doc! {"s": "x"}
            }
        );
        let d = parse_mongo_command(r#"{"op":"distinct","collection":"o","key":"s"}"#).unwrap();
        assert_eq!(
            d,
            MongoCommand::Distinct {
                collection: "o".into(),
                key: "s".into(),
                filter: Document::new()
            }
        );
        assert_eq!(d.collection(), "o");
        assert!(!d.is_write());
    }

    #[test]
    fn distinct_requires_key() {
        let e = parse_mongo_command(r#"{"op":"distinct","collection":"o"}"#).unwrap_err();
        assert!(e.contains("key"), "{e}");
    }

    #[test]
    fn update_requires_operators() {
        let e = parse_mongo_command(
            r#"{"op":"updateOne","collection":"o","filter":{"a":1},"update":{"a":2}}"#,
        )
        .unwrap_err();
        assert!(e.contains("update must use operators like $set"), "{e}");
        let ok = parse_mongo_command(
            r#"{"op":"updateMany","collection":"o","filter":{"a":1},"update":{"$set":{"a":2}},"upsert":true}"#,
        )
        .unwrap();
        assert_eq!(
            ok,
            MongoCommand::Update {
                collection: "o".into(),
                filter: doc! {"a": 1},
                update: UpdateSpec::Document(doc! {"$set": {"a": 2}}),
                many: true,
                upsert: true,
            }
        );
        assert_eq!(ok.op_name(), "updateMany");
        let pipe = parse_mongo_command(
            r#"{"op":"updateOne","collection":"o","filter":{},"update":[{"$set":{"a":1}}]}"#,
        )
        .unwrap();
        assert!(matches!(
            pipe,
            MongoCommand::Update {
                update: UpdateSpec::Pipeline(_),
                ..
            }
        ));
        assert!(pipe.has_empty_filter());
        assert!(pipe.is_write());
    }

    #[test]
    fn replacement_rejects_operators() {
        let e = parse_mongo_command(
            r#"{"op":"replaceOne","collection":"o","filter":{"_id":1},"replacement":{"$set":{"a":1}}}"#,
        )
        .unwrap_err();
        assert!(e.contains("replacement"), "{e}");
        let ok = parse_mongo_command(
            r#"{"op":"replaceOne","collection":"o","filter":{"_id":1},"replacement":{"a":1}}"#,
        )
        .unwrap();
        assert_eq!(ok.op_name(), "replaceOne");
        assert!(ok.is_write());
        assert!(!ok.has_empty_filter());
    }

    #[test]
    fn insert_many_requires_array() {
        let e = parse_mongo_command(r#"{"op":"insertMany","collection":"o","documents":{"a":1}}"#)
            .unwrap_err();
        assert!(e.contains("documents"), "{e}");
        let ok = parse_mongo_command(
            r#"{"op":"insertMany","collection":"o","documents":[{"a":1},{"a":2}]}"#,
        )
        .unwrap();
        assert!(matches!(&ok, MongoCommand::InsertMany { documents, .. } if documents.len() == 2));
        let one = parse_mongo_command(r#"{"op":"insertOne","collection":"o","document":{"a":1}}"#)
            .unwrap();
        assert_eq!(one.op_name(), "insertOne");
        assert!(one.is_write());
        assert!(
            parse_mongo_command(r#"{"op":"deleteMany","collection":"o"}"#)
                .unwrap_err()
                .contains("filter")
        );
        let del =
            parse_mongo_command(r#"{"op":"deleteMany","collection":"o","filter":{}}"#).unwrap();
        assert!(del.has_empty_filter());
        assert_eq!(del.op_name(), "deleteMany");
        assert!(parse_mongo_command(r#"{"op":"drop","collection":"o"}"#).is_err());
    }

    #[test]
    fn extended_json_ids_parse() {
        let text = format!(
            r#"{{"op":"deleteOne","collection":"o","filter":{{"$or":[{{"_id":{{"$oid":"{OID}"}}}},{{"_id":{{"$numberLong":"5"}}}},{{"_id":{{"$uuid":"00112233-4455-6677-8899-aabbccddeeff"}}}}]}}}}"#
        );
        let c = parse_mongo_command(&text).unwrap();
        let MongoCommand::Delete { filter, many, .. } = c else {
            panic!("not a delete")
        };
        assert!(!many);
        let ors = filter.get_array("$or").unwrap();
        let id = |i: usize| ors[i].as_document().unwrap().get("_id").unwrap().clone();
        assert!(matches!(id(0), Bson::ObjectId(_)));
        assert_eq!(id(1), Bson::Int64(5));
        assert!(matches!(id(2), Bson::Binary(_)));
    }

    #[test]
    fn parse_mongo_query_still_rejects_writes() {
        let e =
            parse_mongo_query(r#"{"op":"deleteMany","collection":"o","filter":{}}"#).unwrap_err();
        assert_eq!(e, "Only find and aggregate are allowed here");
        assert!(parse_mongo_query(r#"{"op":"find","collection":"o"}"#).is_ok());
        assert!(parse_mongo_query(r#"{"op":"aggregate","collection":"o","pipeline":[]}"#).is_ok());
    }

    #[test]
    fn aggregate_with_out_is_write_command() {
        let out =
            parse_mongo_command(r#"{"collection":"o","pipeline":[{"$match":{}},{"$out":"x"}]}"#)
                .unwrap();
        assert!(out.is_write());
        let merge =
            parse_mongo_command(r#"{"collection":"o","pipeline":[{"$merge":{"into":"x"}}]}"#)
                .unwrap();
        assert!(merge.is_write());
        assert!(!merge.has_empty_filter());
    }

    #[test]
    fn nested_out_and_merge_are_writes() {
        for text in [
            r#"{"collection":"o","pipeline":[{"$facet":{"a":[{"$out":"x"}]}}]}"#,
            r#"{"collection":"o","pipeline":[{"$lookup":{"from":"p","as":"j","pipeline":[{"$merge":{"into":"x"}}]}}]}"#,
            r#"{"collection":"o","pipeline":[{"$unionWith":{"coll":"p","pipeline":[{"$out":"x"}]}}]}"#,
        ] {
            assert!(parse_mongo_command(text).unwrap().is_write(), "{text}");
        }
        let read = parse_mongo_command(
            r#"{"collection":"o","pipeline":[{"$lookup":{"from":"p","as":"j","pipeline":[{"$match":{}}]}}]}"#,
        )
        .unwrap();
        assert!(!read.is_write());
    }

    #[test]
    fn compare_queries_reject_out_and_merge() {
        for text in [
            r#"{"collection":"o","pipeline":[{"$out":"x"}]}"#,
            r#"{"op":"aggregate","collection":"o","pipeline":[{"$merge":{"into":"x"}}]}"#,
            r#"{"collection":"o","pipeline":[{"$facet":{"a":[{"$out":"x"}]}}]}"#,
        ] {
            assert_eq!(
                parse_mongo_query(text).unwrap_err(),
                "Only find and aggregate are allowed here",
                "{text}"
            );
        }
        assert!(parse_mongo_query(r#"{"collection":"o","pipeline":[{"$match":{}}]}"#).is_ok());
    }

    #[test]
    fn write_aggregate_gets_no_row_limit() {
        let MongoCommand::Aggregate { query } =
            parse_mongo_command(r#"{"collection":"o","pipeline":[{"$match":{}},{"$out":"x"}]}"#)
                .unwrap()
        else {
            panic!("aggregate");
        };
        let stages = aggregate_pipeline(&query, Some(101));
        assert_eq!(stages.last().unwrap(), &doc! {"$out": "x"});
        assert_eq!(stages.len(), 2);
        let MongoCommand::Aggregate { query } =
            parse_mongo_command(r#"{"collection":"o","pipeline":[{"$match":{}}]}"#).unwrap()
        else {
            panic!("aggregate");
        };
        let stages = aggregate_pipeline(&query, Some(101));
        assert_eq!(stages.last().unwrap(), &doc! {"$limit": 101_i64});
    }

    #[test]
    fn replace_with_empty_filter_is_flagged() {
        let cmd = parse_mongo_command(
            r#"{"op":"replaceOne","collection":"o","filter":{},"replacement":{"a":1}}"#,
        )
        .unwrap();
        assert!(cmd.has_empty_filter());
    }

    #[test]
    fn split_mongo_commands_by_top_level_object() {
        let text = r#"{"op":"deleteMany","collection":"o","filter":{}}; {"op":"count","collection":"o","filter":{"s":"a;b"}}"#;
        let parts = split_mongo_commands(text);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].contains("deleteMany"));
        assert!(parts[1].contains("a;b"), "semicolon inside a string stays");
        assert_eq!(split_mongo_commands("  \n ").len(), 0);
        // Teks asing di antara objek: satu perintah utuh, gagal dibaca.
        let odd = r#"{"collection":"o"} db.x {"collection":"p"}"#;
        assert_eq!(split_mongo_commands(odd), vec![odd.to_string()]);
    }
}
