//! Pembentuk perintah editor dokumen MongoDB (headless): Extended JSON ↔
//! dokumen, perintah replace/delete/insert yang menarget `_id` persis
//! (`row_keys`), dan teks perintah yang dinilai `connection_safety::assess`.

use mongodb::bson::{Bson, Document, doc};

use super::mongo_source::{MongoCommand, UpdateSpec, id_cells, parse_id_key};

/// Bentuk Extended JSON di editor. `Canonical` mempertahankan semua tipe
/// (mis. `NumberLong` kecil); `Relaxed` lebih mudah dibaca.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EjsonMode {
    Relaxed,
    Canonical,
}

/// Dokumen sebagai Extended JSON yang rapi (indentasi 2 spasi).
pub fn document_to_ejson(doc: &Document, mode: EjsonMode) -> String {
    let value = match mode {
        EjsonMode::Relaxed => Bson::Document(doc.clone()).into_relaxed_extjson(),
        EjsonMode::Canonical => Bson::Document(doc.clone()).into_canonical_extjson(),
    };
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
}

/// Teks Extended JSON → dokumen. Error JSON menyebut baris dan kolom.
pub fn ejson_to_document(text: &str) -> Result<Document, String> {
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| {
        format!(
            "Invalid JSON at line {}, column {}: {e}",
            e.line(),
            e.column()
        )
    })?;
    match Bson::try_from(value).map_err(|e| format!("Invalid Extended JSON: {e}"))? {
        Bson::Document(d) => Ok(d),
        _ => Err("The document must be a JSON object".to_string()),
    }
}

/// Baca satu dokumen utuh berdasarkan `row_key` (bukan dari teks grid yang
/// sudah diratakan atau terpotong).
pub async fn find_by_id(
    client: &mongodb::Client,
    database: &str,
    collection: &str,
    row_key: &str,
) -> Result<Document, String> {
    let id = parse_id_key(row_key)?;
    client
        .database(database)
        .collection::<Document>(collection)
        .find_one(doc! {"_id": id})
        .await
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "The document no longer exists; run the query again".to_string())
}

/// `replaceOne` dengan filter `{_id: <row_key>}`. `_id` tidak boleh diubah.
pub fn replace_command(
    collection: &str,
    row_key: &str,
    mut edited: Document,
) -> Result<MongoCommand, String> {
    let id = parse_id_key(row_key)?;
    if let Some(new_id) = edited.get("_id") {
        if !same_id(new_id, &id) {
            return Err("Changing _id is not allowed; duplicate the document instead".to_string());
        }
        // Tipe asli dipertahankan (NumberLong tetap NumberLong).
        edited.insert("_id", id.clone());
    }
    Ok(MongoCommand::Replace {
        collection: collection.to_string(),
        filter: doc! {"_id": id},
        replacement: edited,
        upsert: false,
    })
}

/// `deleteOne` dengan filter `{_id: <row_key>}`.
pub fn delete_command(collection: &str, row_key: &str) -> Result<MongoCommand, String> {
    Ok(MongoCommand::Delete {
        collection: collection.to_string(),
        filter: doc! {"_id": parse_id_key(row_key)?},
        many: false,
    })
}

pub fn insert_command(collection: &str, doc: Document) -> MongoCommand {
    MongoCommand::InsertOne {
        collection: collection.to_string(),
        document: doc,
    }
}

/// Teks JSON perintah (Extended JSON kanonik), persis yang dinilai
/// `assess` dan yang dibaca `parse_mongo_command`.
pub fn command_text(cmd: &MongoCommand) -> String {
    use serde_json::Value;
    let ej = |d: &Document| Bson::Document(d.clone()).into_canonical_extjson();
    let list = |docs: &[Document]| Value::Array(docs.iter().map(ej).collect());
    let mut m = serde_json::Map::new();
    m.insert("op".into(), Value::String(cmd.op_name().to_string()));
    m.insert(
        "collection".into(),
        Value::String(cmd.collection().to_string()),
    );
    match cmd {
        MongoCommand::Find { query, skip } => {
            m.insert("filter".into(), ej(&query.filter));
            if let Some(p) = &query.projection {
                m.insert("projection".into(), ej(p));
            }
            if let Some(s) = &query.sort {
                m.insert("sort".into(), ej(s));
            }
            if let Some(n) = skip {
                m.insert("skip".into(), Value::from(*n));
            }
            if let Some(n) = query.limit {
                m.insert("limit".into(), Value::from(n));
            }
        }
        MongoCommand::Aggregate { query } => {
            m.insert(
                "pipeline".into(),
                list(query.pipeline.as_deref().unwrap_or_default()),
            );
            if let Some(n) = query.limit {
                m.insert("limit".into(), Value::from(n));
            }
        }
        MongoCommand::Count { filter, .. } | MongoCommand::Delete { filter, .. } => {
            m.insert("filter".into(), ej(filter));
        }
        MongoCommand::Distinct { key, filter, .. } => {
            m.insert("key".into(), Value::String(key.clone()));
            m.insert("filter".into(), ej(filter));
        }
        MongoCommand::InsertOne { document, .. } => {
            m.insert("document".into(), ej(document));
        }
        MongoCommand::InsertMany { documents, .. } => {
            m.insert("documents".into(), list(documents));
        }
        MongoCommand::Update {
            filter,
            update,
            upsert,
            ..
        } => {
            m.insert("filter".into(), ej(filter));
            let update = match update {
                UpdateSpec::Document(d) => ej(d),
                UpdateSpec::Pipeline(p) => list(p),
            };
            m.insert("update".into(), update);
            m.insert("upsert".into(), Value::Bool(*upsert));
        }
        MongoCommand::Replace {
            filter,
            replacement,
            upsert,
            ..
        } => {
            m.insert("filter".into(), ej(filter));
            m.insert("replacement".into(), ej(replacement));
            m.insert("upsert".into(), Value::Bool(*upsert));
        }
    }
    Value::Object(m).to_string()
}

/// `row_key` untuk satu baris grid, dari sel `_id` / `_id.*` baris itu
/// sendiri (grid bisa diurutkan di memori, jadi indeks baris tidak dipakai).
/// `None` bila tidak ada kolom `_id`, tidak ada kunci yang cocok, atau lebih
/// dari satu kunci cocok (mis. string "5" dan angka 5): menolak, bukan menebak.
pub fn row_key_for(row_keys: &[String], headers: &[String], row: &[String]) -> Option<String> {
    use crate::models::structs::is_null_cell;
    let id_cols: Vec<usize> = headers
        .iter()
        .enumerate()
        .filter(|(_, h)| *h == "_id" || h.starts_with("_id."))
        .map(|(i, _)| i)
        .collect();
    if id_cols.is_empty() {
        return None;
    }
    let mut found: Option<&String> = None;
    for key in row_keys {
        let Ok(id) = parse_id_key(key) else {
            continue;
        };
        let expected = id_cells(&id);
        // Setiap sel _id yang diharapkan ada di grid…
        let all_shown = expected
            .iter()
            .all(|(name, _)| headers.iter().any(|h| h == name));
        // …dan setiap kolom _id di grid berisi nilai kunci ini (NULL bila
        // kunci tidak punya field itu).
        let same = id_cols.iter().all(|&c| {
            let want = expected
                .iter()
                .find(|(name, _)| *name == headers[c])
                .and_then(|(_, v)| v.as_deref());
            match (row.get(c).map(String::as_str), want) {
                (Some(cell), Some(want)) => !is_null_cell(cell) && cell == want,
                (Some(cell), None) => is_null_cell(cell),
                (None, _) => false,
            }
        });
        if all_shown && same {
            if found.is_some() {
                return None;
            }
            found = Some(key);
        }
    }
    found.cloned()
}

/// `_id` sama secara nilai: Int32 dan Int64 dengan angka sama dianggap sama
/// (mode Relaxed menulis NumberLong kecil sebagai angka biasa).
fn same_id(a: &Bson, b: &Bson) -> bool {
    match (a, b) {
        (Bson::Int32(x), Bson::Int64(y)) | (Bson::Int64(y), Bson::Int32(x)) => i64::from(*x) == *y,
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::classify::{StatementKind, classify_mongo_command};
    use crate::data_transfer::mongo_source::{id_key, parse_mongo_command};
    use mongodb::bson::{Binary, DateTime, Decimal128, oid::ObjectId, spec::BinarySubtype};

    fn typed_doc() -> Document {
        doc! {
            "_id": ObjectId::parse_str("65a1b2c3d4e5f60718293a4b").unwrap(),
            "at": DateTime::from_millis(1_767_225_600_123),
            "big": 5_i64,
            "price": "12.50".parse::<Decimal128>().unwrap(),
            "blob": Binary { subtype: BinarySubtype::Generic, bytes: vec![1, 2, 3] },
            "n": 3,
            "nested": { "tags": ["a", "b"], "x": 1.5 },
        }
    }

    #[test]
    fn ejson_round_trip_keeps_types() {
        let d = typed_doc();
        let canonical = document_to_ejson(&d, EjsonMode::Canonical);
        assert!(
            canonical.contains("\n  \""),
            "pretty, 2 spaces: {canonical}"
        );
        assert!(canonical.contains("$numberLong"), "{canonical}");
        assert_eq!(ejson_to_document(&canonical).unwrap(), d);
        // Relaxed tetap menjaga tanggal, decimal dan binary.
        let relaxed = ejson_to_document(&document_to_ejson(&d, EjsonMode::Relaxed)).unwrap();
        assert_eq!(relaxed.get("at"), d.get("at"));
        assert_eq!(relaxed.get("price"), d.get("price"));
        assert_eq!(relaxed.get("blob"), d.get("blob"));
    }

    #[test]
    fn replace_targets_row_key() {
        let key = id_key(&doc! {"_id": "abc"}).unwrap();
        let cmd = replace_command("orders", &key, doc! {"_id": "abc", "total": 12}).unwrap();
        assert_eq!(
            cmd,
            MongoCommand::Replace {
                collection: "orders".into(),
                filter: doc! {"_id": "abc"},
                replacement: doc! {"_id": "abc", "total": 12},
                upsert: false,
            }
        );
        // Tanpa _id di teks: tetap menarget dokumen yang sama.
        let key = id_key(&doc! {"_id": 7_i64}).unwrap();
        let cmd = replace_command("orders", &key, doc! {"total": 1}).unwrap();
        assert!(
            matches!(cmd, MongoCommand::Replace { filter, .. } if filter == doc! {"_id": 7_i64})
        );
    }

    #[test]
    fn changing_id_is_refused() {
        let key = id_key(&doc! {"_id": "abc"}).unwrap();
        let e = replace_command("orders", &key, doc! {"_id": "abd", "total": 1}).unwrap_err();
        assert_eq!(
            e,
            "Changing _id is not allowed; duplicate the document instead"
        );
        // Nilai sama dengan tipe berbeda (string vs angka) tetap berubah.
        let key = id_key(&doc! {"_id": 5_i64}).unwrap();
        assert!(replace_command("orders", &key, doc! {"_id": "5"}).is_err());
    }

    #[test]
    fn delete_command_is_single() {
        let key = id_key(&doc! {"_id": 9}).unwrap();
        let cmd = delete_command("orders", &key).unwrap();
        assert_eq!(
            cmd,
            MongoCommand::Delete {
                collection: "orders".into(),
                filter: doc! {"_id": 9},
                many: false,
            }
        );
        assert!(!cmd.has_empty_filter());
        assert!(delete_command("orders", "not json").is_err());
    }

    #[test]
    fn command_text_is_classified_as_write() {
        let key = id_key(&doc! {"_id": "abc"}).unwrap();
        for cmd in [
            replace_command("orders", &key, typed_doc_without_id()).unwrap(),
            delete_command("orders", &key).unwrap(),
            insert_command("orders", typed_doc()),
        ] {
            let text = command_text(&cmd);
            assert_eq!(
                classify_mongo_command(&text),
                StatementKind::Write,
                "{text}"
            );
            assert_eq!(parse_mongo_command(&text).unwrap(), cmd, "{text}");
        }
        let find = parse_mongo_command(r#"{"collection":"o","filter":{"a":1},"skip":2}"#).unwrap();
        assert_eq!(parse_mongo_command(&command_text(&find)).unwrap(), find);
    }

    fn typed_doc_without_id() -> Document {
        let mut d = typed_doc();
        d.remove("_id");
        d
    }

    #[test]
    fn ejson_error_mentions_line() {
        let e = ejson_to_document("{\n  \"a\": 1,\n  \"b\": \n}").unwrap_err();
        assert!(e.contains("line 4"), "{e}");
        assert!(ejson_to_document("[1, 2]").unwrap_err().contains("object"));
    }

    fn keys(ids: Vec<Bson>) -> Vec<String> {
        ids.into_iter()
            .map(|id| id_key(&doc! {"_id": id}).unwrap())
            .collect()
    }

    fn cells(values: &[&str]) -> Vec<String> {
        values.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn row_key_comes_from_the_row_not_its_position() {
        let keys = keys(vec![Bson::String("b".into()), Bson::String("a".into())]);
        let headers = cells(&["_id", "n"]);
        // Grid diurutkan ulang (dan status sort global sudah di-reset): baris
        // 0 sekarang "a", padahal kunci 0 = "b".
        assert_eq!(
            row_key_for(&keys, &headers, &cells(&["a", "1"])),
            Some(keys[1].clone())
        );
        assert_eq!(
            row_key_for(&keys, &headers, &cells(&["b", "2"])),
            Some(keys[0].clone())
        );
        assert_eq!(row_key_for(&keys, &headers, &cells(&["zzz", "2"])), None);
        // Tanpa kolom _id (projection): tidak bisa dipastikan.
        assert_eq!(row_key_for(&keys, &cells(&["n"]), &cells(&["1"])), None);
    }

    #[test]
    fn ambiguous_id_text_is_refused() {
        let keys = keys(vec![Bson::Int32(5), Bson::String("5".into())]);
        assert_eq!(row_key_for(&keys, &cells(&["_id"]), &cells(&["5"])), None);
    }

    #[test]
    fn sub_document_id_matches_flattened_cells() {
        let keys = keys(vec![
            Bson::Document(doc! {"b": 1, "a": 2}),
            Bson::Document(doc! {"b": 1, "a": 3}),
            Bson::Document(doc! {"b": 1}),
        ]);
        let headers = cells(&["_id.b", "_id.a", "n"]);
        assert_eq!(
            row_key_for(&keys, &headers, &cells(&["1", "3", "x"])),
            Some(keys[1].clone())
        );
        let null = crate::models::structs::NULL_CELL;
        assert_eq!(
            row_key_for(&keys, &headers, &cells(&["1", null, "x"])),
            Some(keys[2].clone())
        );
    }

    #[test]
    fn relaxed_int32_id_is_not_a_changed_id() {
        // Relaxed menulis NumberLong kecil sebagai angka biasa → Int32.
        let key = id_key(&doc! {"_id": 5_i64}).unwrap();
        let cmd = replace_command("orders", &key, doc! {"_id": 5_i32, "n": 1}).unwrap();
        assert_eq!(
            cmd,
            MongoCommand::Replace {
                collection: "orders".into(),
                filter: doc! {"_id": 5_i64},
                replacement: doc! {"_id": 5_i64, "n": 1},
                upsert: false,
            }
        );
        assert!(replace_command("orders", &key, doc! {"_id": 6_i32}).is_err());
    }
}
