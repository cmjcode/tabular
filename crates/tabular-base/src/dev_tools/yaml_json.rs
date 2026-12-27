//! Konversi JSON ↔ YAML yang mempertahankan tipe (angka, boolean, null,
//! string) lewat `serde_norway`.
//!
//! YAML → JSON memakai visitor sendiri yang menghitung node: alias YAML
//! (`*a`) diuraikan ulang oleh parser setiap kali dipakai, jadi dokumen kecil
//! bisa meledak menjadi miliaran node. Penguraian berhenti di
//! [`MAX_YAML_NODES`]. Angka tak hingga / NaN ditolak karena JSON tidak
//! punya nilainya; bilangan bulat di atas `u64` dibaca sebagai pecahan dan
//! kehilangan presisi.

use std::cell::Cell;
use std::fmt;

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};

use super::{ToolError, check_size};

/// Batas node (skalar, list, map, kunci) hasil penguraian YAML, termasuk alias.
pub const MAX_YAML_NODES: usize = 1_000_000;

/// Penanda galat internal untuk anggaran node yang habis.
const BUDGET_EXCEEDED: &str = "__tabular_yaml_node_budget__";
/// Penanda galat internal untuk angka tak hingga / NaN.
const NON_FINITE: &str = "__tabular_yaml_non_finite__";

pub fn json_to_yaml(input: &str) -> Result<String, ToolError> {
    check_size(input)?;
    let value: serde_json::Value = serde_json::from_str(input)
        .map_err(|e| ToolError::Invalid(format!("Invalid JSON: {e}")))?;
    serde_norway::to_string(&value)
        .map_err(|e| ToolError::Invalid(format!("Cannot write YAML: {e}")))
}

pub fn yaml_to_json(input: &str, pretty: bool) -> Result<String, ToolError> {
    check_size(input)?;
    let budget = Cell::new(MAX_YAML_NODES);
    let value = Counted { budget: &budget }
        .deserialize(serde_norway::Deserializer::from_str(input))
        .map_err(|e| {
            let msg = e.to_string();
            if msg.contains(BUDGET_EXCEEDED) {
                ToolError::OutputTooLarge(format!(
                    "more than {MAX_YAML_NODES} values after expanding aliases"
                ))
            } else if msg.contains(NON_FINITE) {
                ToolError::Invalid("YAML has .inf or .nan; JSON has no such number".into())
            } else {
                ToolError::Invalid(format!("Invalid YAML: {msg}"))
            }
        })?;
    let out = if pretty {
        serde_json::to_string_pretty(&value)
    } else {
        serde_json::to_string(&value)
    };
    out.map_err(|e| ToolError::Invalid(format!("Cannot write JSON: {e}")))
}

/// Seed yang membangun `serde_json::Value` sambil mengurangi anggaran node.
#[derive(Clone, Copy)]
struct Counted<'b> {
    budget: &'b Cell<usize>,
}

impl Counted<'_> {
    fn take<E: de::Error>(&self) -> Result<(), E> {
        match self.budget.get().checked_sub(1) {
            Some(left) => {
                self.budget.set(left);
                Ok(())
            }
            None => Err(E::custom(BUDGET_EXCEEDED)),
        }
    }
}

impl<'de> DeserializeSeed<'de> for Counted<'_> {
    type Value = serde_json::Value;

    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Counted<'_> {
    type Value = serde_json::Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any YAML value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<Self::Value, E> {
        self.take()?;
        Ok(v.into())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
        self.take()?;
        Ok(v.into())
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
        self.take()?;
        Ok(v.into())
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
        self.take()?;
        serde_json::Number::from_f64(v)
            .map(serde_json::Value::Number)
            .ok_or_else(|| E::custom(NON_FINITE))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
        self.take()?;
        Ok(v.into())
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
        self.take()?;
        Ok(v.into())
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        self.take()?;
        Ok(serde_json::Value::Null)
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        self.visit_unit()
    }

    fn visit_some<D: de::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        self.deserialize(d)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        self.take()?;
        let mut out = Vec::new();
        while let Some(v) = seq.next_element_seed(self)? {
            out.push(v);
        }
        Ok(serde_json::Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        self.take()?;
        let mut out = serde_json::Map::new();
        while let Some(key) = map.next_key_seed(self)? {
            // Kunci JSON selalu string; kunci skalar YAML (angka, bool) ditulis apa adanya.
            let key = match key {
                serde_json::Value::String(s) => s,
                serde_json::Value::Array(_) | serde_json::Value::Object(_) => {
                    return Err(de::Error::custom(
                        "JSON keys must be text; this YAML uses a list or map as a key",
                    ));
                }
                other => other.to_string(),
            };
            let value = map.next_value_seed(self)?;
            out.insert(key, value);
        }
        Ok(serde_json::Value::Object(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_yaml_round_trip_keeps_types() {
        let src = r#"{"a":1,"b":"1","c":true,"d":null,"e":[1.5]}"#;
        let yaml = json_to_yaml(src).expect("to yaml");
        let back = yaml_to_json(&yaml, false).expect("to json");
        let original: serde_json::Value = serde_json::from_str(src).expect("json");
        let round: serde_json::Value = serde_json::from_str(&back).expect("json");
        assert_eq!(original, round, "yaml was:\n{yaml}");
    }

    #[test]
    fn yaml_errors_are_reported() {
        assert!(matches!(
            yaml_to_json("a: [1, 2", true),
            Err(ToolError::Invalid(_))
        ));
        assert!(matches!(json_to_yaml("{"), Err(ToolError::Invalid(_))));
    }

    /// Jalankan `f` di thread terpisah; gagal bila tidak selesai dalam `secs` detik.
    fn finishes_within<T: Send + 'static>(secs: u64, f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(secs))
            .expect("did not finish in time")
    }

    #[test]
    fn yaml_alias_bomb_is_rejected_fast() {
        let mut doc = String::from("a: &a [");
        doc.push_str(&"1,".repeat(200_000));
        doc.push_str("1]\nb: [");
        doc.push_str(&"*a,".repeat(100_000));
        doc.push_str("*a]\n");
        assert!(doc.len() < crate::dev_tools::MAX_INPUT_BYTES);
        let r = finishes_within(20, move || yaml_to_json(&doc, false).map(|s| s.len()));
        assert!(matches!(r, Err(ToolError::OutputTooLarge(_))), "{r:?}");
        // Alias kecil tetap diuraikan.
        let ok = yaml_to_json("a: &x [1, 2]\nb: *x\n", false).expect("small alias");
        assert_eq!(ok, r#"{"a":[1,2],"b":[1,2]}"#);
    }

    #[test]
    fn non_finite_yaml_numbers_are_errors() {
        for bad in ["x: .inf", "x: -.inf", "x: .nan", "x: .NaN"] {
            assert!(
                matches!(yaml_to_json(bad, false), Err(ToolError::Invalid(_))),
                "{bad}"
            );
        }
        assert_eq!(
            yaml_to_json("x: 1.5", false).expect("finite"),
            r#"{"x":1.5}"#
        );
        // serde_norway membaca angka yang meluap sebagai teks, jadi nilainya
        // tetap utuh (bukan null); JSON yang meluap sudah ditolak parser JSON.
        assert_eq!(
            yaml_to_json("x: 1e999", false).expect("overflow stays text"),
            r#"{"x":"1e999"}"#
        );
        assert!(matches!(
            json_to_yaml(r#"{"x":1e999}"#),
            Err(ToolError::Invalid(_))
        ));
    }
}
