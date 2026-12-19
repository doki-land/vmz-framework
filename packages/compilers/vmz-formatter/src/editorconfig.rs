//! Resolve EditorConfig for a `.vmz` path into formatter envelope settings.
//!
//! Resolution (hierarchy, globs, precedence, `unset`) lives in Boost
//! `language.format::editorconfig`; VMZ only projects the neutral settings into
//! its own `data.text` format options.

use std::path::Path;

pub use language_format::editorconfig::EditorSettings;
use language_typescript::formatter::{FormatOptions, QuoteStyle};

/// VMZ-side projection of Boost EditorConfig settings into `data.text` options.
pub trait EditorSettingsExt {
    /// Map into `FormatOptions` for the JS/TS workspace path.
    fn format_options(&self) -> FormatOptions;
}

impl EditorSettingsExt for EditorSettings {
    fn format_options(&self) -> FormatOptions {
        FormatOptions {
            indent_width: self.indent_width,
            line_width: self.line_width.map(usize::from).unwrap_or(144),
            type_erasure: false,
            quote_style: QuoteStyle::Preserve,
        }
    }
}

/// Resolve EditorConfig for `path` (must be a file path). Falls back to defaults on error.
pub fn resolve_for_path(path: &Path) -> EditorSettings {
    language_format::editorconfig::resolve_for_path(path)
}
