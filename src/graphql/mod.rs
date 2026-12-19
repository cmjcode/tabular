//! GraphQL tanpa UI: model body (query + variables), query introspeksi,
//! model skema, dan (di `complete`) mesin completion berbasis kursor.
//! Tidak ada I/O di sini; pengambilan skema dikerjakan job di UI.

use serde::{Deserialize, Serialize};

/// Body request GraphQL seperti yang diedit pengguna. Dikirim sebagai
/// `{"query", "variables", "operationName"}` saat send.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GraphqlBody {
    pub query: String,
    /// Teks JSON variabel; kosong berarti `{}`.
    pub variables: String,
    pub operation_name: String,
}

impl GraphqlBody {
    /// Tidak ada isi sama sekali (dipakai `skip_serializing_if`).
    pub fn is_empty(&self) -> bool {
        self.query.is_empty() && self.variables.is_empty() && self.operation_name.is_empty()
    }

    /// Body JSON siap kirim; variables kosong → {}.
    pub fn to_json_body(&self) -> Result<String, String> {
        let variables = if self.variables.trim().is_empty() {
            serde_json::Value::Object(Default::default())
        } else {
            serde_json::from_str::<serde_json::Value>(&self.variables)
                .map_err(|e| format!("GraphQL variables are not valid JSON: {e}"))?
        };
        let mut body = serde_json::Map::new();
        body.insert("query".into(), serde_json::Value::String(self.query.clone()));
        body.insert("variables".into(), variables);
        if !self.operation_name.trim().is_empty() {
            body.insert(
                "operationName".into(),
                serde_json::Value::String(self.operation_name.trim().to_string()),
            );
        }
        serde_json::to_string(&serde_json::Value::Object(body)).map_err(|e| e.to_string())
    }

    /// Bentuk lama: body_text JSON {"query",..} atau query polos.
    pub fn from_legacy_body_text(text: &str) -> GraphqlBody {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return GraphqlBody::default();
        }
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(trimmed)
            && let Some(query) = map.get("query").and_then(|q| q.as_str())
        {
            let variables = match map.get("variables") {
                None | Some(serde_json::Value::Null) => String::new(),
                // Postman/Insomnia kadang menyimpan variables sebagai string JSON.
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(v) => serde_json::to_string_pretty(v).unwrap_or_default(),
            };
            let operation_name = map
                .get("operationName")
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string();
            return GraphqlBody {
                query: query.to_string(),
                variables,
                operation_name,
            };
        }
        // Query polos (mis. hasil importer Postman lama).
        GraphqlBody {
            query: text.to_string(),
            ..Default::default()
        }
    }

    /// Body yang berlaku: `graphql` sendiri, atau migrasi dari `body_text`
    /// bila `graphql` masih kosong (request lama).
    pub fn effective(graphql: &GraphqlBody, body_text: &str) -> GraphqlBody {
        if graphql.is_empty() && !body_text.trim().is_empty() {
            GraphqlBody::from_legacy_body_text(body_text)
        } else {
            graphql.clone()
        }
    }

    /// Ganti teks di semua bagian (dipakai substitusi `{{var}}`).
    pub fn map_text(&mut self, f: impl Fn(&str) -> String) {
        self.query = f(&self.query);
        self.variables = f(&self.variables);
        self.operation_name = f(&self.operation_name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_json_body_wraps_query_and_variables() {
        let g = GraphqlBody {
            query: "{ a }".into(),
            variables: r#"{"x":1}"#.into(),
            operation_name: String::new(),
        };
        let v: serde_json::Value = serde_json::from_str(&g.to_json_body().unwrap()).unwrap();
        assert_eq!(v["query"], "{ a }");
        assert_eq!(v["variables"]["x"], 1);
        assert!(v.get("operationName").is_none());

        let empty_vars = GraphqlBody {
            query: "{ a }".into(),
            operation_name: "Op".into(),
            ..Default::default()
        };
        let v: serde_json::Value =
            serde_json::from_str(&empty_vars.to_json_body().unwrap()).unwrap();
        assert_eq!(v["variables"], serde_json::json!({}));
        assert_eq!(v["operationName"], "Op");
    }

    #[test]
    fn invalid_variables_message() {
        let g = GraphqlBody {
            query: "{ a }".into(),
            variables: "{ x: 1".into(),
            ..Default::default()
        };
        let err = g.to_json_body().unwrap_err();
        assert!(err.starts_with("GraphQL variables are not valid JSON: "), "{err}");
    }

    #[test]
    fn legacy_body_text_migrates() {
        let json = GraphqlBody::from_legacy_body_text(r#"{"query":"{ a }","variables":{"x":1}}"#);
        assert_eq!(json.query, "{ a }");
        let vars: serde_json::Value = serde_json::from_str(&json.variables).unwrap();
        assert_eq!(vars, serde_json::json!({"x": 1}));
        // Dikirim sekali bungkus, tidak dua kali.
        let sent: serde_json::Value = serde_json::from_str(&json.to_json_body().unwrap()).unwrap();
        assert_eq!(sent["query"], "{ a }");
        assert_eq!(sent["variables"]["x"], 1);

        let bare = GraphqlBody::from_legacy_body_text("{ users { id } }");
        assert_eq!(bare.query, "{ users { id } }");
        assert!(bare.variables.is_empty());
        let sent: serde_json::Value = serde_json::from_str(&bare.to_json_body().unwrap()).unwrap();
        assert_eq!(sent["query"], "{ users { id } }");

        // `effective` hanya memigrasi bila graphql kosong.
        let own = GraphqlBody {
            query: "{ b }".into(),
            ..Default::default()
        };
        assert_eq!(GraphqlBody::effective(&own, "{ a }").query, "{ b }");
        assert_eq!(
            GraphqlBody::effective(&GraphqlBody::default(), "{ a }").query,
            "{ a }"
        );
    }
}
