//! Canonical Style Module → reference CSS text.
//!
//! Serialization lives in Boost `compiler.style::tailwind`; VMZ re-exports it
//! so existing callers keep the same helpers.

pub use compiler_style::tailwind::{escape_class_name, serialize_module, serialize_rule};
