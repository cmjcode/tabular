//! Script request deklaratif untuk REST client: nilai yang diisi sebelum
//! kirim (`before`), nilai yang disimpan dari respons (`extract`) dan
//! pemeriksaan respons (`assertions`). Tidak ada mesin JavaScript; lihat
//! ADR 0016.

use serde::{Deserialize, Serialize};

/// Satu baris "Before send": variabel `var` diisi dari template `value`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SetVar {
    pub var: String,
    /// Template (`{{$uuid}}`, `{{a}}-x`), diganti saat request dikirim.
    pub value: String,
    pub enabled: bool,
}

/// Script milik satu request tersimpan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestScript {
    /// Diisi sebelum kirim; `value` adalah template (`{{$uuid}}`, `{{a}}-x`).
    pub before: Vec<SetVar>,
    pub extract: Vec<crate::http_tests::Extract>,
    pub assertions: Vec<crate::http_tests::Assertion>,
}

impl RequestScript {
    /// Benar bila ketiga daftar kosong.
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.extract.is_empty() && self.assertions.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_empty_only_without_rows() {
        let mut s = RequestScript::default();
        assert!(s.is_empty());
        s.before.push(SetVar::default());
        assert!(!s.is_empty());
    }

    #[test]
    fn set_var_enabled_defaults_false() {
        let v: SetVar = serde_json::from_str(r#"{"var":"a"}"#).unwrap();
        assert!(!v.enabled);
    }
}
