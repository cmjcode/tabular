//! Konversi JSON ↔ YAML yang mempertahankan tipe (angka, boolean, null,
//! string) lewat `serde_norway`.

use super::{ToolError, check_size};

pub fn json_to_yaml(input: &str) -> Result<String, ToolError> {
    check_size(input)?;
    let value: serde_json::Value = serde_json::from_str(input)
        .map_err(|e| ToolError::Invalid(format!("Invalid JSON: {e}")))?;
    serde_norway::to_string(&value)
        .map_err(|e| ToolError::Invalid(format!("Cannot write YAML: {e}")))
}

pub fn yaml_to_json(input: &str, pretty: bool) -> Result<String, ToolError> {
    check_size(input)?;
    let value: serde_json::Value = serde_norway::from_str(input)
        .map_err(|e| ToolError::Invalid(format!("Invalid YAML: {e}")))?;
    let out = if pretty {
        serde_json::to_string_pretty(&value)
    } else {
        serde_json::to_string(&value)
    };
    out.map_err(|e| ToolError::Invalid(format!("Cannot write JSON: {e}")))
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
}
