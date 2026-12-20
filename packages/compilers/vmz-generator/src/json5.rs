//! JSON5 author-data parser and printer.
//!
//! Algorithm and diagnostics live in Boost `data.text.json::json5`; VMZ uses the
//! format-independent `data_model::DataValue` surface and converts at the boundary.
//! 无类型文档的对象键按字典序输出，与历史 `serde_json::Value`（BTreeMap）行为一致。

use data_model::{DataError, DataValue, ToData};

pub use data_text_json::json5::Json5Error;

/// 解析 JSON5 为数据值。
pub fn parse(source: &str) -> Result<DataValue, Json5Error> {
    data_text_json::json5::parse(source)
        .map(|node| sort_keys(&data_text_json::data::to_data(&node)))
}

/// 将可映射值打印为 JSON5。
pub fn to_string<T: ToData + ?Sized>(value: &T) -> Result<String, DataError> {
    data_text_json::data::to_json5_string(&sort_keys(&value.to_data()))
}

/// 递归按字典序排列对象键。
pub(crate) fn sort_keys(value: &DataValue) -> DataValue {
    match value {
        DataValue::Object(object) => {
            let mut fields: Vec<(String, DataValue)> = object
                .iter()
                .map(|(key, item)| (key.to_owned(), sort_keys(item)))
                .collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            DataValue::Object(fields.into_iter().collect())
        }
        DataValue::Array(items) => DataValue::Array(items.iter().map(sort_keys).collect()),
        other => other.clone(),
    }
}
