//! Pembentuk perintah editor dokumen MongoDB (headless): Extended JSON ↔
//! dokumen, perintah replace/delete/insert yang menarget `_id` persis
//! (`row_keys`), dan teks perintah yang dinilai `connection_safety::assess`.

use mongodb::bson::{Bson, Document, doc};

use super::mongo_source::{MongoCommand, UpdateSpec, cell_text, parse_id_key};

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
    edited: Document,
) -> Result<MongoCommand, String> {
    let id = parse_id_key(row_key)?;
    if let Some(new_id) = edited.get("_id")
        && *new_id != id
    {
        return Err("Changing _id is not allowed; duplicate the document instead".to_string());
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

/// `row_key` untuk baris grid. Grid bisa diurutkan ulang di memori, jadi
/// baris dicocokkan lewat teks kolom `_id` (bila ada) terhadap `row_keys`;
/// `row_hint` (indeks baris di hasil asli) hanya dipakai bila teks itu
/// cocok dengan lebih dari satu kunci atau kolom `_id` tidak ada dan grid
/// belum diurutkan. `None` = tidak bisa dipastikan.
pub fn row_key_for(
    row_keys: &[String],
    id_text: Option<&str>,
    row_hint: usize,
    reordered: bool,
) -> Option<String> {
    match id_text {
        Some(text) => {
            let matches: Vec<usize> = row_keys
                .iter()
                .enumerate()
                .filter(|(_, key)| {
                    parse_id_key(key)
                        .ok()
                        .and_then(|id| cell_text(&id))
                        .as_deref()
                        == Some(text)
                })
                .map(|(i, _)| i)
                .collect();
            match matches.as_slice() {
                [] => None,
                [one] => Some(row_keys[*one].clone()),
                many => {
                    (!reordered && many.contains(&row_hint)).then(|| row_keys[row_hint].clone())
                }
            }
        }
        None if reordered => None,
        None => row_keys.get(row_hint).cloned(),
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
        // Tipe berbeda (Int32 vs Int64) juga dianggap berubah.
        let key = id_key(&doc! {"_id": 5_i64}).unwrap();
        assert!(replace_command("orders", &key, doc! {"_id": 5_i32}).is_err());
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

    #[test]
    fn row_key_matches_sorted_grid() {
        let keys: Vec<String> = [
            Bson::String("b".into()),
            Bson::String("a".into()),
            Bson::Int32(5),
            Bson::String("5".into()),
        ]
        .into_iter()
        .map(|id| id_key(&doc! {"_id": id}).unwrap())
        .collect();
        // Grid diurutkan: baris pertama sekarang "a" (aslinya indeks 1).
        assert_eq!(
            row_key_for(&keys, Some("a"), 0, true),
            Some(keys[1].clone())
        );
        // "5" cocok dengan dua kunci: hint memutuskan bila belum diurutkan.
        assert_eq!(
            row_key_for(&keys, Some("5"), 3, false),
            Some(keys[3].clone())
        );
        assert_eq!(row_key_for(&keys, Some("5"), 3, true), None);
        // Tanpa kolom _id: hanya hint, dan hanya bila urutan asli.
        assert_eq!(row_key_for(&keys, None, 2, false), Some(keys[2].clone()));
        assert_eq!(row_key_for(&keys, None, 2, true), None);
        assert_eq!(row_key_for(&keys, Some("zzz"), 0, false), None);
    }
}
