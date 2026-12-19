//! TypeScript type erasure adapter.
//!
//! The erasure algorithm and diagnostics live in Boost
//! `data.text.typescript::erase`; VMZ re-exports them so existing imports keep
//! working without carrying a private implementation.

pub use data_text_typescript::erase::{
    erase_types, erase_types_with_deletions, find_template_expr_end, skip_template_literal,
};
