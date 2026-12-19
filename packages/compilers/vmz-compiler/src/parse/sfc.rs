//! Split a `.vmz` file into template / style / script client / script server.
//!
//! Required order: optional `<router>` / `<meta>`, then `<template>`, optional
//! `<style>`, required `<script client>`, optional `<script server>`.

use std::path::{Path, PathBuf};

/// Failure while splitting a `.vmz` into ordered SFC blocks.
#[derive(Debug)]
pub enum SfcError {
    /// Source failed structural or ordering rules for this path.
    Invalid {
        /// File path used in the error message.
        path: PathBuf,
        /// Human-readable rule violation.
        message: String,
        /// Inclusive UTF-8 start in the SFC file (`0` when unknown).
        span_start: u32,
        /// Exclusive UTF-8 end in the SFC file (`0` when unknown).
        span_end: u32,
    },
}

impl std::fmt::Display for SfcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid { path, message, .. } => write!(f, "{}: {message}", path.display()),
        }
    }
}

impl std::error::Error for SfcError {}

impl SfcError {
    /// Absolute file span when the parser recorded tag offsets.
    pub fn absolute_span(&self) -> Option<(u32, u32)> {
        match self {
            Self::Invalid { span_start, span_end, .. } if *span_end > *span_start => {
                Some((*span_start, *span_end))
            }
            _ => None,
        }
    }
}

/// Which `<script>` slice a block belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptKind {
    /// `<script client>` — browser / island logic.
    Client,
    /// `<script server>` — server-only slice.
    Server,
}

/// Raw `<template>` body plus its byte offset in the original source.
#[derive(Debug, Clone)]
pub struct TemplateBlock {
    /// Markup between the opening and closing `<template>` tags.
    pub content: String,
    /// Byte offset of content start in the original source.
    pub content_start: usize,
}

/// `<style>` dialect. Default is SCSS (no `lang` attribute).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StyleLanguage {
    /// SCSS (default when `lang` is omitted).
    Scss,
    /// Plain CSS.
    Css,
    /// Indented Sass.
    Sass,
}

impl StyleLanguage {
    /// Parse a `<style lang="...">` attribute value (`None` => SCSS).
    pub fn parse_attr(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Scss),
            Some("scss") => Ok(Self::Scss),
            Some("css") => Ok(Self::Css),
            Some("sass") => Ok(Self::Sass),
            Some(other) => Err(format!(
                "unsupported `<style lang=\"{other}\">`; use scss (default), css, or sass"
            )),
        }
    }
}

/// Raw `<style>` body, offset, and dialect.
#[derive(Debug, Clone)]
pub struct StyleBlock {
    /// Stylesheet text between the style tags.
    pub content: String,
    /// Byte offset of content start in the original source.
    pub content_start: usize,
    /// Dialect selected by `lang` (defaults to SCSS).
    pub lang: StyleLanguage,
}

/// Server/Client Language DSL flavor (`lang` on `<script …>`).
///
/// This is a VMZ DSL surface, not “full target language source”.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScriptLanguage {
    /// TS-flavor DSL (default; also `lang="ts"` / `lang="typescript"`).
    #[default]
    Ts,
    /// Rust-flavor Server DSL (subset).
    Rust,
    /// Python-flavor Server DSL (registered; not implemented yet).
    Python,
    /// Java-flavor Server DSL (registered; not implemented yet).
    Java,
}

impl ScriptLanguage {
    /// Resolve `lang` attribute. `None` => TS. Unknown => `Err`.
    pub fn parse_attr(raw: Option<&str>) -> Result<Self, String> {
        match raw.map(str::trim).filter(|s| !s.is_empty()) {
            None => Ok(Self::Ts),
            Some("ts") | Some("typescript") => Ok(Self::Ts),
            Some("rust") => Ok(Self::Rust),
            Some("python") => Ok(Self::Python),
            Some("java") => Ok(Self::Java),
            Some(other) => Err(format!(
                "unknown script language `{other}` (vmz::server::unknown_language); \
                 use ts|typescript|rust|python|java"
            )),
        }
    }

    /// Canonical lang id string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ts => "ts",
            Self::Rust => "rust",
            Self::Python => "python",
            Self::Java => "java",
        }
    }

    /// Client blocks may only use TS flavor for now.
    pub fn allowed_on_client(self) -> bool {
        matches!(self, Self::Ts)
    }

    /// Whether the backend can lower this flavor today.
    pub fn implemented(self) -> bool {
        matches!(self, Self::Ts | Self::Rust)
    }
}

/// One `<script client>` or `<script server>` body.
#[derive(Debug, Clone)]
pub struct ScriptBlock {
    /// Client vs server role for this block.
    pub kind: ScriptKind,
    /// DSL flavor selected by `lang` (defaults to TS).
    pub lang: ScriptLanguage,
    /// Source between the script tags (DSL text for the selected flavor).
    pub content: String,
    /// Byte offset of content start in the original source.
    pub content_start: usize,
}

/// Optional JSON5 (or reserved YAML) data block such as `<router>` / `<meta>`.
#[derive(Debug, Clone)]
pub struct DataBlock {
    /// Block body (empty when the tag was self-closing).
    pub content: String,
    /// Byte offset of content start in the original source.
    pub content_start: usize,
    /// `None` or `json5` (default); `yaml` reserved.
    pub lang: Option<String>,
    /// Opening-tag attributes (e.g. `<router path="/x" />` sugar -> same RouteContract).
    pub attrs: String,
    /// Opening `<tag` byte offset in the SFC file.
    pub tag_start: usize,
    /// Byte offset after the opening `>` (end-exclusive tag highlight).
    pub open_end: usize,
}

/// Fully ordered SFC parse of one `.vmz` file.
#[derive(Debug, Clone)]
pub struct ParsedVmz {
    /// Source file path (for diagnostics and downstream tooling).
    pub path: PathBuf,
    /// Complete original source text.
    pub source: String,
    /// Required view markup block.
    pub template: TemplateBlock,
    /// Optional stylesheet block after the template.
    pub style: Option<StyleBlock>,
    /// Required client script block.
    pub client: ScriptBlock,
    /// Optional server script block after the client script.
    pub server: Option<ScriptBlock>,
    /// Optional RouteContract data block (<=1).
    pub router: Option<DataBlock>,
    /// Optional PageMeta data block (<=1).
    pub meta: Option<DataBlock>,
}

/// Parse `source` as a `.vmz` SFC, enforcing block order and uniqueness.
pub fn parse_vmz(path: impl AsRef<Path>, source: impl Into<String>) -> Result<ParsedVmz, SfcError> {
    let path = path.as_ref().to_path_buf();
    let source = source.into();
    let blocks = extract_blocks(&path, &source)?;

    let mut router = None;
    let mut meta = None;
    let mut template = None;
    let mut style = None;
    let mut client = None;
    let mut server = None;
    let mut last_role = BlockRole::None;

    for block in blocks {
        match block.role {
            BlockRole::Router => {
                if !matches!(last_role, BlockRole::None | BlockRole::Meta) {
                    return Err(err(
                        &path,
                        "`<router>` must appear before `<template>` (with optional `<meta>`)",
                    ));
                }
                if router.is_some() {
                    return Err(err(&path, "duplicate `<router>`"));
                }
                router = Some(DataBlock {
                    content: block.content,
                    content_start: block.content_start,
                    lang: block.lang,
                    attrs: block.attrs,
                    tag_start: block.tag_start,
                    open_end: block.open_end,
                });
                last_role = BlockRole::Router;
            }
            BlockRole::Meta => {
                if !matches!(last_role, BlockRole::None | BlockRole::Router) {
                    return Err(err(
                        &path,
                        "`<meta>` must appear before `<template>` (with optional `<router>`)",
                    ));
                }
                if meta.is_some() {
                    return Err(err(&path, "duplicate `<meta>`"));
                }
                meta = Some(DataBlock {
                    content: block.content,
                    content_start: block.content_start,
                    lang: block.lang,
                    attrs: block.attrs,
                    tag_start: block.tag_start,
                    open_end: block.open_end,
                });
                last_role = BlockRole::Meta;
            }
            BlockRole::Template => {
                if !matches!(last_role, BlockRole::None | BlockRole::Router | BlockRole::Meta) {
                    return Err(err(&path, "`<template>` must be the first view block"));
                }
                if template.is_some() {
                    return Err(err(&path, "duplicate `<template>`"));
                }
                template = Some(TemplateBlock {
                    content: block.content,
                    content_start: block.content_start,
                });
                last_role = BlockRole::Template;
            }
            BlockRole::Style => {
                if !matches!(last_role, BlockRole::Template) {
                    return Err(err_at(
                        &path,
                        "`<style>` must follow `<template>` (view before logic)",
                        block.tag_start,
                        block.open_end,
                    ));
                }
                if style.is_some() {
                    return Err(err(&path, "duplicate `<style>`"));
                }
                let lang = StyleLanguage::parse_attr(block.lang.as_deref())
                    .map_err(|message| err(&path, message))?;
                style = Some(StyleBlock {
                    content: block.content,
                    content_start: block.content_start,
                    lang,
                });
                last_role = BlockRole::Style;
            }
            BlockRole::Client => {
                if !matches!(last_role, BlockRole::Template | BlockRole::Style) {
                    return Err(err(
                        &path,
                        "`<script client>` must follow template/style (view then client then optional server)",
                    ));
                }
                if client.is_some() {
                    return Err(err(&path, "duplicate `<script client>`"));
                }
                let lang = ScriptLanguage::parse_attr(block.lang.as_deref())
                    .map_err(|message| err(&path, message))?;
                if !lang.allowed_on_client() {
                    return Err(err(
                        &path,
                        format!(
                            "`<script client lang=\"{}\">` is not allowed; client scripts use ts",
                            lang.as_str()
                        ),
                    ));
                }
                client = Some(ScriptBlock {
                    kind: ScriptKind::Client,
                    lang,
                    content: block.content,
                    content_start: block.content_start,
                });
                last_role = BlockRole::Client;
            }
            BlockRole::Server => {
                if !matches!(last_role, BlockRole::Client) {
                    return Err(err(
                        &path,
                        "`<script server>` must follow `<script client>` (view then client then server)",
                    ));
                }
                if server.is_some() {
                    return Err(err(&path, "duplicate `<script server>`"));
                }
                let lang = ScriptLanguage::parse_attr(block.lang.as_deref())
                    .map_err(|message| err(&path, message))?;
                if !lang.implemented() {
                    return Err(err(
                        &path,
                        format!(
                            "`<script server lang=\"{}\">` is registered but not implemented yet",
                            lang.as_str()
                        ),
                    ));
                }
                server = Some(ScriptBlock {
                    kind: ScriptKind::Server,
                    lang,
                    content: block.content,
                    content_start: block.content_start,
                });
                last_role = BlockRole::Server;
            }
            BlockRole::BareScript => {
                return Err(err(
                    &path,
                    "bare `<script>` is forbidden; use `<script client>` or `<script server>`",
                ));
            }
            BlockRole::None => {}
        }
    }

    let Some(template) = template else {
        return Err(err(&path, "missing `<template>`"));
    };
    let Some(client) = client else {
        return Err(err(&path, "missing `<script client>`"));
    };

    let _ = last_role;
    Ok(ParsedVmz { path, source, template, style, client, server, router, meta })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockRole {
    None,
    Router,
    Meta,
    Template,
    Style,
    Client,
    Server,
    BareScript,
}

struct RawBlock {
    role: BlockRole,
    content: String,
    content_start: usize,
    lang: Option<String>,
    attrs: String,
    /// Opening `<tag` byte offset in the SFC file.
    tag_start: usize,
    /// Byte offset after the opening `>` (end-exclusive highlight for the tag).
    open_end: usize,
}

fn extract_blocks(path: &Path, source: &str) -> Result<Vec<RawBlock>, SfcError> {
    let mut blocks = Vec::new();
    let bytes = source.as_bytes();
    // A UTF-8 BOM is an encoding marker, not document content: skip it at offset
    // zero without shifting any span, so blocks below still address raw file bytes
    // (source maps and span-based edits keep working on BOM files).
    let mut i = if source.starts_with('\u{feff}') { '\u{feff}'.len_utf8() } else { 0 };

    while i < bytes.len() {
        skip_ws_and_comments(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] != b'<' {
            return Err(err_at(
                path,
                format!("unexpected content at byte {i}; expected a SFC block tag"),
                i,
                i + 1,
            ));
        }

        let tag_start = i;
        i += 1;
        let name_start = i;
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
            i += 1;
        }
        let name = std::str::from_utf8(&bytes[name_start..i]).unwrap_or("");

        // read rest of opening tag
        let mut attrs = String::new();
        while i < bytes.len() && bytes[i] != b'>' {
            attrs.push(bytes[i] as char);
            i += 1;
        }
        if i >= bytes.len() {
            return Err(err_at(
                path,
                format!("unclosed tag starting at byte {tag_start}"),
                tag_start,
                tag_start + 1,
            ));
        }
        i += 1; // '>'
        let open_end = i;
        let content_start = i;

        let self_closing = attrs.trim_end().ends_with('/');
        if self_closing {
            attrs = attrs.trim_end().trim_end_matches('/').to_string();
        }

        let (role, close) = match name {
            "router" => (BlockRole::Router, "</router>"),
            "meta" => (BlockRole::Meta, "</meta>"),
            "template" => (BlockRole::Template, "</template>"),
            "style" => (BlockRole::Style, "</style>"),
            "script" => {
                let attrs_l = attrs.to_ascii_lowercase();
                if attrs_l.split_whitespace().any(|a| a == "client") {
                    (BlockRole::Client, "</script>")
                } else if attrs_l.split_whitespace().any(|a| a == "server") {
                    (BlockRole::Server, "</script>")
                } else {
                    (BlockRole::BareScript, "</script>")
                }
            }
            other => {
                return Err(err_at(
                    path,
                    format!("unknown SFC tag `<{other}>`"),
                    tag_start,
                    open_end,
                ));
            }
        };

        if self_closing && !matches!(role, BlockRole::Router | BlockRole::Meta) {
            return Err(err_at(
                path,
                format!("self-closing `<{name} />` is only allowed for `<router>` / `<meta>`"),
                tag_start,
                open_end,
            ));
        }

        let (content, content_start) = if self_closing {
            (String::new(), content_start)
        } else {
            // `<template>` nests (slot fillers, fragment roots), so its closing tag must be
            // depth-matched instead of taking the first `</template>` in the body.
            let found = if matches!(role, BlockRole::Template) {
                find_template_close(source, content_start)
            } else {
                source[content_start..].find(close).map(|rel| content_start + rel)
            };
            let Some(content_end) = found else {
                return Err(err_at(
                    path,
                    format!("missing closing `{close}`"),
                    tag_start,
                    open_end,
                ));
            };
            let content = source[content_start..content_end].to_string();
            i = content_end + close.len();
            (content, content_start)
        };

        let lang = if matches!(
            role,
            BlockRole::Style
                | BlockRole::Router
                | BlockRole::Meta
                | BlockRole::Client
                | BlockRole::Server
                | BlockRole::BareScript
        ) {
            parse_lang_attr(&attrs)
        } else {
            None
        };

        blocks.push(RawBlock { role, content, content_start, lang, attrs, tag_start, open_end });
    }

    Ok(blocks)
}

/// Byte offset of the `</template>` closing the SFC template block whose body starts at
/// `content_start`.
///
/// Nested `<template>` elements (slot fillers, fragment roots) are depth-matched. Comments and
/// quoted attribute values are skipped so a `</template>` inside either is not mistaken for the
/// block close.
fn find_template_close(source: &str, content_start: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = content_start;
    let mut depth = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if source[i..].starts_with("<!--") {
            i = i + 4 + source[i + 4..].find("-->")? + 3;
            continue;
        }
        let closing = source[i..].starts_with("</");
        let name_start = if closing { i + 2 } else { i + 1 };
        let name_end = tag_name_end(bytes, name_start);
        if name_end == name_start {
            i += 1;
            continue;
        }
        let is_template = &source[name_start..name_end] == "template";
        if closing {
            if is_template {
                if depth == 0 {
                    return Some(i);
                }
                depth -= 1;
            }
            i = name_end;
            continue;
        }
        let tag_end = tag_end_after_attrs(source, name_end)?;
        if is_template && !source[name_end..tag_end].trim_end().ends_with('/') {
            depth += 1;
        }
        i = tag_end;
    }
    None
}

/// Index just past the tag name starting at `from`.
fn tag_name_end(bytes: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
    }
    i
}

/// Index just past the `>` that closes the tag whose attributes start at `from`.
fn tag_end_after_attrs(source: &str, from: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = from;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i + 1),
            None => {}
        }
        i += 1;
    }
    None
}

/// Map [`SfcError`] to a catalog-backed `vmz::sfc::parse_failed` diagnostic.
pub fn diagnostic_sfc_parse_failed(
    path: impl AsRef<Path>,
    err: &SfcError,
) -> crate::diagnostic::ReportedDiagnostic {
    use crate::diagnostic::ReportedDiagnostic;
    use vmz_protocol::SourceSpan;

    let path = path.as_ref();
    let mut row = ReportedDiagnostic::error(path, "vmz::sfc::parse_failed")
        .with_arg("detail", err.to_string());
    if let Some((start, end)) = err.absolute_span() {
        row = row.with_source_span(SourceSpan {
            path: path.to_string_lossy().into_owned(),
            start,
            end,
        });
    }
    row
}

fn parse_lang_attr(attrs: &str) -> Option<String> {
    parse_attr_value(attrs, "lang")
}

/// Read `name="value"` / `name='value'` from an HTML-like attribute list.
pub fn parse_attr_value(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let key = name.to_ascii_lowercase();
    let mut search = 0;
    while let Some(rel) = lower[search..].find(&key) {
        let idx = search + rel;
        let before_ok = idx == 0 || lower.as_bytes()[idx - 1].is_ascii_whitespace();
        let after = idx + key.len();
        let after_ok = after >= lower.len()
            || lower.as_bytes()[after].is_ascii_whitespace()
            || lower.as_bytes()[after] == b'=';
        if before_ok && after_ok {
            let rest = attrs[after..].trim_start();
            let rest = rest.strip_prefix('=')?.trim_start();
            if let Some(r) = rest.strip_prefix('"') {
                let end = r.find('"')?;
                return Some(r[..end].to_string());
            }
            if let Some(r) = rest.strip_prefix('\'') {
                let end = r.find('\'')?;
                return Some(r[..end].to_string());
            }
            let end = rest
                .find(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
                .unwrap_or(rest.len());
            let v = rest[..end].trim();
            if !v.is_empty() {
                return Some(v.to_string());
            }
            return None;
        }
        search = idx + 1;
    }
    None
}

fn skip_ws_and_comments(bytes: &[u8], i: &mut usize) {
    loop {
        while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
            *i += 1;
        }
        if *i + 3 < bytes.len() && &bytes[*i..*i + 4] == b"<!--" {
            *i += 4;
            while *i + 2 < bytes.len() && &bytes[*i..*i + 3] != b"-->" {
                *i += 1;
            }
            if *i + 2 < bytes.len() {
                *i += 3;
            }
            continue;
        }
        break;
    }
}

fn err(path: &Path, message: impl Into<String>) -> SfcError {
    err_at(path, message, 0, 0)
}

fn err_at(path: &Path, message: impl Into<String>, start: usize, end: usize) -> SfcError {
    SfcError::Invalid {
        path: path.to_path_buf(),
        message: message.into(),
        span_start: start as u32,
        span_end: end as u32,
    }
}
