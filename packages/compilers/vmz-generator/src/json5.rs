//! JSON5 author-data parser and printer.
//!
//! Algorithm and diagnostics live in Boost `data.text.json::json5`; VMZ keeps its
//! existing `serde_json::Value` call surface and converts at the boundary.

use data_text_json::ast::{
    JsonArray, JsonBoolean, JsonField, JsonNull, JsonNumber, JsonObject, JsonString,
    JsonValueNode,
};
use serde::Serialize;
use serde_json::{Map, Value};

pub use data_text_json::json5::Json5Error;

/// Parse JSON5 into a `serde_json::Value` document.
pub fn parse(source: &str) -> Result<Value, Json5Error> {
    data_text_json::json5::parse(source).map(|node| to_serde_value(&node))
}

/// Print a serializable value as JSON5.
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String, serde_json::Error> {
    let value = serde_json::to_value(value)?;
    let node = to_json_node(&value);
    Ok(data_text_json::json5::to_string(&node))
}

fn to_json_node(value: &Value) -> JsonValueNode {
    match value {
        Value::Null => JsonValueNode::Null(JsonNull { span: (0..0).into() }),
        Value::Bool(flag) => {
            JsonValueNode::Boolean(JsonBoolean { value: *flag, span: (0..0).into() })
        }
        Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                JsonValueNode::Number(JsonNumber::from_i128(i128::from(integer)))
            } else if let Some(integer) = number.as_u64() {
                JsonValueNode::Number(JsonNumber::from_i128(i128::from(integer)))
            } else {
                JsonValueNode::Number(JsonNumber::from_f64(number.as_f64().unwrap_or(0.0)))
            }
        }
        Value::String(text) => {
            JsonValueNode::String(JsonString { value: text.clone(), span: (0..0).into() })
        }
        Value::Array(items) => JsonValueNode::Array(JsonArray {
            elements: items.iter().map(to_json_node).collect(),
            span: (0..0).into(),
        }),
        Value::Object(map) => JsonValueNode::Object(JsonObject {
            fields: map
                .iter()
                .map(|(key, item)| JsonField {
                    name: JsonString { value: key.clone(), span: (0..0).into() },
                    value: to_json_node(item),
                    span: (0..0).into(),
                })
                .collect(),
            span: (0..0).into(),
        }),
    }
}

fn to_serde_value(node: &JsonValueNode) -> Value {
    match node {
        JsonValueNode::Null(_) => Value::Null,
        JsonValueNode::Boolean(boolean) => Value::Bool(boolean.value),
        JsonValueNode::Number(number) => node_number(number),
        JsonValueNode::String(text) => Value::String(text.value.clone()),
        JsonValueNode::Array(array) => {
            Value::Array(array.elements.iter().map(to_serde_value).collect())
        }
        JsonValueNode::Object(object) => {
            let mut map = Map::new();
            for field in &object.fields {
                map.insert(field.name.value.clone(), to_serde_value(&field.value));
            }
            Value::Object(map)
        }
    }
}

fn node_number(number: &JsonNumber) -> Value {
    if let Some(integer) = number.integer {
        if let Ok(value) = i64::try_from(integer) {
            return Value::Number(value.into());
        }
        if let Ok(value) = u64::try_from(integer) {
            return Value::Number(value.into());
        }
    }
    serde_json::Number::from_f64(number.value).map_or(Value::Null, Value::Number)
}
