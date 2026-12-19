//! GraphQL tanpa UI: model body (query + variables), query introspeksi,
//! model skema, dan (di `complete`) mesin completion berbasis kursor.
//! Tidak ada I/O di sini; pengambilan skema dikerjakan job di UI.

pub mod complete;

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
        body.insert(
            "query".into(),
            serde_json::Value::String(self.query.clone()),
        );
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
        if let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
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

// ─── Introspeksi dan model skema ────────────────────────────────────────────

/// Query introspeksi standar graphql-js (tanpa directives): types, fields
/// (termasuk deprecated), args, inputFields, enumValues, possibleTypes,
/// description, dan `ofType` sampai 8 tingkat.
pub const INTROSPECTION_QUERY: &str = "query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
  }
}
fragment FullType on __Type {
  kind
  name
  description
  fields(includeDeprecated: true) {
    name
    description
    args { ...InputValue }
    type { ...TypeRef }
    isDeprecated
  }
  inputFields { ...InputValue }
  enumValues(includeDeprecated: true) { name }
  possibleTypes { name }
}
fragment InputValue on __InputValue {
  name
  type { ...TypeRef }
  defaultValue
}
fragment TypeRef on __Type {
  kind
  name
  ofType {
    kind
    name
    ofType {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType {
                kind
                name
                ofType {
                  kind
                  name
                }
              }
            }
          }
        }
      }
    }
  }
}";

/// Referensi tipe GraphQL, mis. `[User!]!`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeRef {
    Named(String),
    NonNull(Box<TypeRef>),
    List(Box<TypeRef>),
}

impl TypeRef {
    /// Nama tipe dasar tanpa pembungkus list/non-null.
    pub fn named(&self) -> &str {
        match self {
            TypeRef::Named(n) => n,
            TypeRef::NonNull(t) | TypeRef::List(t) => t.named(),
        }
    }

    /// Bentuk tampilan SDL: `[User!]!`.
    pub fn display(&self) -> String {
        match self {
            TypeRef::Named(n) => n.clone(),
            TypeRef::NonNull(t) => format!("{}!", t.display()),
            TypeRef::List(t) => format!("[{}]", t.display()),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GqlArg {
    pub name: String,
    pub ty: TypeRef,
    pub default: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GqlField {
    pub name: String,
    pub args: Vec<GqlArg>,
    pub ty: TypeRef,
    pub description: String,
    pub deprecated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum GqlKind {
    Object,
    Interface,
    Union,
    Enum,
    InputObject,
    Scalar,
}

impl GqlKind {
    fn from_introspection(kind: &str) -> Option<GqlKind> {
        Some(match kind {
            "OBJECT" => GqlKind::Object,
            "INTERFACE" => GqlKind::Interface,
            "UNION" => GqlKind::Union,
            "ENUM" => GqlKind::Enum,
            "INPUT_OBJECT" => GqlKind::InputObject,
            "SCALAR" => GqlKind::Scalar,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct GqlType {
    pub name: String,
    pub kind: GqlKind,
    pub fields: Vec<GqlField>,
    pub input_fields: Vec<GqlArg>,
    pub enum_values: Vec<String>,
    pub possible_types: Vec<String>,
    pub description: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GqlSchema {
    pub query_type: Option<String>,
    pub mutation_type: Option<String>,
    pub subscription_type: Option<String>,
    pub types: std::collections::BTreeMap<String, GqlType>,
}

impl GqlSchema {
    pub fn field(&self, type_name: &str, field: &str) -> Option<&GqlField> {
        self.types
            .get(type_name)?
            .fields
            .iter()
            .find(|f| f.name == field)
    }

    /// Tipe milik skema, tanpa tipe meta `__*`.
    pub fn user_types(&self) -> impl Iterator<Item = &GqlType> {
        self.types.values().filter(|t| !t.name.starts_with("__"))
    }
}

/// Body JSON permintaan introspeksi: `{"query": INTROSPECTION_QUERY}`.
pub fn introspection_body() -> String {
    serde_json::json!({ "query": INTROSPECTION_QUERY }).to_string()
}

/// Batas kedalaman rantai `ofType` (sama dengan query introspeksi).
const MAX_TYPE_DEPTH: usize = 8;

fn parse_type_ref(v: &serde_json::Value, depth: usize) -> Option<TypeRef> {
    if depth > MAX_TYPE_DEPTH {
        return None;
    }
    let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    match kind {
        "NON_NULL" => Some(TypeRef::NonNull(Box::new(parse_type_ref(
            v.get("ofType")?,
            depth + 1,
        )?))),
        "LIST" => Some(TypeRef::List(Box::new(parse_type_ref(
            v.get("ofType")?,
            depth + 1,
        )?))),
        _ => v
            .get("name")
            .and_then(|n| n.as_str())
            .map(|n| TypeRef::Named(n.to_string())),
    }
}

fn str_of(v: &serde_json::Value, key: &str) -> String {
    v.get(key)
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string()
}

fn list_of<'a>(v: &'a serde_json::Value, key: &str) -> &'a [serde_json::Value] {
    v.get(key)
        .and_then(|x| x.as_array())
        .map(|a| a.as_slice())
        .unwrap_or(&[])
}

fn parse_args(list: &[serde_json::Value]) -> Vec<GqlArg> {
    list.iter()
        .filter_map(|a| {
            Some(GqlArg {
                name: a.get("name")?.as_str()?.to_string(),
                ty: parse_type_ref(a.get("type")?, 0)?,
                default: a
                    .get("defaultValue")
                    .and_then(|d| d.as_str())
                    .map(|d| d.to_string()),
            })
        })
        .collect()
}

fn root_name(schema: &serde_json::Value, key: &str) -> Option<String> {
    schema
        .get(key)
        .and_then(|t| t.get("name"))
        .and_then(|n| n.as_str())
        .map(|n| n.to_string())
}

/// Baca respons introspeksi (`data.__schema`) menjadi `GqlSchema`.
pub fn parse_introspection(body: &str) -> Result<GqlSchema, String> {
    let root: serde_json::Value = serde_json::from_str(body)
        .map_err(|_| "Schema not available: the server did not return JSON".to_string())?;
    let schema = root.get("data").and_then(|d| d.get("__schema"));
    let Some(schema) = schema.filter(|s| s.is_object()) else {
        let message = root
            .get("errors")
            .and_then(|e| e.as_array())
            .and_then(|e| e.first())
            .and_then(|e| e.get("message"))
            .and_then(|m| m.as_str())
            .unwrap_or("the response has no data.__schema");
        return Err(format!("Schema not available: {message}"));
    };
    let mut out = GqlSchema {
        query_type: root_name(schema, "queryType"),
        mutation_type: root_name(schema, "mutationType"),
        subscription_type: root_name(schema, "subscriptionType"),
        types: Default::default(),
    };
    for t in list_of(schema, "types") {
        let name = str_of(t, "name");
        let Some(kind) = t
            .get("kind")
            .and_then(|k| k.as_str())
            .and_then(GqlKind::from_introspection)
        else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let fields = list_of(t, "fields")
            .iter()
            .filter_map(|f| {
                Some(GqlField {
                    name: f.get("name")?.as_str()?.to_string(),
                    args: parse_args(list_of(f, "args")),
                    ty: parse_type_ref(f.get("type")?, 0)?,
                    description: str_of(f, "description"),
                    deprecated: f
                        .get("isDeprecated")
                        .and_then(|d| d.as_bool())
                        .unwrap_or(false),
                })
            })
            .collect();
        let gql = GqlType {
            name: name.clone(),
            kind,
            fields,
            input_fields: parse_args(list_of(t, "inputFields")),
            enum_values: list_of(t, "enumValues")
                .iter()
                .map(|e| str_of(e, "name"))
                .filter(|n| !n.is_empty())
                .collect(),
            possible_types: list_of(t, "possibleTypes")
                .iter()
                .map(|e| str_of(e, "name"))
                .filter(|n| !n.is_empty())
                .collect(),
            description: str_of(t, "description"),
        };
        out.types.insert(name, gql);
    }
    Ok(out)
}

// ─── State editor per tab ───────────────────────────────────────────────────

/// Hasil pengambilan skema dari thread latar, beserta token OAuth 2.0 baru
/// bila kirimnya me-refresh token (harus disimpan, refresh token bisa berotasi).
pub type SchemaFetched = (
    Result<GqlSchema, String>,
    Option<crate::http_auth::OAuthUpdate>,
);

/// Penerima [`SchemaFetched`] dari thread latar.
pub type SchemaReceiver =
    std::sync::Arc<std::sync::Mutex<std::sync::mpsc::Receiver<SchemaFetched>>>;

/// State editor GraphQL satu tab. Hanya di memori: skema tidak pernah
/// ditulis ke disk, ke sync, atau dikirim ke AI.
#[derive(Clone, Debug, Default)]
pub struct GraphqlUiState {
    pub schema: Option<std::sync::Arc<GqlSchema>>,
    /// URL tab saat pengambilan dimulai; hasil untuk URL lain dibuang.
    pub schema_url: String,
    pub schema_error: Option<String>,
    pub fetching: Option<SchemaReceiver>,
    /// Tombol/perintah "Fetch Schema" diklik; dimulai oleh tick tab.
    pub fetch_requested: bool,
    pub explorer_open: bool,
    pub explorer_filter: String,
    pub popup: Option<CompletionPopup>,
    /// Porsi tinggi editor Variables (0 = bawaan 0.3).
    pub variables_ratio: f32,
    /// Body lama di `body_text` sudah dimigrasi untuk tab ini.
    pub migrated: bool,
    /// Pointer berada di atas popup pada frame terakhir (klik item tidak
    /// dianggap kehilangan fokus).
    pub popup_hovered: bool,
}

/// Popup completion yang sedang terbuka di editor query.
#[derive(Clone, Debug, PartialEq)]
pub struct CompletionPopup {
    pub items: Vec<complete::CompletionItem>,
    /// Rentang byte awalan yang diganti.
    pub replace: std::ops::Range<usize>,
    pub selected: usize,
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
        assert!(
            err.starts_with("GraphQL variables are not valid JSON: "),
            "{err}"
        );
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

    /// Fixture introspeksi kecil: Query, Mutation, User, Post, Node, Role.
    pub(crate) fn fixture_json() -> String {
        let named = |kind: &str, name: &str| serde_json::json!({"kind": kind, "name": name, "ofType": null});
        let non_null = |inner: serde_json::Value| serde_json::json!({"kind": "NON_NULL", "name": null, "ofType": inner});
        let list = |inner: serde_json::Value| serde_json::json!({"kind": "LIST", "name": null, "ofType": inner});
        let field = |name: &str, ty: serde_json::Value, args: serde_json::Value| serde_json::json!({"name": name, "description": null, "args": args, "type": ty, "isDeprecated": false});
        let arg = |name: &str, ty: serde_json::Value| serde_json::json!({"name": name, "type": ty, "defaultValue": null});
        serde_json::json!({"data": {"__schema": {
            "queryType": {"name": "Query"},
            "mutationType": {"name": "Mutation"},
            "subscriptionType": null,
            "types": [
                {"kind": "OBJECT", "name": "Query", "description": null, "fields": [
                    field("user", named("OBJECT", "User"), serde_json::json!([arg("id", non_null(named("SCALAR", "ID")))])),
                    field("users", non_null(list(non_null(named("OBJECT", "User")))), serde_json::json!([])),
                    field("node", named("INTERFACE", "Node"), serde_json::json!([arg("id", non_null(named("SCALAR", "ID")))]))
                ], "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "OBJECT", "name": "Mutation", "description": null, "fields": [
                    field("createUser", named("OBJECT", "User"), serde_json::json!([arg("name", non_null(named("SCALAR", "String")))]))
                ], "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "OBJECT", "name": "User", "description": "A user", "fields": [
                    field("id", non_null(named("SCALAR", "ID")), serde_json::json!([])),
                    field("name", named("SCALAR", "String"), serde_json::json!([])),
                    field("role", named("ENUM", "Role"), serde_json::json!([])),
                    field("posts", non_null(list(non_null(named("OBJECT", "Post")))), serde_json::json!([arg("first", named("SCALAR", "Int"))])),
                    {"name": "legacyName", "description": null, "args": [], "type": named("SCALAR", "String"), "isDeprecated": true}
                ], "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "OBJECT", "name": "Post", "description": null, "fields": [
                    field("id", non_null(named("SCALAR", "ID")), serde_json::json!([])),
                    field("title", named("SCALAR", "String"), serde_json::json!([]))
                ], "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "INTERFACE", "name": "Node", "description": null, "fields": [
                    field("id", non_null(named("SCALAR", "ID")), serde_json::json!([]))
                ], "inputFields": null, "enumValues": null, "possibleTypes": [{"name": "User"}, {"name": "Post"}]},
                {"kind": "ENUM", "name": "Role", "description": null, "fields": null, "inputFields": null,
                 "enumValues": [{"name": "ADMIN"}, {"name": "MEMBER"}], "possibleTypes": null},
                {"kind": "SCALAR", "name": "ID", "description": null, "fields": null, "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "SCALAR", "name": "String", "description": null, "fields": null, "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "SCALAR", "name": "Int", "description": null, "fields": null, "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "OBJECT", "name": "__Type", "description": null, "fields": [], "inputFields": null, "enumValues": null, "possibleTypes": null},
                {"kind": "MYSTERY", "name": "Weird", "description": null, "fields": null, "inputFields": null, "enumValues": null, "possibleTypes": null}
            ]
        }}})
        .to_string()
    }

    pub(crate) fn fixture() -> GqlSchema {
        parse_introspection(&fixture_json()).unwrap()
    }

    #[test]
    fn parses_types_fields_args() {
        let s = fixture();
        assert_eq!(s.query_type.as_deref(), Some("Query"));
        assert_eq!(s.mutation_type.as_deref(), Some("Mutation"));
        assert_eq!(s.subscription_type, None);
        let user = s.field("Query", "user").unwrap();
        assert_eq!(user.ty.display(), "User");
        assert_eq!(user.args[0].name, "id");
        assert_eq!(user.args[0].ty.display(), "ID!");
        let posts = s.field("User", "posts").unwrap();
        assert_eq!(posts.ty.display(), "[Post!]!");
        assert_eq!(posts.ty.named(), "Post");
        assert!(s.field("User", "legacyName").unwrap().deprecated);
        assert_eq!(s.types["Role"].enum_values, vec!["ADMIN", "MEMBER"]);
        assert_eq!(s.types["Node"].possible_types, vec!["User", "Post"]);
        // Kind tak dikenal dilewati.
        assert!(!s.types.contains_key("Weird"));
        assert!(introspection_body().contains("__schema"));
    }

    #[test]
    fn introspection_errors_are_reported() {
        let err = parse_introspection(r#"{"errors":[{"message":"introspection disabled"}]}"#)
            .unwrap_err();
        assert_eq!(err, "Schema not available: introspection disabled");
        let err = parse_introspection("<html>400 Bad Request</html>").unwrap_err();
        assert_eq!(err, "Schema not available: the server did not return JSON");
    }

    #[test]
    fn user_types_hide_meta_types() {
        let s = fixture();
        assert!(s.types.contains_key("__Type"));
        assert!(s.user_types().all(|t| !t.name.starts_with("__")));
        assert!(s.user_types().any(|t| t.name == "User"));
    }
}
