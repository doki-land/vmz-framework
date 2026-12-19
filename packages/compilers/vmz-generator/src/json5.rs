//! JSON5 author-data parser and printer.
//!
//! Algorithm and diagnostics live in Boost `data.text.json::json5`; VMZ
//! re-exports them so callers keep the existing `vmz_generator::json5` surface.

pub use data_text_json::json5::{Json5Error, parse, to_string};
