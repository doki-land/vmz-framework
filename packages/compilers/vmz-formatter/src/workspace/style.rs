use std::path::Path;

use data_text_json::JsonValueNode;
use language_typescript::formatter::{FormatOptions, QuoteStyle};

fn json_pointer<'a>(root: &'a JsonValueNode, pointer: &str) -> Option<&'a JsonValueNode> {
    let mut current = root;
    for segment in pointer.trim_start_matches('/').split('/').filter(|s| !s.is_empty()) {
        current = current.get(segment)?;
    }
    Some(current)
}

/// Default style aligned with the VMZ workspace contract.
pub fn default_format_options() -> FormatOptions {
    FormatOptions {
        indent_width: 4,
        line_width: 144,
        type_erasure: false,
        quote_style: QuoteStyle::Preserve,
    }
}

pub fn load_format_options(
    root: &Path,
    style_config: Option<&Path>,
) -> Result<FormatOptions, String> {
    let biome_path = style_config
        .map(|path| if path.is_absolute() { path.to_path_buf() } else { root.join(path) })
        .unwrap_or_else(|| root.join("biome.json"));
    let Ok(raw) = std::fs::read_to_string(&biome_path) else {
        return Ok(default_format_options());
    };
    let Ok(value) = data_text_json::parse(&raw) else {
        return Ok(default_format_options());
    };

    if json_pointer(&value, "/formatter/indentStyle").and_then(|v| v.as_str()) == Some("tab") {
        return Err(format!(
            "{}: `data.text` format does not support tab indentation",
            biome_path.display()
        ));
    }
    if json_pointer(&value, "/javascript/formatter/quoteStyle").and_then(|v| v.as_str())
        == Some("double")
    {
        return Err(format!(
            "{}: `data.text` format does not support double quotes",
            biome_path.display()
        ));
    }

    let indent_width = json_pointer(&value, "/formatter/indentWidth")
        .and_then(|v| v.as_u64())
        .and_then(|v| u8::try_from(v).ok())
        .unwrap_or(4);
    let line_width = json_pointer(&value, "/formatter/lineWidth")
        .and_then(|v| v.as_u64())
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(144);
    Ok(FormatOptions {
        indent_width,
        line_width,
        type_erasure: false,
        quote_style: QuoteStyle::Preserve,
    })
}
