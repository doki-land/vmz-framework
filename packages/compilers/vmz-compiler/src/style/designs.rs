//! Style Theme - first-class, language-agnostic design model under `/designs`.
//!
//! `tokens/` + `themes/` are one Theme: default table + named overlays.
//! SCSS / TW / CSS vars are projections of the same model, not parallel truths.

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use data_model::{DataValue as Value, FromData, ToData};

use crate::diagnostic::ReportedDiagnostic;

/// Stable theme identity (`default`, `dark`, ...).
pub type ThemeId = String;

/// Built-in default [`ThemeId`] when `theme.json` omits `default`.
pub const DEFAULT_THEME_ID: &str = "default";
/// Built-in HTML activation attribute when `theme.json` omits `activationAttr`.
pub const DEFAULT_ACTIVATION_ATTR: &str = "data-theme";

/// One leaf in the theme key space: `["colors","action"]` -> concrete CSS value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleTokenLeaf {
    /// Nested key path segments under the theme namespace.
    pub path: Vec<String>,
    /// Concrete CSS value for this leaf (color, length, ...).
    pub value: String,
}

/// Back-compat alias (same leaf type).
pub type DesignTokenEntry = StyleTokenLeaf;

/// One named table (default or overlay).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleThemeTable {
    /// Theme id for this table (`default`, `dark`, ...).
    pub id: ThemeId,
    /// Flat leaf entries belonging to this table.
    pub entries: Vec<StyleTokenLeaf>,
}

/// Unified Style Theme owned by style core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleTheme {
    /// Theme id used as the base table when no overlay wins.
    pub default_id: ThemeId,
    /// Document/host activation attribute (first slice: `data-theme`).
    pub activation_attr: String,
    /// OS preference -> ThemeId (e.g. `dark` -> `dark`).
    pub prefers_color_scheme: BTreeMap<String, ThemeId>,
    /// Always includes the default table when tokens exist; overlays follow.
    pub tables: Vec<StyleThemeTable>,
}

impl Default for StyleTheme {
    fn default() -> Self {
        Self {
            default_id: DEFAULT_THEME_ID.to_string(),
            activation_attr: DEFAULT_ACTIVATION_ATTR.to_string(),
            prefers_color_scheme: BTreeMap::new(),
            tables: Vec::new(),
        }
    }
}

impl StyleTheme {
    /// True when every table has an empty leaf list.
    pub fn is_empty(&self) -> bool {
        self.tables.iter().all(|t| t.entries.is_empty())
    }

    /// Sorted unique theme ids; falls back to [`Self::default_id`] when empty.
    pub fn theme_ids(&self) -> Vec<ThemeId> {
        let mut ids: Vec<_> = self.tables.iter().map(|t| t.id.clone()).collect();
        ids.sort();
        ids.dedup();
        if ids.is_empty() {
            ids.push(self.default_id.clone());
        }
        ids
    }

    /// Borrow the table with the given id, if present.
    pub fn table(&self, id: &str) -> Option<&StyleThemeTable> {
        self.tables.iter().find(|t| t.id == id)
    }

    /// Merge default table with overlay `id` (overlay wins on same key path).
    pub fn resolve(&self, id: &str) -> Vec<StyleTokenLeaf> {
        let mut map: BTreeMap<String, StyleTokenLeaf> = BTreeMap::new();
        if let Some(base) = self.table(&self.default_id) {
            for e in &base.entries {
                map.insert(e.path.join("\0"), e.clone());
            }
        }
        if id != self.default_id {
            if let Some(over) = self.table(id) {
                for e in &over.entries {
                    map.insert(e.path.join("\0"), e.clone());
                }
            }
        }
        map.into_values().collect()
    }

    /// Engine projection: same keys, values rewritten to `var(--vmz-...)` so runtime
    /// theme activation (CSS) applies to TW utilities and SCSS alike.
    pub fn project_var_refs(&self, id: &str) -> Vec<StyleTokenLeaf> {
        self.resolve(id)
            .into_iter()
            .map(|e| StyleTokenLeaf {
                value: format!("var({})", css_var_name(&e.path)),
                path: e.path,
            })
            .collect()
    }

    /// Exact CSS custom-property names owned by this theme (`--vmz-...`).
    pub fn known_css_vars(&self) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for table in &self.tables {
            for e in &table.entries {
                set.insert(css_var_name(&e.path));
            }
        }
        set
    }

    /// True when `name` is a CSS custom property owned by any table leaf.
    pub fn has_css_var(&self, name: &str) -> bool {
        let name = name.trim();
        self.tables.iter().flat_map(|t| t.entries.iter()).any(|e| css_var_name(&e.path) == name)
    }

    /// Leaf keys under a namespace (e.g. `colors` -> `action`, `action-hover`).
    pub fn known_ns_keys(&self, ns: &str) -> BTreeSet<String> {
        let mut set = BTreeSet::new();
        for table in &self.tables {
            for e in &table.entries {
                if e.path.first().map(|s| s.as_str()) != Some(ns) || e.path.len() < 2 {
                    continue;
                }
                set.insert(e.path[1..].join("-"));
            }
        }
        set
    }

    /// True when namespace `ns` owns leaf key `key` in any table.
    pub fn has_ns_key(&self, ns: &str, key: &str) -> bool {
        self.known_ns_keys(ns).contains(key)
    }

    /// Deployment / report slice without leaf values.
    pub fn summary(&self) -> StyleThemeSummary {
        StyleThemeSummary {
            default_theme_id: self.default_id.clone(),
            theme_ids: self.theme_ids(),
            activation_attr: self.activation_attr.clone(),
            prefers_color_scheme: self.prefers_color_scheme.clone(),
            content_hash: self.content_hash(),
        }
    }

    /// Stable hash over default id, activation attr, prefers map, and all table leaves.
    pub fn content_hash(&self) -> String {
        let mut buf = String::new();
        buf.push_str(&self.default_id);
        buf.push('\n');
        buf.push_str(&self.activation_attr);
        buf.push('\n');
        for (scheme, id) in &self.prefers_color_scheme {
            buf.push_str(scheme);
            buf.push('=');
            buf.push_str(id);
            buf.push('\n');
        }
        let mut tables = self.tables.clone();
        tables.sort_by(|a, b| a.id.cmp(&b.id));
        for table in &tables {
            buf.push_str(&table.id);
            buf.push('\n');
            let mut entries = table.entries.clone();
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            for e in &entries {
                buf.push_str(&e.path.join("."));
                buf.push('=');
                buf.push_str(&e.value);
                buf.push('\n');
            }
        }
        crate::plugin::sha256_hex_bytes(buf.as_bytes())
    }
}

/// Deployment / report slice (no leaf values).
#[derive(Debug, Clone, PartialEq, Eq, Default, ToData, FromData)]
#[serde(rename_all = "camelCase")]
pub struct StyleThemeSummary {
    /// Default ThemeId when no explicit activation wins.
    pub default_theme_id: ThemeId,
    /// Declared ThemeIds in activation order.
    pub theme_ids: Vec<ThemeId>,
    /// HTML attribute used to activate a ThemeId (default `data-theme`).
    pub activation_attr: String,
    /// OS `prefers-color-scheme` -> ThemeId map.
    pub prefers_color_scheme: BTreeMap<String, ThemeId>,
    /// Content hash of the Style Theme tables.
    pub content_hash: String,
}

/// `/designs` inventory: Style Theme + styles entry contract.
#[derive(Debug, Clone, Default)]
pub struct DesignsBundle {
    /// Absolute path to the project's `designs/` directory.
    pub root: PathBuf,
    /// True when `designs/` is absent (callers treat theme as empty).
    pub missing: bool,
    /// Unified Style Theme loaded from tokens + theme overlays.
    pub theme: StyleTheme,
    /// Preferred global style entry under `designs/styles` (`index.scss` / ...).
    pub style_entry: Option<PathBuf>,
    /// All `.scss` / `.sass` / `.css` files under `designs/styles`.
    pub style_files: Vec<PathBuf>,
    /// Load-time diagnostics (invalid JSON, colliding theme ids, ...).
    pub diagnostics: Vec<ReportedDiagnostic>,
}

/// Legacy accessor used by older call sites.
impl DesignsBundle {
    /// Leaves of the default theme table (empty slice when missing).
    pub fn tokens(&self) -> &[StyleTokenLeaf] {
        self.theme.table(&self.theme.default_id).map(|t| t.entries.as_slice()).unwrap_or(&[])
    }
}

/// Load `/designs` into a unified [`StyleTheme`] + styles inventory.
pub fn load_designs(project_root: &Path) -> DesignsBundle {
    let root = project_root.join("designs");
    if !root.is_dir() {
        return DesignsBundle { root, missing: true, ..Default::default() };
    }

    let mut diagnostics = Vec::new();
    let (default_id, activation_attr, prefers_color_scheme) =
        load_theme_meta(&root.join("theme.json"), &mut diagnostics);

    let mut default_entries = Vec::new();
    for path in list_json(&root.join("tokens")) {
        match load_flat_json(&path) {
            Ok(entries) => default_entries.extend(entries),
            Err(msg) => diagnostics.push(
                ReportedDiagnostic::error(&path, "vmz::style::token_json_invalid")
                    .with_arg("detail", msg),
            ),
        }
    }

    let mut tables = Vec::new();
    tables.push(StyleThemeTable { id: default_id.clone(), entries: default_entries });

    for path in list_json(&root.join("themes")) {
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("theme").to_string();
        if id == default_id {
            diagnostics.push(
                ReportedDiagnostic::warning(&path, "vmz::style::theme_id_collision")
                    .with_arg("id", id.clone()),
            );
        }
        match load_flat_json(&path) {
            Ok(entries) => {
                if let Some(existing) = tables.iter_mut().find(|t| t.id == id) {
                    existing.entries.extend(entries);
                } else {
                    tables.push(StyleThemeTable { id, entries });
                }
            }
            Err(msg) => diagnostics.push(
                ReportedDiagnostic::error(&path, "vmz::style::token_json_invalid")
                    .with_arg("detail", msg),
            ),
        }
    }

    let styles_dir = root.join("styles");
    let style_files = list_style_files(&styles_dir);
    let style_entry = ["index.scss", "index.sass", "index.css"]
        .into_iter()
        .map(|n| styles_dir.join(n))
        .find(|p| p.is_file());

    DesignsBundle {
        root,
        missing: false,
        theme: StyleTheme { default_id, activation_attr, prefers_color_scheme, tables },
        style_entry,
        style_files,
        diagnostics,
    }
}

/// Optional `designs/theme.json`:
/// Author `theme.json` shape under `/designs`.
#[derive(Debug, Clone, FromData)]
#[serde(rename_all = "camelCase")]
struct ThemeMetaFile {
    #[serde(default)]
    default: Option<String>,
    #[serde(default)]
    activation_attr: Option<String>,
    #[serde(default)]
    prefers_color_scheme: BTreeMap<String, String>,
}

/// `{ "default": "default", "activationAttr": "data-theme", "prefersColorScheme": { "dark": "dark" } }`.
fn load_theme_meta(
    path: &Path,
    diagnostics: &mut Vec<ReportedDiagnostic>,
) -> (ThemeId, String, BTreeMap<String, ThemeId>) {
    let default_id = DEFAULT_THEME_ID.to_string();
    let activation = DEFAULT_ACTIVATION_ATTR.to_string();
    let prefers = BTreeMap::new();
    if !path.is_file() {
        return (default_id, activation, prefers);
    }
    let Ok(text) = std::fs::read_to_string(path) else {
        diagnostics.push(ReportedDiagnostic::warning(path, "vmz::style::theme_json_unreadable"));
        return (default_id, activation, prefers);
    };
    let Ok(meta) = data_text_json::data::parse_data(&text)
        .and_then(|value| <ThemeMetaFile as FromData>::from_data(&value))
    else {
        diagnostics.push(ReportedDiagnostic::error(path, "vmz::style::theme_json_invalid"));
        return (default_id, activation, prefers);
    };
    let id = meta.default.filter(|s| !s.is_empty()).unwrap_or_else(|| DEFAULT_THEME_ID.to_string());
    let attr = meta
        .activation_attr
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_ACTIVATION_ATTR.to_string());
    let mut prefers_map = BTreeMap::new();
    for (scheme, tid) in meta.prefers_color_scheme {
        if tid.trim().is_empty() {
            diagnostics.push(
                ReportedDiagnostic::warning(path, "vmz::style::prefers_scheme_empty")
                    .with_arg("scheme", scheme),
            );
        } else {
            prefers_map.insert(scheme, tid);
        }
    }
    (id, attr, prefers_map)
}

/// Emit CSS custom properties for the whole Style Theme.
///
/// Order: `:root` default, then `@media (prefers-color-scheme: ...)`, then
/// `[activationAttr]` (explicit attribute wins over OS preference).
/// Printing is delegated to [`vmz_generator::emit_theme_css`].
pub fn emit_style_theme_css(theme: &StyleTheme) -> String {
    if theme.is_empty() {
        return String::new();
    }
    let attr = &theme.activation_attr;
    let mut rules = Vec::new();

    fn decls_from(entries: &[StyleTokenLeaf]) -> Vec<vmz_generator::ThemeDecl> {
        entries
            .iter()
            .map(|t| vmz_generator::ThemeDecl {
                property: css_var_name(&t.path),
                value: t.value.clone(),
            })
            .collect()
    }

    if let Some(base) = theme.table(&theme.default_id) {
        let decls = decls_from(&base.entries);
        if !decls.is_empty() {
            rules.push(vmz_generator::ThemeRule::Block { selector: ":root".into(), decls });
        }
    }

    for (scheme, theme_id) in &theme.prefers_color_scheme {
        let resolved = theme.resolve(theme_id);
        let decls = decls_from(&resolved);
        if decls.is_empty() {
            continue;
        }
        rules.push(vmz_generator::ThemeRule::PrefersColorScheme {
            scheme: scheme.clone(),
            nested: vec![vmz_generator::ThemeRule::Block { selector: ":root".into(), decls }],
        });
    }

    // Explicit activation (including default) so cookie/toggle can override OS preference.
    for id in theme.theme_ids() {
        let resolved = theme.resolve(&id);
        let decls = decls_from(&resolved);
        if decls.is_empty() {
            continue;
        }
        rules.push(vmz_generator::ThemeRule::Block {
            selector: vmz_generator::theme_attr_selector(attr, &id),
            decls,
        });
    }
    vmz_generator::emit_theme_css(&rules)
}

/// Back-compat wrapper around [`emit_style_theme_css`] for a loaded bundle.
pub fn emit_designs_css(bundle: &DesignsBundle) -> String {
    emit_style_theme_css(&bundle.theme)
}

/// Map a theme leaf path to its `--vmz-...` CSS custom-property name.
pub fn css_var_name(path: &[String]) -> String {
    vmz_generator::css_var_name(path)
}

fn load_flat_json(path: &Path) -> Result<Vec<StyleTokenLeaf>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("read: {e}"))?;
    let value: Value = data_text_json::data::parse_data(&text).map_err(|e| format!("json: {e}"))?;

    if let Some(arr) = value.get("entries").and_then(|v| v.as_array()) {
        let mut out = Vec::new();
        for item in arr {
            let path_segs = item
                .get("key")
                .and_then(|key| key.get("path"))
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>()
                })
                .unwrap_or_default();
            if path_segs.is_empty() {
                continue;
            }
            let css = theme_value_to_css(item.get("value")).ok_or_else(|| {
                format!("unsupported native theme value for {}", path_segs.join("."))
            })?;
            out.push(StyleTokenLeaf { path: path_segs, value: css });
        }
        return Ok(out);
    }

    let obj = value.as_object().ok_or_else(|| "expected object root".to_string())?;
    let mut out = Vec::new();
    for (ns, ns_val) in obj.iter() {
        let Some(map) = ns_val.as_object() else {
            continue;
        };
        for (token, raw) in map.iter() {
            let css =
                value_to_css(raw).ok_or_else(|| format!("unsupported value for `{ns}.{token}`"))?;
            out.push(StyleTokenLeaf {
                path: vec![ns.to_owned(), token.to_owned()],
                value: css,
            });
        }
    }
    Ok(out)
}

fn value_to_css(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Integer(n) => Some(n.to_string()),
        Value::Unsigned(n) => Some(n.to_string()),
        Value::Float(n) => Some(format!("{n:?}")),
        _ => None,
    }
}

fn theme_value_to_css(v: Option<&Value>) -> Option<String> {
    let v = v?;
    if let Some(s) = v.as_str() {
        return Some(s.to_string());
    }
    if let Some(css) = v.get("data").and_then(|data| data.get("css")).and_then(|x| x.as_str()) {
        return Some(css.to_string());
    }
    if let Some(s) = v.get("data").and_then(|x| x.as_str()) {
        return Some(s.to_string());
    }
    None
}

fn list_json(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("json") {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn list_style_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for ent in rd.flatten() {
        let p = ent.path();
        if let Some("scss" | "sass" | "css") = p.extension().and_then(|e| e.to_str()) {
            out.push(p)
        }
    }
    out.sort();
    out
}
