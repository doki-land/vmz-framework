//! Resolve EditorConfig for a `.vmz` path into formatter envelope settings.
//!
//! In-tree resolver over the EditorConfig subset the formatter consumes:
//! upward hierarchy with `root = true`, section globs, later/closer precedence
//! and `unset` resets. No external EditorConfig parser dependency.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use data_text_typescript::formatter::FormatOptions;

/// Resolved EditorConfig (+ defaults) for one file.
#[derive(Debug, Clone)]
pub struct EditorSettings {
    /// Indent with tabs when true; spaces otherwise.
    pub use_tabs: bool,
    /// Spaces per indent level (or visual width when tabs).
    pub indent_width: u8,
    /// Preferred print width when EditorConfig sets `max_line_length`.
    pub line_width: Option<u16>,
    /// Output line ending for the whole SFC.
    pub end_of_line: EndOfLine,
    /// Whether the file must end with a newline.
    pub insert_final_newline: bool,
    /// Strip trailing whitespace on envelope lines (template / data / non-TS).
    pub trim_trailing_whitespace: bool,
}

/// Line ending style from EditorConfig `end_of_line`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndOfLine {
    /// `\n`
    Lf,
    /// `\r\n`
    Crlf,
    /// `\r`
    Cr,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            use_tabs: false,
            indent_width: 2,
            line_width: None,
            end_of_line: EndOfLine::Lf,
            insert_final_newline: true,
            trim_trailing_whitespace: true,
        }
    }
}

impl EditorSettings {
    /// Indent string for one level of template / data-block envelope.
    pub fn indent_unit(&self) -> String {
        if self.use_tabs { "\t".to_string() } else { " ".repeat(usize::from(self.indent_width)) }
    }

    /// Line break sequence for SFC assembly.
    pub fn newline(&self) -> &'static str {
        match self.end_of_line {
            EndOfLine::Lf => "\n",
            EndOfLine::Crlf => "\r\n",
            EndOfLine::Cr => "\r",
        }
    }

    /// Map into `data.text` `FormatOptions` for the JS/TS workspace path.
    pub fn format_options(&self) -> FormatOptions {
        FormatOptions {
            indent_width: self.indent_width,
            line_width: self.line_width.map(usize::from).unwrap_or(144),
            type_erasure: false,
            quote_style: data_text_typescript::formatter::QuoteStyle::Preserve,
        }
    }
}

/// Resolve EditorConfig for `path` (must be a file path). Falls back to defaults on error.
pub fn resolve_for_path(path: &Path) -> EditorSettings {
    let Ok(canon) = path.canonicalize().or_else(|_| {
        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        parent.canonicalize().map(|p| p.join(path.file_name().unwrap_or_default()))
    }) else {
        return EditorSettings::default();
    };
    let Some(file_name) = canon.file_name().and_then(|name| name.to_str()) else {
        return EditorSettings::default();
    };

    // Collect `.editorconfig` files from the file directory upward.
    let mut chain: Vec<(PathBuf, String)> = Vec::new();
    let mut dir = canon.parent().map(Path::to_path_buf);
    while let Some(current) = dir {
        let config_path = current.join(".editorconfig");
        if config_path.is_file() {
            if let Ok(content) = std::fs::read_to_string(&config_path) {
                let is_root = root_flag(&content);
                chain.push((current.clone(), content));
                if is_root {
                    break;
                }
            }
        }
        dir = current.parent().map(Path::to_path_buf);
    }
    chain.reverse();

    let mut merged: HashMap<String, String> = HashMap::new();
    for (base, content) in chain {
        let rel = canon
            .strip_prefix(&base)
            .ok()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|| file_name.to_string());
        apply_config_file(&content, &rel, file_name, &mut merged);
    }

    let mut settings = EditorSettings::default();
    apply_map(&mut settings, &merged);
    settings
}

fn root_flag(content: &str) -> bool {
    for raw in content.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            if key.trim().eq_ignore_ascii_case("root") && value.trim().eq_ignore_ascii_case("true") {
                return true;
            }
        }
    }
    false
}

fn strip_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'#' || byte == b';' {
            let at_start = raw[..index].trim().is_empty();
            let after_space = index > 0 && matches!(bytes[index - 1], b' ' | b'\t');
            if at_start || after_space {
                return &raw[..index];
            }
        }
    }
    raw
}

fn apply_config_file(content: &str, rel_path: &str, file_name: &str, merged: &mut HashMap<String, String>) {
    let mut active = false;
    for raw in content.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let pattern = line[1..line.len() - 1].trim();
            active = glob_matches(pattern, rel_path, file_name);
            continue;
        }
        if !active {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if key.is_empty() || value.is_empty() {
            continue;
        }
        if value.eq_ignore_ascii_case("unset") {
            merged.remove(&key);
        } else {
            merged.insert(key, value.to_string());
        }
    }
}

fn apply_map(settings: &mut EditorSettings, map: &HashMap<String, String>) {
    if let Some(val) = map.get("indent_style") {
        settings.use_tabs = val.eq_ignore_ascii_case("tab");
    }
    if let Some(val) = map.get("indent_size") {
        if val.eq_ignore_ascii_case("tab") {
            settings.use_tabs = true;
        } else if let Ok(n) = val.parse::<u8>() {
            settings.indent_width = n.clamp(1, 16);
        }
    }
    if let Some(val) = map.get("tab_width")
        && let Ok(n) = val.parse::<u8>()
    {
        settings.indent_width = n.clamp(1, 16);
    }
    if let Some(val) = map.get("max_line_length")
        && !val.eq_ignore_ascii_case("off")
        && let Ok(n) = val.parse::<u16>()
    {
        settings.line_width = Some(n.clamp(20, 1000));
    }
    if let Some(val) = map.get("end_of_line") {
        settings.end_of_line = match val.to_ascii_lowercase().as_str() {
            "crlf" => EndOfLine::Crlf,
            "cr" => EndOfLine::Cr,
            _ => EndOfLine::Lf,
        };
    }
    if let Some(val) = map.get("insert_final_newline") {
        settings.insert_final_newline = val.eq_ignore_ascii_case("true");
    }
    if let Some(val) = map.get("trim_trailing_whitespace") {
        settings.trim_trailing_whitespace = val.eq_ignore_ascii_case("true");
    }
}

fn glob_matches(pattern: &str, rel_path: &str, file_name: &str) -> bool {
    let mut pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    // Leading slash anchors to the config directory; without a slash the
    // pattern matches the basename at any depth (EditorConfig spec).
    let anchored = pattern.starts_with('/');
    if anchored {
        pattern = &pattern[1..];
    }
    let target = if !anchored && !pattern.contains('/') {
        file_name
    } else {
        rel_path
    };
    let mut alternatives = Vec::new();
    expand_braces(pattern, &mut alternatives, 0);
    if alternatives.is_empty() {
        alternatives.push(pattern.to_string());
    }
    alternatives.iter().any(|candidate| glob_match(candidate, target))
}

fn expand_braces(pattern: &str, out: &mut Vec<String>, depth: usize) {
    if depth > 6 || out.len() > 128 {
        return;
    }
    let Some(open) = pattern.find('{') else {
        out.push(pattern.to_string());
        return;
    };
    let Some(close_rel) = pattern[open + 1..].find('}') else {
        out.push(pattern.to_string());
        return;
    };
    let close = open + 1 + close_rel;
    let prefix = &pattern[..open];
    let body = &pattern[open + 1..close];
    let suffix = &pattern[close + 1..];

    if let Some((start, end)) = body.split_once("..") {
        if let (Ok(start), Ok(end)) = (start.trim().parse::<i64>(), end.trim().parse::<i64>()) {
            let step = if start <= end { 1 } else { -1 };
            let mut value = start;
            let mut expanded = 0;
            while expanded < 1000 {
                let candidate = format!("{prefix}{value}{suffix}");
                expand_braces(&candidate, out, depth + 1);
                if value == end {
                    break;
                }
                value += step;
                expanded += 1;
            }
            return;
        }
    }
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut nested = 0usize;
    for ch in body.chars() {
        match ch {
            '{' => {
                nested += 1;
                current.push(ch);
            }
            '}' => {
                nested = nested.saturating_sub(1);
                current.push(ch);
            }
            ',' if nested == 0 => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(ch),
        }
    }
    parts.push(current);
    for part in parts {
        let candidate = format!("{prefix}{part}{suffix}");
        expand_braces(&candidate, out, depth + 1);
    }
}

fn glob_match(pattern: &str, path: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let path: Vec<char> = path.chars().collect();
    let mut failed: HashSet<(usize, usize)> = HashSet::new();
    match_here(&pattern, &path, 0, 0, &mut failed)
}

fn match_here(
    pattern: &[char],
    path: &[char],
    pi: usize,
    si: usize,
    failed: &mut HashSet<(usize, usize)>,
) -> bool {
    if pi == pattern.len() {
        return si == path.len();
    }
    if !failed.insert((pi, si)) {
        return false;
    }
    let result = match pattern[pi] {
        '*' => {
            let double = pi + 1 < pattern.len() && pattern[pi + 1] == '*';
            if double {
                // `**` spans path separators; `**/` may also match zero directories.
                let next = pi + 2;
                if next < pattern.len() && pattern[next] == '/' {
                    if match_here(pattern, path, next + 1, si, failed) {
                        return true;
                    }
                }
                if match_here(pattern, path, next, si, failed) {
                    return true;
                }
                if si < path.len() && match_here(pattern, path, pi, si + 1, failed) {
                    return true;
                }
                false
            } else {
                if match_here(pattern, path, pi + 1, si, failed) {
                    return true;
                }
                si < path.len()
                    && path[si] != '/'
                    && match_here(pattern, path, pi, si + 1, failed)
            }
        }
        '?' => {
            si < path.len() && path[si] != '/' && match_here(pattern, path, pi + 1, si + 1, failed)
        }
        '[' => {
            let Some(close) = pattern[pi + 1..].iter().position(|&c| c == ']').map(|rel| pi + 1 + rel)
            else {
                return si < path.len()
                    && path[si] == '['
                    && match_here(pattern, path, pi + 1, si + 1, failed);
            };
            if si >= path.len() || path[si] == '/' {
                return false;
            }
            let mut negated = false;
            let mut cursor = pi + 1;
            if cursor < close && (pattern[cursor] == '!' || pattern[cursor] == '^') {
                negated = true;
                cursor += 1;
            }
            let mut matched = false;
            while cursor < close {
                if cursor + 2 < close && pattern[cursor + 1] == '-' {
                    if path[si] >= pattern[cursor] && path[si] <= pattern[cursor + 2] {
                        matched = true;
                    }
                    cursor += 3;
                } else {
                    if path[si] == pattern[cursor] {
                        matched = true;
                    }
                    cursor += 1;
                }
            }
            (matched != negated) && match_here(pattern, path, close + 1, si + 1, failed)
        }
        '\\' if pi + 1 < pattern.len() => {
            si < path.len()
                && path[si] == pattern[pi + 1]
                && match_here(pattern, path, pi + 2, si + 1, failed)
        }
        literal => {
            si < path.len() && path[si] == literal && match_here(pattern, path, pi + 1, si + 1, failed)
        }
    };
    if !result {
        failed.insert((pi, si));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{EditorSettings, apply_map, glob_matches};
    use std::collections::HashMap;

    #[test]
    fn glob_matching_follows_editorconfig_section_rules() {
        assert!(glob_matches("*", "src/pages/index.vmz", "index.vmz"));
        assert!(glob_matches("*.vmz", "deep/dir/Comp.vmz", "Comp.vmz"));
        assert!(!glob_matches("*.vmz", "deep/Comp.ts", "Comp.ts"));
        assert!(glob_matches("src/**/*.vmz", "src/A.vmz", "A.vmz"));
        assert!(glob_matches("src/**/*.vmz", "src/pages/A.vmz", "A.vmz"));
        assert!(glob_matches("**/pages/*", "x/pages/A.vmz", "A.vmz"));
        assert!(glob_matches("/src/*.vmz", "src/A.vmz", "A.vmz"));
        assert!(!glob_matches("/src/*.vmz", "deep/src/A.vmz", "A.vmz"));
        assert!(glob_matches("*.{vmz,mts}", "A.mts", "A.mts"));
        assert!(glob_matches("file{1..3}.vmz", "file2.vmz", "file2.vmz"));
        assert!(!glob_matches("file{1..3}.vmz", "file9.vmz", "file9.vmz"));
        assert!(glob_matches("TARGET[0-9].vmz", "TARGET5.vmz", "TARGET5.vmz"));
        assert!(!glob_matches("TARGET[!0-9].vmz", "TARGET5.vmz", "TARGET5.vmz"));
        assert!(glob_matches("TARGET[!0-9].vmz", "TARGETa.vmz", "TARGETa.vmz"));
    }

    #[test]
    fn unset_removes_lower_precedence_values() {
        let mut map = HashMap::new();
        map.insert("indent_style".to_string(), "tab".to_string());
        let mut settings = EditorSettings::default();
        apply_map(&mut settings, &map);
        assert!(settings.use_tabs);
        map.remove("indent_style");
        let mut reset = EditorSettings::default();
        apply_map(&mut reset, &map);
        assert!(!reset.use_tabs);
    }
}
