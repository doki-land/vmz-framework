//! `/designs` scan + experimental ThemeInput loading.

use std::path::{Path, PathBuf};

use compiler_style::tailwind::{
    ColorValue, LengthValue, ThemeEntry, ThemeInput, ThemeKey, ThemeValue,
};

/// What the experimental adapter saw under a project's `designs/` directory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesignsStub {
    /// Absolute `designs/` directory path.
    pub root: PathBuf,
    /// Files under `designs/tokens/`.
    pub token_files: Vec<PathBuf>,
    /// Files under `designs/themes/`.
    pub theme_files: Vec<PathBuf>,
    /// Files under `designs/styles/`.
    pub style_files: Vec<PathBuf>,
    /// Markdown files directly under `designs/`.
    pub markdown_files: Vec<PathBuf>,
    /// True when `designs/` is absent.
    pub missing: bool,
}

/// Errors while loading ThemeInput from designs JSON.
#[derive(Debug)]
pub enum ThemeLoadError {
    /// Filesystem read failed.
    Io {
        /// Path that failed to read.
        path: PathBuf,
        /// Underlying IO error.
        source: std::io::Error,
    },
    /// JSON parse failed.
    Json {
        /// Path that failed to parse.
        path: PathBuf,
        /// Underlying JSON error text.
        source: String,
    },
    /// JSON shape is present but not a supported ThemeInput fragment.
    Invalid {
        /// Path with the invalid document.
        path: PathBuf,
        /// Human-readable reason.
        message: String,
    },
}

impl std::fmt::Display for ThemeLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "read {}: {source}", path.display()),
            Self::Json { path, source } => write!(f, "parse {}: {source}", path.display()),
            Self::Invalid { path, message } => write!(f, "{}: {message}", path.display()),
        }
    }
}

impl std::error::Error for ThemeLoadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Json { .. } | Self::Invalid { .. } => None,
        }
    }
}

/// Scan `<project>/designs/{tokens,themes,styles}` if present.
pub fn scan_designs_dir(project_root: impl AsRef<Path>) -> DesignsStub {
    let root = project_root.as_ref().join("designs");
    if !root.is_dir() {
        return DesignsStub { root, missing: true, ..Default::default() };
    }
    DesignsStub {
        token_files: list_files(&root.join("tokens")),
        theme_files: list_files(&root.join("themes")),
        style_files: list_files(&root.join("styles")),
        markdown_files: list_md(&root),
        root,
        missing: false,
    }
}

/// Load neutral [`ThemeInput`] from `designs/tokens/*.json` (+ optional `themes/*.json`).
///
/// Experimental JSON shapes (either):
/// 1. Engine-native: `{ "entries": [ { "key": { "path": ["spacing","4"] }, "value": { "kind":"Length", "data": { "css":"2rem" } } } ] }`
/// 2. Flat namespaces: `{ "spacing": { "4": "2rem" }, "colors": { "action": "#3366ff" } }`
pub fn load_theme_from_designs(stub: &DesignsStub) -> Result<ThemeInput, ThemeLoadError> {
    let mut entries = Vec::new();
    for path in stub.token_files.iter().chain(stub.theme_files.iter()) {
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let text = std::fs::read_to_string(path)
            .map_err(|source| ThemeLoadError::Io { path: path.clone(), source })?;
        let value = data_text_json::json5::parse(&text).map_err(|source| ThemeLoadError::Json {
            path: path.clone(),
            source: source.to_string(),
        })?;
        if let Some(raw_entries) = value.get("entries").and_then(|v| v.as_array()) {
            let invalid_json = |source: String| ThemeLoadError::Json { path: path.clone(), source };
            for (index, entry) in raw_entries.elements.iter().enumerate() {
                let segments = entry
                    .get("key")
                    .and_then(|v| v.get("path"))
                    .and_then(|v| v.as_array())
                    .map(|array| array.elements.as_slice())
                    .ok_or_else(|| {
                        invalid_json(format!("entries[{index}].key.path must be an array"))
                    })?;
                let mut parts = Vec::with_capacity(segments.len());
                for segment in segments {
                    let text = segment.as_str().ok_or_else(|| {
                        invalid_json(format!("entries[{index}].key.path must contain strings"))
                    })?;
                    parts.push(text.to_string());
                }
                let value_object =
                    entry.get("value").and_then(|v| v.as_object()).ok_or_else(|| {
                        invalid_json(format!("entries[{index}].value must be an object"))
                    })?;
                let kind = value_object.get("kind").and_then(|v| v.as_str()).ok_or_else(|| {
                    invalid_json(format!("entries[{index}].value.kind must be a string"))
                })?;
                let data = value_object.get("data");
                let theme_value = match kind {
                    "Color" => ThemeValue::Color(ColorValue {
                        css: data
                            .and_then(|v| v.get("css"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .ok_or_else(|| {
                                invalid_json(format!(
                                    "entries[{index}].value.data.css must be a string"
                                ))
                            })?,
                    }),
                    "Length" => ThemeValue::Length(LengthValue {
                        css: data
                            .and_then(|v| v.get("css"))
                            .and_then(|v| v.as_str())
                            .map(str::to_string)
                            .ok_or_else(|| {
                                invalid_json(format!(
                                    "entries[{index}].value.data.css must be a string"
                                ))
                            })?,
                    }),
                    "Keyword" => ThemeValue::Keyword(
                        data.and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| {
                            invalid_json(format!("entries[{index}].value.data must be a string"))
                        })?,
                    ),
                    "Number" => ThemeValue::Number(
                        data.and_then(|v| v.as_str()).map(str::to_string).ok_or_else(|| {
                            invalid_json(format!("entries[{index}].value.data must be a string"))
                        })?,
                    ),
                    other => {
                        return Err(invalid_json(format!(
                            "entries[{index}].value.kind unsupported: {other}"
                        )));
                    }
                };
                entries.push(ThemeEntry { key: ThemeKey { path: parts }, value: theme_value });
            }
            continue;
        }
        let obj = value.as_object().ok_or_else(|| ThemeLoadError::Invalid {
            path: path.clone(),
            message: "expected object root".into(),
        })?;
        for ns_field in &obj.fields {
            let ns = &ns_field.name.value;
            let Some(map) = ns_field.value.as_object() else {
                continue;
            };
            for token_field in &map.fields {
                let token = &token_field.name.value;
                let raw = &token_field.value;
                let key = ThemeKey::from_path([ns.as_str(), token.as_str()]);
                let tv = if let Some(s) = raw.as_str() {
                    if s.starts_with('#') || s.starts_with("rgb") || s.starts_with("hsl") {
                        Some(ThemeValue::Color(ColorValue { css: s.to_string() }))
                    } else if s
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_digit() || c == '.' || c == '-')
                        || s.ends_with("rem")
                        || s.ends_with("px")
                        || s.ends_with('%')
                        || s.ends_with("em")
                    {
                        Some(ThemeValue::Length(LengthValue { css: s.to_string() }))
                    } else {
                        Some(ThemeValue::Keyword(s.to_string()))
                    }
                } else if matches!(raw, data_text_json::ast::JsonValueNode::Number(_)) {
                    Some(ThemeValue::Number(raw.to_string()))
                } else {
                    None
                };
                let tv = tv.ok_or_else(|| ThemeLoadError::Invalid {
                    path: path.clone(),
                    message: format!("unsupported value for `{ns}.{token}`"),
                })?;
                entries.push(ThemeEntry { key, value: tv });
            }
        }
    }
    Ok(ThemeInput { entries })
}

fn list_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.is_file() {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn list_md(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(p);
        }
    }
    out.sort();
    out
}
