//! Data document CodeGenerator: JSON / JSON5 / YAML.
//!
//! Typed values only (`data_model::ToData`). Hand-built JSON/JSON5/YAML strings are forbidden;
//! call these printers (or `emit_data`) for every data artifact.
//!
//! Format roles (design `05`):
//! - **JSON** -- machine wire / `*.program.json` / protocol docs (strict).
//! - **JSON5** -- author-facing config / `<router>` / `<meta>` / locales default.
//! - **YAML** -- optional `lang="yaml"` author surface (safe data subset).

use std::path::PathBuf;

use data_model::{DataValue, ToData};

use crate::core::{ContentType, EmittedArtifact, Provenance, Result};

/// Closed data document format for [`emit_data`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DataFormat {
    /// Strict JSON (compact).
    Json,
    /// Strict JSON, pretty-printed.
    JsonPretty,
    /// JSON5 (unquoted keys where legal; indented).
    Json5,
    /// YAML 1.x safe data subset.
    Yaml,
}

impl DataFormat {
    /// File extension without dot (`json` / `json5` / `yaml`).
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Json | Self::JsonPretty => "json",
            Self::Json5 => "json5",
            Self::Yaml => "yaml",
        }
    }

    /// [`ContentType`] for this format.
    pub const fn content_type(self) -> ContentType {
        match self {
            Self::Json | Self::JsonPretty => ContentType::Json,
            Self::Json5 => ContentType::Json5,
            Self::Yaml => ContentType::Yaml,
        }
    }
}

/// Compact JSON (sole strict-JSON compact printer).
pub fn to_json<T: ToData + ?Sized>(value: &T) -> Result<String> {
    Ok(data_text_json::data::to_json_string(&value.to_data())?)
}

/// Pretty-print JSON (sole strict-JSON pretty printer).
pub fn to_pretty_json<T: ToData + ?Sized>(value: &T) -> Result<String> {
    Ok(data_text_json::data::to_json_pretty_string(&value.to_data())?)
}

/// JSON5 text (unquoted keys when legal; two-space indent).
pub fn to_json5<T: ToData + ?Sized>(value: &T) -> Result<String> {
    Ok(crate::json5::to_string(value)?)
}

/// YAML text (sole YAML printer).
///
/// Formatting is owned by Boost `data.text.yaml`; VMZ only projects its
/// format-independent data model into Boost's neutral data node.
pub fn to_yaml<T: ToData + ?Sized>(value: &T) -> Result<String> {
    let value = crate::json5::sort_keys(&value.to_data());
    Ok(data_text_yaml::emit::to_yaml_string(&yaml_node(&value)))
}

fn yaml_node(value: &DataValue) -> data_text_yaml::emit::DataNode {
    use data_text_yaml::emit::DataNode;
    match value {
        DataValue::Null => DataNode::Null,
        DataValue::Bool(flag) => DataNode::Bool(*flag),
        DataValue::Integer(integer) => {
            if let Ok(value) = i64::try_from(*integer) {
                DataNode::Integer(value)
            } else if let Ok(value) = u64::try_from(*integer) {
                DataNode::Unsigned(value)
            } else {
                DataNode::Float(*integer as f64)
            }
        }
        DataValue::Unsigned(unsigned) => match u64::try_from(*unsigned) {
            Ok(value) => DataNode::Unsigned(value),
            Err(_) => DataNode::Float(*unsigned as f64),
        },
        DataValue::Float(number) => DataNode::Float(*number),
        DataValue::String(text) => DataNode::String(text.clone()),
        DataValue::Array(items) => DataNode::Sequence(items.iter().map(yaml_node).collect()),
        DataValue::Object(object) => {
            let mut fields: Vec<(String, &DataValue)> =
                object.iter().map(|(key, item)| (key.to_owned(), item)).collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            DataNode::Mapping(
                fields.into_iter().map(|(key, item)| (key, yaml_node(item))).collect(),
            )
        }
    }
}

/// Emit a data document in the chosen [`DataFormat`].
pub fn emit_data<T: ToData + ?Sized>(format: DataFormat, value: &T) -> Result<String> {
    match format {
        DataFormat::Json => to_json(value),
        DataFormat::JsonPretty => to_pretty_json(value),
        DataFormat::Json5 => to_json5(value),
        DataFormat::Yaml => to_yaml(value),
    }
}

/// Emit a data [`EmittedArtifact`] at `path` (extension should match `format`).
pub fn emit_data_artifact<T: ToData + ?Sized>(
    path: impl Into<PathBuf>,
    format: DataFormat,
    value: &T,
    provenance: Provenance,
) -> Result<EmittedArtifact> {
    let text = emit_data(format, value)?;
    Ok(EmittedArtifact::new(path, text, format.content_type(), provenance))
}

#[cfg(test)]
mod tests {
    use super::*;
    use data_model::FromData;
    use data_text_json::data::parse_data;

    #[derive(ToData, FromData, PartialEq, Debug)]
    struct Sample {
        foo: u32,
        bar: String,
        nested: Nested,
    }

    #[derive(ToData, FromData, PartialEq, Debug)]
    struct Nested {
        ok: bool,
    }

    fn sample() -> Sample {
        Sample { foo: 42, bar: "baz".into(), nested: Nested { ok: true } }
    }

    fn object(entries: Vec<(&str, DataValue)>) -> DataValue {
        let mut fields: Vec<(String, DataValue)> =
            entries.into_iter().map(|(key, value)| (key.to_owned(), value)).collect();
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        DataValue::Object(fields.into_iter().collect())
    }

    #[test]
    fn json_roundtrip_keys() {
        let s = to_pretty_json(&sample()).unwrap();
        assert!(s.contains("\"foo\""));
        assert!(s.contains("42"));
        let v: DataValue = parse_data(&s).unwrap();
        assert_eq!(v.get("foo").and_then(DataValue::as_i128), Some(42));
        assert_eq!(v.get("bar").and_then(DataValue::as_str), Some("baz"));
    }

    #[test]
    fn json5_omits_quotes_on_simple_keys() {
        let s = to_json5(&sample()).unwrap();
        assert!(s.contains("foo:"), "{s}");
        let v: Sample = FromData::from_data(&crate::json5::parse(&s).unwrap()).unwrap();
        assert_eq!(v, sample());
    }

    #[test]
    fn yaml_emits_deterministic_block_subset() {
        let s = to_yaml(&sample()).unwrap();
        assert_eq!(s, "bar: \"baz\"\nfoo: 42\nnested:\n  ok: true\n");

        let list = DataValue::Array(vec![
            object(vec![
                ("name", DataValue::String("a".into())),
                (
                    "tags",
                    DataValue::Array(vec![
                        DataValue::String("x".into()),
                        DataValue::String("y".into()),
                    ]),
                ),
            ]),
            object(vec![
                ("name", DataValue::String("b".into())),
                ("tags", DataValue::Array(vec![])),
            ]),
            DataValue::String("plain".into()),
        ]);
        let y = to_yaml(&list).unwrap();
        assert_eq!(
            y,
            "- name: \"a\"\n  tags:\n    - \"x\"\n    - \"y\"\n- name: \"b\"\n  tags: []\n- \"plain\"\n"
        );

        let tricky = object(vec![
            ("a b", DataValue::String("line\nbreak".into())),
            ("true", DataValue::Integer(1)),
            ("quote\"d", DataValue::Null),
        ]);
        let t = to_yaml(&tricky).unwrap();
        assert!(t.contains("\"a b\": \"line\\nbreak\""), "{t}");
        assert!(t.contains("\"true\": 1"), "{t}");
        assert!(t.contains("\"quote\\\"d\": null"), "{t}");
    }

    #[test]
    fn emit_data_dispatches() {
        let j = emit_data(DataFormat::Json, &sample()).unwrap();
        let p = emit_data(DataFormat::JsonPretty, &sample()).unwrap();
        let j5 = emit_data(DataFormat::Json5, &sample()).unwrap();
        let y = emit_data(DataFormat::Yaml, &sample()).unwrap();
        assert!(j.starts_with('{'));
        assert!(p.contains('\n'));
        assert!(j5.contains("foo:"));
        assert!(y.contains("foo:"));
        assert_eq!(DataFormat::Json5.extension(), "json5");
        assert_eq!(DataFormat::Yaml.content_type(), ContentType::Yaml);
    }

    #[test]
    fn artifact_digest_stable() {
        let a = emit_data_artifact("x.json5", DataFormat::Json5, &sample(), Provenance::default())
            .unwrap();
        assert_eq!(a.content_type, ContentType::Json5);
        assert!(!a.digest.is_empty());
        assert_eq!(a.digest, crate::core::sha256_hex(a.text.as_bytes()));
    }
}
