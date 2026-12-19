//! Validator JSON Schema headless (subset Draft 2020-12 dan skema OpenAPI 3.0).
//!
//! Dipakai assertion `matches schema` dan contract test (Wave 6B). Pesan galat
//! tidak pernah memuat nilai instance, hanya lokasi dan aturan yang dilanggar.

use serde_json::Value;

/// Dialek skema.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dialect {
    #[default]
    Draft2020,
    /// Skema OpenAPI 3.0: `nullable`, `exclusiveMinimum`/`exclusiveMaximum` boolean.
    OpenApi30,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaError {
    /// Lokasi di instance, gaya JSONPath: `$.items[0].price`.
    pub path: String,
    /// Pesan English tanpa nilai instance, mis. "expected integer, got string".
    pub message: String,
}

/// Batas jumlah galat yang dikumpulkan.
pub const MAX_ERRORS: usize = 20;
/// Batas kedalaman rekursi skema (juga memutus siklus `$ref`).
const MAX_DEPTH: usize = 64;
const TOO_DEEP: &str = "schema nesting too deep";
/// Batas kerja bersama satu validasi (jumlah panggilan `check`). `$ref` siklis
/// di bawah `anyOf`/`oneOf`/`not` bisa bercabang eksponensial sebelum batas
/// kedalaman tercapai; anggaran ini memutusnya.
const MAX_CHECKS: usize = 200_000;
const TOO_COMPLEX: &str = "schema too complex";

/// `root` = dokumen tempat `$ref` lokal (`#/...`) di-resolve.
pub fn validate(
    schema: &Value,
    instance: &Value,
    root: &Value,
    dialect: Dialect,
) -> Vec<SchemaError> {
    run(schema, instance, root, dialect, false)
}

/// Seperti [`validate`] untuk body respons OpenAPI: properti wajib yang
/// `writeOnly` tidak dituntut ada (hanya dikirim di request).
pub fn validate_response(
    schema: &Value,
    instance: &Value,
    root: &Value,
    dialect: Dialect,
) -> Vec<SchemaError> {
    run(schema, instance, root, dialect, true)
}

/// Jumlah node instance (iteratif, tanpa rekursi).
fn node_count(v: &Value) -> usize {
    let mut n = 0;
    let mut stack = vec![v];
    while let Some(v) = stack.pop() {
        n += 1;
        match v {
            Value::Array(a) => stack.extend(a.iter()),
            Value::Object(o) => stack.extend(o.values()),
            _ => {}
        }
    }
    n
}

fn run(
    schema: &Value,
    instance: &Value,
    root: &Value,
    dialect: Dialect,
    response: bool,
) -> Vec<SchemaError> {
    // Anggaran ikut ukuran instance: respons besar yang sah (ribuan objek)
    // tidak boleh jatuh ke "schema too complex"; siklus combinator tetap
    // terputus karena anggaran tetap terbatas.
    let ctx = Ctx {
        root,
        dialect,
        budget: std::cell::Cell::new(MAX_CHECKS.max(node_count(instance).saturating_mul(8))),
        response,
    };
    let mut errors = Vec::new();
    ctx.check(schema, instance, "$", 0, &mut errors);
    if ctx.budget.get() == 0 {
        // Galat di cabang anyOf/oneOf/not tidak naik ke hasil utama.
        errors.insert(
            0,
            SchemaError {
                path: "$".into(),
                message: TOO_COMPLEX.into(),
            },
        );
    }
    // Galat "terlalu dalam" dan "terlalu rumit" cukup dilaporkan sekali.
    let (mut seen_deep, mut seen_complex) = (false, false);
    errors.retain(|e| match e.message.as_str() {
        TOO_DEEP => !std::mem::replace(&mut seen_deep, true),
        TOO_COMPLEX => !std::mem::replace(&mut seen_complex, true),
        _ => true,
    });
    errors.truncate(MAX_ERRORS);
    errors
}

/// Ringkasan satu baris untuk `AssertResult::actual`.
pub fn summarize(errors: &[SchemaError]) -> String {
    if errors.is_empty() {
        return "valid".into();
    }
    let n = errors.len();
    let shown: Vec<String> = errors
        .iter()
        .take(5)
        .map(|e| format!("{}: {}", e.path, e.message))
        .collect();
    let mut out = format!(
        "{n} schema error{}: {}",
        if n == 1 { "" } else { "s" },
        shown.join("; ")
    );
    if n > 5 {
        out.push_str(&format!("; and {} more", n - 5));
    }
    out
}

struct Ctx<'r> {
    root: &'r Value,
    dialect: Dialect,
    /// Sisa panggilan `check` yang boleh dipakai.
    budget: std::cell::Cell<usize>,
    /// Validasi body respons: `required` + `writeOnly` dilewati.
    response: bool,
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn is_type(v: &Value, t: &str) -> bool {
    match t {
        "null" => v.is_null(),
        "boolean" => v.is_boolean(),
        "object" => v.is_object(),
        "array" => v.is_array(),
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => match v {
            Value::Number(n) => {
                n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0)
            }
            _ => false,
        },
        _ => true,
    }
}

/// Kesamaan JSON dengan angka dibandingkan secara numerik.
fn json_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| json_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| json_eq(v, w)))
        }
        _ => a == b,
    }
}

fn child_key(path: &str, key: &str) -> String {
    let simple = !key.is_empty()
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if simple {
        format!("{path}.{key}")
    } else {
        format!(
            "{path}['{}']",
            key.replace('\\', "\\\\").replace('\'', "\\'")
        )
    }
}

fn plural(n: u64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn valid_format(format: &str, s: &str) -> bool {
    match format {
        "date-time" => chrono::DateTime::parse_from_rfc3339(s).is_ok(),
        "date" => chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok() && s.len() == 10,
        "email" => {
            let parts: Vec<&str> = s.split('@').collect();
            parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty()
        }
        "uuid" => {
            let groups: Vec<&str> = s.split('-').collect();
            groups.len() == 5
                && groups
                    .iter()
                    .zip([8, 4, 4, 4, 12])
                    .all(|(g, n)| g.len() == n && g.chars().all(|c| c.is_ascii_hexdigit()))
        }
        _ => true,
    }
}

impl Ctx<'_> {
    fn push(&self, errors: &mut Vec<SchemaError>, path: &str, message: impl Into<String>) {
        if errors.len() < MAX_ERRORS {
            errors.push(SchemaError {
                path: path.to_string(),
                message: message.into(),
            });
        }
    }

    /// Validasi tanpa mencampur galat ke hasil utama (untuk anyOf/oneOf/not).
    fn passes(&self, schema: &Value, instance: &Value, path: &str, depth: usize) -> bool {
        let mut sub = Vec::new();
        self.check(schema, instance, path, depth, &mut sub);
        sub.is_empty()
    }

    fn check(
        &self,
        schema: &Value,
        instance: &Value,
        path: &str,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        if errors.len() >= MAX_ERRORS {
            return;
        }
        let left = self.budget.get();
        if left == 0 {
            self.push(errors, path, TOO_COMPLEX);
            return;
        }
        self.budget.set(left - 1);
        if depth > MAX_DEPTH {
            // Siklus `$ref` juga berhenti di sini; duplikat dibuang di `validate`.
            self.push(errors, path, TOO_DEEP);
            return;
        }
        let obj = match schema {
            Value::Bool(true) => return,
            Value::Bool(false) => {
                self.push(errors, path, "no value is allowed here");
                return;
            }
            Value::Object(o) => o,
            _ => return,
        };
        if self.dialect == Dialect::OpenApi30
            && instance.is_null()
            && obj.get("nullable").and_then(Value::as_bool) == Some(true)
        {
            return;
        }
        if let Some(r) = obj.get("$ref").and_then(Value::as_str) {
            self.check_ref(r, instance, path, depth, errors);
            if self.dialect == Dialect::OpenApi30 {
                // OpenAPI 3.0: kata kunci di samping `$ref` diabaikan.
                return;
            }
        }
        self.check_type(obj, instance, path, errors);
        if let Some(allowed) = obj.get("enum").and_then(Value::as_array)
            && !allowed.iter().any(|a| json_eq(a, instance))
        {
            self.push(
                errors,
                path,
                format!("value is not one of the {} allowed values", allowed.len()),
            );
        }
        if let Some(c) = obj.get("const")
            && !json_eq(c, instance)
        {
            self.push(errors, path, "value does not equal the required constant");
        }
        match instance {
            Value::Object(map) => self.check_object(obj, map, path, depth, errors),
            Value::Array(items) => self.check_array(obj, items, path, depth, errors),
            Value::String(s) => self.check_string(obj, s, path, errors),
            Value::Number(n) => {
                if let Some(x) = n.as_f64() {
                    self.check_number(obj, x, path, errors);
                }
            }
            _ => {}
        }
        self.check_combinators(obj, instance, path, depth, errors);
    }

    fn check_ref(
        &self,
        r: &str,
        instance: &Value,
        path: &str,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        let Some(pointer) = r.strip_prefix('#') else {
            self.push(errors, path, "remote $ref is not supported");
            return;
        };
        match self.root.pointer(pointer) {
            Some(target) => self.check(target, instance, path, depth + 1, errors),
            None => self.push(errors, path, format!("cannot resolve $ref \"{r}\"")),
        }
    }

    fn check_type(
        &self,
        obj: &serde_json::Map<String, Value>,
        instance: &Value,
        path: &str,
        errors: &mut Vec<SchemaError>,
    ) {
        let types: Vec<&str> = match obj.get("type") {
            Some(Value::String(t)) => vec![t.as_str()],
            Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
            _ => return,
        };
        if types.is_empty() || types.iter().any(|t| is_type(instance, t)) {
            return;
        }
        let want = if types.len() == 1 {
            types[0].to_string()
        } else {
            format!("one of {}", types.join(", "))
        };
        self.push(
            errors,
            path,
            format!("expected {want}, got {}", type_name(instance)),
        );
    }

    /// Properti `name` di skema objek `obj` bertanda `writeOnly` (respons saja).
    fn write_only(&self, obj: &serde_json::Map<String, Value>, name: &str) -> bool {
        if !self.response {
            return false;
        }
        obj.get("properties")
            .and_then(|p| p.get(name))
            .and_then(|s| crate::openapi_spec::resolve_ref(self.root, s))
            .and_then(|s| s.get("writeOnly"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    fn check_object(
        &self,
        obj: &serde_json::Map<String, Value>,
        map: &serde_json::Map<String, Value>,
        path: &str,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        if let Some(req) = obj.get("required").and_then(Value::as_array) {
            for name in req.iter().filter_map(Value::as_str) {
                if !map.contains_key(name) && !self.write_only(obj, name) {
                    self.push(
                        errors,
                        path,
                        format!("missing required property \"{name}\""),
                    );
                }
            }
        }
        let props = obj.get("properties").and_then(Value::as_object);
        let patterns: Vec<(regex::Regex, &Value)> = obj
            .get("patternProperties")
            .and_then(Value::as_object)
            .map(|p| {
                p.iter()
                    .filter_map(|(k, s)| regex::Regex::new(k).ok().map(|r| (r, s)))
                    .collect()
            })
            .unwrap_or_default();
        let additional = obj.get("additionalProperties");
        for (key, value) in map {
            if errors.len() >= MAX_ERRORS {
                return;
            }
            let child = child_key(path, key);
            let mut known = false;
            if let Some(s) = props.and_then(|p| p.get(key)) {
                known = true;
                self.check(s, value, &child, depth + 1, errors);
            }
            for (re, s) in &patterns {
                if re.is_match(key) {
                    known = true;
                    self.check(s, value, &child, depth + 1, errors);
                }
            }
            if !known {
                match additional {
                    Some(Value::Bool(false)) => {
                        self.push(errors, &child, "additional property is not allowed")
                    }
                    Some(s @ Value::Object(_)) => self.check(s, value, &child, depth + 1, errors),
                    _ => {}
                }
            }
        }
        let n = map.len() as u64;
        if let Some(min) = obj.get("minProperties").and_then(Value::as_u64)
            && n < min
        {
            self.push(
                errors,
                path,
                format!("expected at least {}", plural(min, "property")),
            );
        }
        if let Some(max) = obj.get("maxProperties").and_then(Value::as_u64)
            && n > max
        {
            self.push(
                errors,
                path,
                format!("expected at most {}", plural(max, "property")),
            );
        }
    }

    fn check_array(
        &self,
        obj: &serde_json::Map<String, Value>,
        items: &[Value],
        path: &str,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        let n = items.len() as u64;
        if let Some(min) = obj.get("minItems").and_then(Value::as_u64)
            && n < min
        {
            self.push(
                errors,
                path,
                format!("expected at least {}", plural(min, "item")),
            );
        }
        if let Some(max) = obj.get("maxItems").and_then(Value::as_u64)
            && n > max
        {
            self.push(
                errors,
                path,
                format!("expected at most {}", plural(max, "item")),
            );
        }
        if obj.get("uniqueItems").and_then(Value::as_bool) == Some(true) {
            let dup = items
                .iter()
                .enumerate()
                .any(|(i, a)| items[i + 1..].iter().any(|b| json_eq(a, b)));
            if dup {
                self.push(errors, path, "array items are not unique");
            }
        }
        // Tuple: `prefixItems` (2020-12) atau `items` berbentuk array (gaya lama).
        let prefix: &[Value] = match (self.dialect, obj.get("prefixItems"), obj.get("items")) {
            (Dialect::Draft2020, Some(Value::Array(p)), _) => p,
            (_, _, Some(Value::Array(p))) => p,
            _ => &[],
        };
        let rest = match obj.get("items") {
            Some(s @ (Value::Object(_) | Value::Bool(_))) => Some(s),
            _ => None,
        };
        for (i, item) in items.iter().enumerate() {
            if errors.len() >= MAX_ERRORS {
                return;
            }
            let child = format!("{path}[{i}]");
            if let Some(s) = prefix.get(i) {
                self.check(s, item, &child, depth + 1, errors);
            } else if let Some(s) = rest {
                self.check(s, item, &child, depth + 1, errors);
            }
        }
    }

    fn check_string(
        &self,
        obj: &serde_json::Map<String, Value>,
        s: &str,
        path: &str,
        errors: &mut Vec<SchemaError>,
    ) {
        let len = s.chars().count() as u64;
        if let Some(min) = obj.get("minLength").and_then(Value::as_u64)
            && len < min
        {
            self.push(
                errors,
                path,
                format!("expected at least {}", plural(min, "character")),
            );
        }
        if let Some(max) = obj.get("maxLength").and_then(Value::as_u64)
            && len > max
        {
            self.push(
                errors,
                path,
                format!("expected at most {}", plural(max, "character")),
            );
        }
        if let Some(p) = obj.get("pattern").and_then(Value::as_str) {
            match regex::Regex::new(p) {
                Ok(re) if !re.is_match(s) => {
                    self.push(errors, path, "does not match the required pattern")
                }
                Ok(_) => {}
                Err(_) => self.push(errors, path, "the schema pattern is not a valid regex"),
            }
        }
        if let Some(f) = obj.get("format").and_then(Value::as_str)
            && !valid_format(f, s)
        {
            self.push(errors, path, format!("not a valid {f}"));
        }
    }

    fn check_number(
        &self,
        obj: &serde_json::Map<String, Value>,
        x: f64,
        path: &str,
        errors: &mut Vec<SchemaError>,
    ) {
        let num = |k: &str| obj.get(k).and_then(Value::as_f64);
        let flag = |k: &str| obj.get(k).and_then(Value::as_bool) == Some(true);
        let oas = self.dialect == Dialect::OpenApi30;
        if let Some(min) = num("minimum") {
            if oas && flag("exclusiveMinimum") {
                if x <= min {
                    self.push(errors, path, format!("expected a value greater than {min}"));
                }
            } else if x < min {
                self.push(errors, path, format!("expected a value of at least {min}"));
            }
        }
        if let Some(max) = num("maximum") {
            if oas && flag("exclusiveMaximum") {
                if x >= max {
                    self.push(errors, path, format!("expected a value less than {max}"));
                }
            } else if x > max {
                self.push(errors, path, format!("expected a value of at most {max}"));
            }
        }
        if let Some(min) = num("exclusiveMinimum")
            && x <= min
        {
            self.push(errors, path, format!("expected a value greater than {min}"));
        }
        if let Some(max) = num("exclusiveMaximum")
            && x >= max
        {
            self.push(errors, path, format!("expected a value less than {max}"));
        }
        if let Some(m) = num("multipleOf")
            && m > 0.0
        {
            let q = x / m;
            if (q - q.round()).abs() > 1e-9 {
                self.push(errors, path, format!("expected a multiple of {m}"));
            }
        }
    }

    fn check_combinators(
        &self,
        obj: &serde_json::Map<String, Value>,
        instance: &Value,
        path: &str,
        depth: usize,
        errors: &mut Vec<SchemaError>,
    ) {
        if let Some(all) = obj.get("allOf").and_then(Value::as_array) {
            for s in all {
                self.check(s, instance, path, depth + 1, errors);
            }
        }
        if let Some(any) = obj.get("anyOf").and_then(Value::as_array)
            && !any.is_empty()
            && !any
                .iter()
                .any(|s| self.passes(s, instance, path, depth + 1))
        {
            self.push(
                errors,
                path,
                format!("value matches none of the {} anyOf schemas", any.len()),
            );
        }
        if let Some(one) = obj.get("oneOf").and_then(Value::as_array)
            && !one.is_empty()
        {
            let hits = one
                .iter()
                .filter(|s| self.passes(s, instance, path, depth + 1))
                .count();
            if hits == 0 {
                self.push(
                    errors,
                    path,
                    format!("value matches none of the {} oneOf schemas", one.len()),
                );
            } else if hits > 1 {
                self.push(
                    errors,
                    path,
                    format!("value matches {hits} oneOf schemas, expected exactly one"),
                );
            }
        }
        if let Some(not) = obj.get("not")
            && self.passes(not, instance, path, depth + 1)
        {
            self.push(errors, path, "value must not match the 'not' schema");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyclic_refs_under_any_of_stop_quickly() {
        let schema = serde_json::json!({
            "$defs": {"a": {"anyOf": [{"$ref": "#/$defs/a"}, {"$ref": "#/$defs/a"}]}},
            "$ref": "#/$defs/a"
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let s = schema.clone();
        std::thread::spawn(move || {
            let errors = validate(&s, &serde_json::json!(1), &s, Dialect::Draft2020);
            let _ = tx.send(errors);
        });
        let errors = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("validation must finish quickly");
        assert!(
            errors.iter().any(|e| e.message == "schema too complex"),
            "{errors:?}"
        );
        assert_eq!(
            errors
                .iter()
                .filter(|e| e.message == "schema too complex")
                .count(),
            1
        );
    }
    use serde_json::json;

    fn check(schema: &Value, instance: &Value) -> Vec<SchemaError> {
        validate(schema, instance, schema, Dialect::Draft2020)
    }

    #[test]
    fn types_required_and_additional() {
        let schema = json!({"type":"object","required":["id","name"],
            "properties":{"id":{"type":"integer"},"name":{"type":"string","minLength":1}},
            "additionalProperties":false});
        assert!(check(&schema, &json!({"id":1,"name":"a"})).is_empty());
        let errs = check(&schema, &json!({"id":"1","extra":true}));
        let mut paths: Vec<&str> = errs.iter().map(|e| e.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["$", "$.extra", "$.id"], "{errs:?}");
        assert!(
            errs.iter()
                .any(|e| e.message == "expected integer, got string")
        );
        assert!(
            errs.iter()
                .any(|e| e.message.contains("missing required property \"name\""))
        );
        // Bilangan bulat berbentuk float tetap integer.
        assert!(check(&json!({"type":"integer"}), &json!(3.0)).is_empty());
    }

    #[test]
    fn refs_and_combinators() {
        let root = json!({"components":{"schemas":{"Id":{"type":"integer","minimum":1}}}});
        let schema =
            json!({"oneOf":[{"$ref":"#/components/schemas/Id"},{"type":"string","format":"uuid"}]});
        let v = |i: Value| validate(&schema, &i, &root, Dialect::Draft2020);
        assert!(v(json!(5)).is_empty());
        assert!(v(json!("0b8a8c1e-2f3d-4a5b-9c6d-7e8f9a0b1c2d")).is_empty());
        let errs = v(json!(0));
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert_eq!(errs[0].path, "$");
        assert!(!v(json!("not-a-uuid")).is_empty());
    }

    #[test]
    fn openapi30_nullable() {
        let schema = json!({"type":"string","nullable":true});
        assert!(validate(&schema, &Value::Null, &schema, Dialect::OpenApi30).is_empty());
        assert!(!validate(&schema, &Value::Null, &schema, Dialect::Draft2020).is_empty());
        let excl = json!({"minimum":1,"exclusiveMinimum":true});
        assert!(!validate(&excl, &json!(1), &excl, Dialect::OpenApi30).is_empty());
        assert!(validate(&excl, &json!(1), &excl, Dialect::Draft2020).is_empty());
    }

    #[test]
    fn messages_never_contain_values() {
        let schema = json!({"properties":{"secret":{"enum":["a","b"]}}});
        let errs = check(&schema, &json!({"secret":"hunter2-value"}));
        assert_eq!(errs.len(), 1);
        let text = summarize(&errs);
        assert!(!text.contains("hunter2-value"), "{text}");
        assert!(text.contains("$.secret"), "{text}");
    }

    #[test]
    fn limits() {
        let remote = json!({"$ref":"https://example.com/s.json"});
        let errs = check(&remote, &json!(1));
        assert_eq!(errs.len(), 1);
        assert!(errs[0].message.contains("remote"));
        let cyclic = json!({"$ref":"#"});
        let errs = check(&cyclic, &json!(1));
        assert_eq!(errs.len(), 1, "{errs:?}");
        let items = json!({"items":{"type":"string"}});
        let many = Value::Array((0..100).map(Value::from).collect());
        assert_eq!(check(&items, &many).len(), MAX_ERRORS);
    }

    #[test]
    fn large_valid_responses_fit_the_budget() {
        // 10k objek lewat `$ref` + `allOf`: lebih dari 200k pemanggilan `check`.
        let props: serde_json::Map<String, Value> = (0..20)
            .map(|i| (format!("f{i}"), json!({"type": "integer"})))
            .collect();
        let root = json!({
            "$defs": {"Row": {"allOf": [{"type": "object", "properties": props}]}},
            "type": "array",
            "items": {"$ref": "#/$defs/Row"}
        });
        let row: serde_json::Map<String, Value> =
            (0..20).map(|i| (format!("f{i}"), json!(i))).collect();
        let body = Value::Array(vec![Value::Object(row); 10_000]);
        let errors = validate(&root, &body, &root, Dialect::Draft2020);
        assert!(errors.is_empty(), "{errors:?}");
    }

    #[test]
    fn summary_counts_errors() {
        let errs = vec![
            SchemaError {
                path: "$.id".into(),
                message: "expected integer, got string".into(),
            },
            SchemaError {
                path: "$".into(),
                message: "missing required property \"name\"".into(),
            },
        ];
        assert_eq!(
            summarize(&errs),
            "2 schema errors: $.id: expected integer, got string; $: missing required property \"name\""
        );
    }
}
