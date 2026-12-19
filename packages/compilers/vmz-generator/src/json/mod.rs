//! Data document CodeGenerator: JSON / JSON5 / YAML.
//!
//! Typed values only (serde). Hand-built JSON/JSON5/YAML strings are forbidden;
//! call these printers (or `emit_data`) for every data artifact.
//!
//! Format roles (design `05`):
//! - **JSON** -- machine wire / `*.program.json` / protocol docs (strict).
//! - **JSON5** -- author-facing config / `<router>` / `<meta>` / locales default.
//! - **YAML** -- optional `lang="yaml"` author surface (safe data subset).

use std::path::PathBuf;

use serde::Serialize;
use serde_json::Value;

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
pub fn to_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

/// Pretty-print JSON (sole strict-JSON pretty printer).
pub fn to_pretty_json<T: Serialize>(value: &T) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)?)
}

/// JSON5 text (unquoted keys when legal; two-space indent).
pub fn to_json5<T: Serialize>(value: &T) -> Result<String> {
    Ok(crate::json5::to_string(value)?)
}

/// YAML text (sole YAML printer).
///
/// Deterministic safe subset over the JSON data model: mapping keys follow
/// serde_json ordering, strings are emitted as double-quoted scalars (JSON
/// escapes are valid YAML escapes), block nesting uses two spaces per level.
pub fn to_yaml<T: Serialize>(value: &T) -> Result<String> {
    let value = serde_json::to_value(value)?;
    let mut out = String::new();
    write_yaml_node(&value, 0, &mut out);
    Ok(out)
}

fn write_yaml_node(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Object(map) if !map.is_empty() => {
            for (key, item) in map {
                push_yaml_indent(out, indent);
                out.push_str(&yaml_key(key));
                out.push(':');
                match item {
                    Value::Object(inner) if !inner.is_empty() => {
                        out.push('\n');
                        write_yaml_node(item, indent + 2, out);
                    }
                    Value::Array(items) if !items.is_empty() => {
                        out.push('\n');
                        write_yaml_node(item, indent + 2, out);
                    }
                    _ => {
                        out.push(' ');
                        write_yaml_inline(item, out);
                        out.push('\n');
                    }
                }
            }
        }
        Value::Array(items) if !items.is_empty() => {
            for item in items {
                match item {
                    Value::Object(map) if !map.is_empty() => {
                        let mut first = true;
                        for (key, inner_value) in map {
                            if first {
                                push_yaml_indent(out, indent);
                                out.push_str("- ");
                                first = false;
                            } else {
                                push_yaml_indent(out, indent + 2);
                            }
                            out.push_str(&yaml_key(key));
                            out.push(':');
                            match inner_value {
                                Value::Object(inner) if !inner.is_empty() => {
                                    out.push('\n');
                                    write_yaml_node(inner_value, indent + 4, out);
                                }
                                Value::Array(inner) if !inner.is_empty() => {
                                    out.push('\n');
                                    write_yaml_node(inner_value, indent + 4, out);
                                }
                                _ => {
                                    out.push(' ');
                                    write_yaml_inline(inner_value, out);
                                    out.push('\n');
                                }
                            }
                        }
                    }
                    Value::Array(inner) if !inner.is_empty() => {
                        push_yaml_indent(out, indent);
                        out.push_str("-\n");
                        write_yaml_node(item, indent + 2, out);
                    }
                    _ => {
                        push_yaml_indent(out, indent);
                        out.push_str("- ");
                        write_yaml_inline(item, out);
                        out.push('\n');
                    }
                }
            }
        }
        _ => {
            write_yaml_inline(value, out);
            out.push('\n');
        }
    }
}

fn push_yaml_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn yaml_key(key: &str) -> String {
    let simple = !key.is_empty()
        && key
            .chars()
            .enumerate()
            .all(|(index, ch)| match index {
                0 => ch.is_ascii_alphabetic() || ch == '_',
                _ => ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-'),
            });
    let reserved = matches!(
        key.to_ascii_lowercase().as_str(),
        "true" | "false" | "null" | "yes" | "no" | "on" | "off" | "~"
    );
    if simple && !reserved {
        key.to_string()
    } else {
        serde_json::to_string(key).unwrap_or_else(|_| "\"\"".into())
    }
}

fn write_yaml_inline(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => {
            out.push_str(&serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into()));
        }
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        // 非空容器由 `write_yaml_node` 的块级路径处理，这里只作兜底。
        _ => {
            let nested = serde_json::to_string(value).unwrap_or_else(|_| "null".into());
            out.push_str(&serde_json::to_string(&nested).unwrap_or_else(|_| "\"\"".into()));
        }
    }
}

/// Emit a data document in the chosen [`DataFormat`].
pub fn emit_data<T: Serialize>(format: DataFormat, value: &T) -> Result<String> {
    match format {
        DataFormat::Json => to_json(value),
        DataFormat::JsonPretty => to_pretty_json(value),
        DataFormat::Json5 => to_json5(value),
        DataFormat::Yaml => to_yaml(value),
    }
}

/// Emit a data [`EmittedArtifact`] at `path` (extension should match `format`).
pub fn emit_data_artifact<T: Serialize>(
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
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Sample {
        foo: u32,
        bar: String,
        nested: Nested,
    }

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Nested {
        ok: bool,
    }

    fn sample() -> Sample {
        Sample { foo: 42, bar: "baz".into(), nested: Nested { ok: true } }
    }

    #[test]
    fn json_roundtrip_keys() {
        let s = to_pretty_json(&sample()).unwrap();
        assert!(s.contains("\"foo\""));
        assert!(s.contains("42"));
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["foo"], 42);
        assert_eq!(v["bar"], "baz");
    }

    #[test]
    fn json5_omits_quotes_on_simple_keys() {
        let s = to_json5(&sample()).unwrap();
        assert!(s.contains("foo:"), "{s}");
        let v: Sample = serde_json::from_value(crate::json5::parse(&s).unwrap()).unwrap();
        assert_eq!(v, sample());
    }

    #[test]
    fn yaml_emits_deterministic_block_subset() {
        let s = to_yaml(&sample()).unwrap();
        assert_eq!(s, "bar: \"baz\"\nfoo: 42\nnested:\n  ok: true\n");

        let list = serde_json::json!([
            { "name": "a", "tags": ["x", "y"] },
            { "name": "b", "tags": [] },
            "plain",
        ]);
        let y = to_yaml(&list).unwrap();
        assert_eq!(
            y,
            "- name: \"a\"\n  tags:\n    - \"x\"\n    - \"y\"\n- name: \"b\"\n  tags: []\n- \"plain\"\n"
        );

        let tricky = serde_json::json!({ "a b": "line\nbreak", "true": 1, "quote\"d": null });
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
