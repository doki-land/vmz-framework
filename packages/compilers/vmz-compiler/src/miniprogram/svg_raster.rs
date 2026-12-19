//! SVG → RGBA square PNG rasterizer for WeChat tab icons.
//!
//! In-tree replacement for `resvg` over the SVG authoring subset tab icons use:
//! `svg`/`g` group inheritance, `path` (M/L/H/V/C/S/Q/T/A/Z absolute and
//! relative), `rect` (with rounded corners), `circle`, `ellipse`, `line`,
//! `polyline`, `polygon`; paint `fill`/`stroke`, fill rule, opacities,
//! `transform` (matrix/translate/scale/rotate/skew), colors (`#rgb`, `#rgba`,
//! `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, common named colors, `none`,
//! `currentColor`), and `viewBox` mapping. Rendering uses 4× supersampling for
//! antialiased edges; PNG encoding uses stored (uncompressed) zlib blocks so
//! the encoder stays dependency-free and deterministic.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

const SUPERSAMPLE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Point {
    x: f32,
    y: f32,
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, other: Point) -> Point {
        Point { x: self.x + other.x, y: self.y + other.y }
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, other: Point) -> Point {
        Point { x: self.x - other.x, y: self.y - other.y }
    }
}

impl Point {
    fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
    fn add(self, other: Point) -> Point {
        Point::new(self.x + other.x, self.y + other.y)
    }
    fn sub(self, other: Point) -> Point {
        Point::new(self.x - other.x, self.y - other.y)
    }
    fn scale(self, factor: f32) -> Point {
        Point::new(self.x * factor, self.y * factor)
    }
}

/// Affine transform `[a, b, c, d, e, f]`: x' = a·x + c·y + e, y' = b·x + d·y + f.
#[derive(Clone, Copy, Debug)]
struct Transform {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Transform {
    fn identity() -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
    }
    fn translate(tx: f32, ty: f32) -> Self {
        Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: tx, f: ty }
    }
    fn scale(sx: f32, sy: f32) -> Self {
        Self { a: sx, b: 0.0, c: 0.0, d: sy, e: 0.0, f: 0.0 }
    }
    fn rotate(angle_rad: f32, cx: f32, cy: f32) -> Self {
        let (sin, cos) = angle_rad.sin_cos();
        Self::translate(cx, cy)
            .multiply(&Self { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 })
            .multiply(&Self::translate(-cx, -cy))
    }
    fn multiply(&self, other: &Transform) -> Transform {
        Transform {
            a: self.a * other.a + self.c * other.b,
            b: self.b * other.a + self.d * other.b,
            c: self.a * other.c + self.c * other.d,
            d: self.b * other.c + self.d * other.d,
            e: self.a * other.e + self.c * other.f + self.e,
            f: self.b * other.e + self.d * other.f + self.f,
        }
    }
    fn apply(&self, point: Point) -> Point {
        Point::new(
            self.a * point.x + self.c * point.y + self.e,
            self.b * point.x + self.d * point.y + self.f,
        )
    }
    fn invert(&self) -> Option<Transform> {
        let det = self.a * self.d - self.b * self.c;
        if !det.is_finite() || det.abs() <= f32::EPSILON {
            return None;
        }
        let inv = 1.0 / det;
        Some(Transform {
            a: self.d * inv,
            b: -self.b * inv,
            c: -self.c * inv,
            d: self.a * inv,
            e: (self.c * self.f - self.d * self.e) * inv,
            f: (self.b * self.e - self.a * self.f) * inv,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Paint {
    r: u8,
    g: u8,
    b: u8,
    a: u8,
}

impl Paint {
    fn with_alpha(self, factor: f32) -> Paint {
        Paint { r: self.r, g: self.g, b: self.b, a: (self.a as f32 * factor.clamp(0.0, 1.0)) as u8 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FillRule {
    NonZero,
    EvenOdd,
}

/// Resolved paint source for `fill` / `stroke`.
#[derive(Clone, Debug, PartialEq)]
enum PaintSource {
    Solid(Paint),
    /// Index into `SvgDocument.nodes` for a `linearGradient` / `radialGradient`.
    Gradient(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientUnits {
    ObjectBoundingBox,
    UserSpaceOnUse,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GradientSpread {
    Pad,
    Reflect,
    Repeat,
}

#[derive(Clone, Debug)]
struct GradientStop {
    offset: f32,
    color: Paint,
}

#[derive(Clone, Debug)]
enum GradientKind {
    Linear { x1: f32, y1: f32, x2: f32, y2: f32 },
    Radial { cx: f32, cy: f32, r: f32, fx: f32, fy: f32 },
}

#[derive(Clone, Debug)]
struct Gradient {
    kind: GradientKind,
    units: GradientUnits,
    spread: GradientSpread,
    transform: Transform,
    stops: Vec<GradientStop>,
}

#[derive(Clone, Debug)]
struct Style {
    fill: Option<PaintSource>,
    stroke: Option<PaintSource>,
    stroke_width: f32,
    fill_rule: FillRule,
    opacity: f32,
    fill_opacity: f32,
    stroke_opacity: f32,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            fill: Some(PaintSource::Solid(Paint { r: 0, g: 0, b: 0, a: 255 })),
            stroke: None,
            stroke_width: 1.0,
            fill_rule: FillRule::NonZero,
            opacity: 1.0,
            fill_opacity: 1.0,
            stroke_opacity: 1.0,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Subpath {
    points: Vec<Point>,
    closed: bool,
}

/// Flat element record produced by the XML scanner before nesting.
#[derive(Clone, Debug)]
struct FlatElement {
    name: String,
    attrs: Vec<(String, String)>,
    closing: bool,
    self_closing: bool,
}

/// One element in the SVG tree; children are arena indexes.
#[derive(Clone, Debug)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<usize>,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Parsed SVG tree with id lookup for `<use>`, clip paths, masks and paint servers.
#[derive(Clone, Debug)]
struct SvgDocument {
    nodes: Vec<Node>,
    root: usize,
    ids: HashMap<String, usize>,
}

impl SvgDocument {
    fn resolve_href(&self, raw: &str) -> Result<usize, String> {
        let trimmed = raw.trim();
        let Some(id) = trimmed.strip_prefix('#') else {
            return Err(format!("svg reference must be a local fragment: {raw}"));
        };
        self.ids.get(id).copied().ok_or_else(|| format!("svg reference not found: {raw}"))
    }
}

fn parse_svg_document(source: &str) -> Result<SvgDocument, String> {
    let flat = parse_svg_elements(source)?;
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    let mut root: Option<usize> = None;
    for element in flat {
        if element.closing {
            let Some(&open) = stack.last() else {
                return Err(format!(
                    "svg parse failed: unexpected closing tag </{}>",
                    element.name
                ));
            };
            if nodes[open].name != element.name {
                return Err(format!(
                    "svg parse failed: mismatched closing tag </{}>",
                    element.name
                ));
            }
            stack.pop();
            continue;
        }
        let index = nodes.len();
        nodes.push(Node { name: element.name, attrs: element.attrs, children: Vec::new() });
        if let Some(&parent) = stack.last() {
            nodes[parent].children.push(index);
        } else if root.is_none() {
            root = Some(index);
        }
        if !element.self_closing {
            stack.push(index);
        }
    }
    if let Some(&open) = stack.last() {
        return Err(format!("svg parse failed: unclosed <{}>", nodes[open].name));
    }
    let Some(root) = root else {
        return Err("svg parse failed: missing <svg> root".into());
    };
    let mut ids = HashMap::new();
    for (index, node) in nodes.iter().enumerate() {
        if let Some(id) = node.attr("id") {
            let id = id.trim();
            if !id.is_empty() {
                ids.entry(id.to_string()).or_insert(index);
            }
        }
    }
    Ok(SvgDocument { nodes, root, ids })
}

fn parse_svg_elements(source: &str) -> Result<Vec<FlatElement>, String> {
    let bytes = source.as_bytes();
    let mut pos = 0usize;
    let mut elements = Vec::new();
    while pos < bytes.len() {
        let Some(offset) = source[pos..].find('<') else {
            break;
        };
        pos += offset;
        if source[pos..].starts_with("<!--") {
            let end = source[pos + 4..]
                .find("-->")
                .ok_or_else(|| "svg parse failed: unterminated comment".to_string())?;
            pos = pos + 4 + end + 3;
            continue;
        }
        if source[pos..].starts_with("<![CDATA[") {
            let end = source[pos + 9..]
                .find("]]>")
                .ok_or_else(|| "svg parse failed: unterminated CDATA".to_string())?;
            pos = pos + 9 + end + 3;
            continue;
        }
        if source[pos..].starts_with("<?") || source[pos..].starts_with("<!") {
            let end = source[pos..]
                .find('>')
                .ok_or_else(|| "svg parse failed: unterminated declaration".to_string())?;
            pos += end + 1;
            continue;
        }
        pos += 1; // '<'
        let closing = source[pos..].starts_with('/');
        if closing {
            pos += 1;
        }
        let name_start = pos;
        while pos < bytes.len()
            && !bytes[pos].is_ascii_whitespace()
            && bytes[pos] != b'>'
            && bytes[pos] != b'/'
        {
            pos += 1;
        }
        let raw_name = &source[name_start..pos];
        if raw_name.is_empty() {
            return Err("svg parse failed: empty element name".into());
        }
        let name = raw_name.rsplit(':').next().unwrap_or(raw_name).to_ascii_lowercase();
        let mut attrs = Vec::new();
        let mut self_closing = false;
        loop {
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= bytes.len() {
                return Err("svg parse failed: unterminated tag".into());
            }
            if bytes[pos] == b'>' {
                pos += 1;
                break;
            }
            if bytes[pos] == b'/' {
                self_closing = true;
                pos += 1;
                if pos < bytes.len() && bytes[pos] == b'>' {
                    pos += 1;
                    break;
                }
                continue;
            }
            let key_start = pos;
            while pos < bytes.len()
                && bytes[pos] != b'='
                && !bytes[pos].is_ascii_whitespace()
                && bytes[pos] != b'>'
            {
                pos += 1;
            }
            let key = source[key_start..pos].to_string();
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            if pos >= bytes.len() || bytes[pos] != b'=' {
                continue;
            }
            pos += 1;
            while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
                pos += 1;
            }
            let value = if pos < bytes.len() && (bytes[pos] == b'"' || bytes[pos] == b'\'') {
                let quote = bytes[pos];
                pos += 1;
                let value_start = pos;
                while pos < bytes.len() && bytes[pos] != quote {
                    pos += 1;
                }
                if pos >= bytes.len() {
                    return Err("svg parse failed: unterminated attribute".into());
                }
                let raw = &source[value_start..pos];
                pos += 1;
                decode_entities(raw)
            } else {
                let value_start = pos;
                while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() && bytes[pos] != b'>' {
                    pos += 1;
                }
                decode_entities(&source[value_start..pos])
            };
            attrs.push((key, value));
        }
        if !closing {
            elements.push(FlatElement { name, attrs, closing, self_closing });
        } else {
            elements.push(FlatElement {
                name,
                attrs: Vec::new(),
                closing: true,
                self_closing: false,
            });
        }
    }
    Ok(elements)
}

fn decode_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(index) = rest.find('&') {
        out.push_str(&rest[..index]);
        let tail = &rest[index + 1..];
        if let Some(end) = tail.find(';') {
            let entity = &tail[..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => {
                    entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                }
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                rest = &tail[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = tail;
    }
    out.push_str(rest);
    out
}

fn parse_number(token: &str) -> Option<f32> {
    let trimmed = token.trim().trim_end_matches("px");
    let value = trimmed.parse::<f32>().ok()?;
    value.is_finite().then_some(value)
}

fn parse_numbers(raw: &str) -> Vec<f32> {
    let mut out = Vec::new();
    let bytes = raw.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        while index < bytes.len() && (bytes[index].is_ascii_whitespace() || bytes[index] == b',') {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let start = index;
        if bytes[index] == b'+' || bytes[index] == b'-' {
            index += 1;
        }
        let mut saw_digit = false;
        while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
            saw_digit = true;
            index += 1;
        }
        if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
            index += 1;
            if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
                index += 1;
            }
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
        }
        if !saw_digit {
            index += 1;
            continue;
        }
        if let Some(value) = parse_number(&raw[start..index]) {
            out.push(value);
        }
    }
    out
}

fn parse_color(raw: &str) -> Option<Option<Paint>> {
    let value = raw.trim();
    if value.eq_ignore_ascii_case("none") || value.eq_ignore_ascii_case("transparent") {
        return Some(None);
    }
    if value.eq_ignore_ascii_case("currentColor") {
        return Some(Some(Paint { r: 0, g: 0, b: 0, a: 255 }));
    }
    if let Some(hex) = value.strip_prefix('#') {
        let expanded: String = match hex.len() {
            3 | 4 => hex.chars().flat_map(|ch| [ch, ch]).collect(),
            6 | 8 => hex.to_string(),
            _ => return None,
        };
        let parse = |range: std::ops::Range<usize>| u8::from_str_radix(&expanded[range], 16).ok();
        let r = parse(0..2)?;
        let g = parse(2..4)?;
        let b = parse(4..6)?;
        let a = if expanded.len() == 8 { parse(6..8)? } else { 255 };
        return Some(Some(Paint { r, g, b, a }));
    }
    if let Some(inner) = value.strip_prefix("rgb(").or_else(|| value.strip_prefix("rgba(")) {
        let body = inner.trim_end_matches(')');
        let parts: Vec<&str> = body.split(',').map(str::trim).collect();
        if parts.len() >= 3 {
            let channel = |s: &str| -> Option<u8> {
                if let Some(percent) = s.strip_suffix('%') {
                    let value = percent.trim().parse::<f32>().ok()?;
                    Some(((value.clamp(0.0, 100.0) / 100.0) * 255.0).round() as u8)
                } else {
                    Some(s.parse::<f32>().ok()?.clamp(0.0, 255.0).round() as u8)
                }
            };
            let r = channel(parts[0])?;
            let g = channel(parts[1])?;
            let b = channel(parts[2])?;
            let a = if parts.len() >= 4 {
                let raw_alpha = parts[3].trim();
                if let Some(percent) = raw_alpha.strip_suffix('%') {
                    ((percent.trim().parse::<f32>().ok()?.clamp(0.0, 100.0) / 100.0) * 255.0)
                        .round() as u8
                } else {
                    (raw_alpha.parse::<f32>().ok()?.clamp(0.0, 1.0) * 255.0).round() as u8
                }
            } else {
                255
            };
            return Some(Some(Paint { r, g, b, a }));
        }
    }
    let named = match value.to_ascii_lowercase().as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "cyan" | "aqua" => (0, 255, 255),
        "magenta" | "fuchsia" => (255, 0, 255),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        "maroon" => (128, 0, 0),
        "navy" => (0, 0, 128),
        "olive" => (128, 128, 0),
        "purple" => (128, 0, 128),
        "teal" => (0, 128, 128),
        "orange" => (255, 165, 0),
        _ => return None,
    };
    Some(Some(Paint { r: named.0, g: named.1, b: named.2, a: 255 }))
}

fn parse_transform(raw: &str) -> Transform {
    let mut result = Transform::identity();
    let mut rest = raw.trim();
    while let Some(open) = rest.find('(') {
        let name = rest[..open].trim().to_ascii_lowercase();
        let Some(close) = rest[open + 1..].find(')') else {
            break;
        };
        let args = parse_numbers(&rest[open + 1..open + 1 + close]);
        let local = match name.as_str() {
            "translate" => Transform::translate(
                args.first().copied().unwrap_or(0.0),
                args.get(1).copied().unwrap_or(0.0),
            ),
            "scale" => {
                let sx = args.first().copied().unwrap_or(1.0);
                Transform::scale(sx, args.get(1).copied().unwrap_or(sx))
            }
            "rotate" => Transform::rotate(
                args.first().copied().unwrap_or(0.0).to_radians(),
                args.get(1).copied().unwrap_or(0.0),
                args.get(2).copied().unwrap_or(0.0),
            ),
            "skewx" => {
                let t = args.first().copied().unwrap_or(0.0).to_radians().tan();
                Transform { a: 1.0, b: 0.0, c: t, d: 1.0, e: 0.0, f: 0.0 }
            }
            "skewy" => {
                let t = args.first().copied().unwrap_or(0.0).to_radians().tan();
                Transform { a: 1.0, b: t, c: 0.0, d: 1.0, e: 0.0, f: 0.0 }
            }
            "matrix" if args.len() >= 6 => {
                Transform { a: args[0], b: args[1], c: args[2], d: args[3], e: args[4], f: args[5] }
            }
            _ => Transform::identity(),
        };
        result = result.multiply(&local);
        rest = &rest[open + 1 + close + 1..];
    }
    result
}

/// Presentation value lookup: inline `style` declaration wins over the attribute.
fn style_value<'a>(node: &'a Node, name: &str) -> Option<&'a str> {
    if let Some(raw_style) = node.attr("style") {
        for declaration in raw_style.split(';') {
            if let Some((key, value)) = declaration.split_once(':') {
                if key.trim().eq_ignore_ascii_case(name) {
                    return Some(value.trim());
                }
            }
        }
    }
    node.attr(name)
}

/// Extracts the fragment id from a CSS `url(#id)` reference.
fn parse_url_id(value: &str) -> Option<String> {
    let inner = value.trim().strip_prefix("url(")?.strip_suffix(')')?.trim();
    let inner = inner.trim_matches(|ch| ch == '"' || ch == '\'').trim();
    inner.strip_prefix('#').map(str::to_string)
}

fn apply_paint_attr(
    doc: &SvgDocument,
    inherited: Option<PaintSource>,
    value: &str,
) -> Result<Option<PaintSource>, String> {
    if let Some(id) = parse_url_id(value) {
        let Some(&index) = doc.ids.get(&id) else {
            return Err(format!("svg paint references unknown id: #{id}"));
        };
        let name = doc.nodes[index].name.as_str();
        if name != "lineargradient" && name != "radialgradient" {
            return Err(format!(
                "svg paint reference #{id} is not a supported paint server (<{name}>)"
            ));
        }
        return Ok(Some(PaintSource::Gradient(index)));
    }
    match parse_color(value) {
        Some(paint) => Ok(paint.map(PaintSource::Solid)),
        None => Ok(inherited),
    }
}

fn apply_style(doc: &SvgDocument, style: &Style, node: &Node) -> Result<Style, String> {
    let mut next = style.clone();
    let mut element_opacity = 1.0f32;
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if let Some(raw_style) = node.attr("style") {
        for declaration in raw_style.split(';') {
            if let Some((name, val)) = declaration.split_once(':') {
                pairs.push((name.trim(), val.trim()));
            }
        }
    }
    for (key, value) in &node.attrs {
        if !key.eq_ignore_ascii_case("style") {
            pairs.push((key.as_str(), value.as_str()));
        }
    }
    for (key, value) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "fill" => next.fill = apply_paint_attr(doc, next.fill, value)?,
            "stroke" => next.stroke = apply_paint_attr(doc, next.stroke, value)?,
            "stroke-width" => {
                if let Some(width) = parse_number(value) {
                    next.stroke_width = width.max(0.0);
                }
            }
            "fill-rule" | "clip-rule" => {
                if value.eq_ignore_ascii_case("evenodd") {
                    next.fill_rule = FillRule::EvenOdd;
                } else if value.eq_ignore_ascii_case("nonzero") {
                    next.fill_rule = FillRule::NonZero;
                }
            }
            "fill-opacity" | "stroke-opacity" | "opacity" => {
                if let Some(opacity) = value.trim().trim_end_matches('%').parse::<f32>().ok() {
                    let factor =
                        if value.trim().ends_with('%') { opacity / 100.0 } else { opacity };
                    match key.to_ascii_lowercase().as_str() {
                        "fill-opacity" => next.fill_opacity = factor.clamp(0.0, 1.0),
                        "stroke-opacity" => next.stroke_opacity = factor.clamp(0.0, 1.0),
                        _ => element_opacity = factor.clamp(0.0, 1.0),
                    }
                }
            }
            _ => {}
        }
    }
    let combined_opacity = style.opacity * element_opacity;
    Ok(Style { opacity: combined_opacity, ..next })
}

/// Parses SVG path `d` into flattened subpaths (curves sampled to line segments).
fn parse_path_data(raw: &str) -> Vec<Subpath> {
    let mut subpaths: Vec<Subpath> = Vec::new();
    let mut current = Point::new(0.0, 0.0);
    let mut start = current;
    let mut last_control: Option<Point> = None;
    let mut last_command = ' ';
    let bytes: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut command = ' ';

    let skip = |index: &mut usize, bytes: &[char]| {
        while *index < bytes.len() && (bytes[*index].is_whitespace() || bytes[*index] == ',') {
            *index += 1;
        }
    };
    let read_number = |index: &mut usize, bytes: &[char]| -> Option<f32> {
        skip(index, bytes);
        if *index >= bytes.len() {
            return None;
        }
        if bytes[*index].is_ascii_alphabetic() && bytes[*index] != 'e' && bytes[*index] != 'E' {
            return None;
        }
        let start_index = *index;
        if bytes[*index] == '+' || bytes[*index] == '-' {
            *index += 1;
        }
        let mut saw = false;
        while *index < bytes.len() && (bytes[*index].is_ascii_digit() || bytes[*index] == '.') {
            saw = true;
            *index += 1;
        }
        if *index < bytes.len() && (bytes[*index] == 'e' || bytes[*index] == 'E') {
            *index += 1;
            if *index < bytes.len() && (bytes[*index] == '+' || bytes[*index] == '-') {
                *index += 1;
            }
            while *index < bytes.len() && bytes[*index].is_ascii_digit() {
                *index += 1;
            }
        }
        if !saw {
            return None;
        }
        let text: String = bytes[start_index..*index].iter().collect();
        parse_number(&text)
    };
    let skip_ws = |index: &mut usize, bytes: &[char]| {
        while *index < bytes.len() && bytes[*index].is_whitespace() {
            *index += 1;
        }
    };

    let mut push_point = |subpaths: &mut Vec<Subpath>, point: Point, ensure_open: bool| {
        if ensure_open || subpaths.is_empty() {
            subpaths.push(Subpath::default());
        }
        if let Some(last) = subpaths.last_mut() {
            last.points.push(point);
        }
    };

    while index < bytes.len() {
        skip_ws(&mut index, &bytes);
        if index >= bytes.len() {
            break;
        }
        let ch = bytes[index];
        if ch.is_ascii_alphabetic() {
            command = ch;
            index += 1;
        } else if command == ' ' {
            break;
        } else if command == 'M' {
            command = 'L';
        } else if command == 'm' {
            command = 'l';
        }
        let relative = command.is_ascii_lowercase();
        let upper = command.to_ascii_uppercase();
        let base = if relative { current } else { Point::new(0.0, 0.0) };
        match upper {
            'M' => {
                let Some(x) = read_number(&mut index, &bytes) else { break };
                let Some(y) = read_number(&mut index, &bytes) else { break };
                current = base.add(Point::new(x, y));
                start = current;
                subpaths.push(Subpath { points: vec![current], closed: false });
                last_control = None;
            }
            'L' => {
                let Some(x) = read_number(&mut index, &bytes) else { break };
                let Some(y) = read_number(&mut index, &bytes) else { break };
                current = base.add(Point::new(x, y));
                push_point(&mut subpaths, current, false);
                last_control = None;
            }
            'H' => {
                let Some(x) = read_number(&mut index, &bytes) else { break };
                let nx = if relative { current.x + x } else { x };
                current = Point::new(nx, current.y);
                push_point(&mut subpaths, current, false);
                last_control = None;
            }
            'V' => {
                let Some(y) = read_number(&mut index, &bytes) else { break };
                let ny = if relative { current.y + y } else { y };
                current = Point::new(current.x, ny);
                push_point(&mut subpaths, current, false);
                last_control = None;
            }
            'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                ) else {
                    break;
                };
                let c1 = base.add(Point::new(x1, y1));
                let c2 = base.add(Point::new(x2, y2));
                let end = base.add(Point::new(x, y));
                flatten_cubic(&mut subpaths, current, c1, c2, end);
                last_control = Some(c2);
                current = end;
            }
            'S' => {
                let (Some(x2), Some(y2), Some(x), Some(y)) = (
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                ) else {
                    break;
                };
                let c1 = match last_control {
                    Some(previous) if matches!(last_command.to_ascii_uppercase(), 'C' | 'S') => {
                        current.scale(2.0).sub(previous)
                    }
                    _ => current,
                };
                let c2 = base.add(Point::new(x2, y2));
                let end = base.add(Point::new(x, y));
                flatten_cubic(&mut subpaths, current, c1, c2, end);
                last_control = Some(c2);
                current = end;
            }
            'Q' => {
                let (Some(x1), Some(y1), Some(x), Some(y)) = (
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                ) else {
                    break;
                };
                let control = base.add(Point::new(x1, y1));
                let end = base.add(Point::new(x, y));
                flatten_quadratic(&mut subpaths, current, control, end);
                last_control = Some(control);
                current = end;
            }
            'T' => {
                let (Some(x), Some(y)) =
                    (read_number(&mut index, &bytes), read_number(&mut index, &bytes))
                else {
                    break;
                };
                let control = match last_control {
                    Some(previous) if matches!(last_command.to_ascii_uppercase(), 'Q' | 'T') => {
                        current.scale(2.0).sub(previous)
                    }
                    _ => current,
                };
                let end = base.add(Point::new(x, y));
                flatten_quadratic(&mut subpaths, current, control, end);
                last_control = Some(control);
                current = end;
            }
            'A' => {
                let (
                    Some(rx),
                    Some(ry),
                    Some(rotation),
                    Some(large),
                    Some(sweep),
                    Some(x),
                    Some(y),
                ) = (
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                    read_number(&mut index, &bytes),
                )
                else {
                    break;
                };
                let end = base.add(Point::new(x, y));
                flatten_arc(
                    &mut subpaths,
                    current,
                    end,
                    rx.abs(),
                    ry.abs(),
                    rotation,
                    large != 0.0,
                    sweep != 0.0,
                );
                current = end;
                last_control = None;
            }
            'Z' | 'z' => {
                if let Some(last) = subpaths.last_mut() {
                    last.closed = true;
                    if last.points.first().copied() != Some(start) {
                        last.points.push(start);
                    }
                }
                current = start;
                last_control = None;
            }
            _ => break,
        }
        last_command = command;
    }
    subpaths.retain(|subpath| subpath.points.len() >= 2);
    subpaths
}

fn flatten_cubic(subpaths: &mut Vec<Subpath>, start: Point, c1: Point, c2: Point, end: Point) {
    let length = start.sub(c1).length() + c1.sub(c2).length() + c2.sub(end).length();
    let steps = ((length / 2.5).ceil() as usize).clamp(6, 64);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let mt = 1.0 - t;
        let point = start.scale(mt * mt * mt)
            + c1.scale(3.0 * mt * mt * t)
            + c2.scale(3.0 * mt * t * t)
            + end.scale(t * t * t);
        push_point(subpaths, point);
    }
}

fn flatten_quadratic(subpaths: &mut Vec<Subpath>, start: Point, control: Point, end: Point) {
    let length = start.sub(control).length() + control.sub(end).length();
    let steps = ((length / 2.5).ceil() as usize).clamp(4, 40);
    for step in 1..=steps {
        let t = step as f32 / steps as f32;
        let mt = 1.0 - t;
        let point = start.scale(mt * mt) + control.scale(2.0 * mt * t) + end.scale(t * t);
        push_point(subpaths, point);
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten_arc(
    subpaths: &mut Vec<Subpath>,
    start: Point,
    end: Point,
    rx: f32,
    ry: f32,
    rotation_deg: f32,
    large_arc: bool,
    sweep: bool,
) {
    if rx <= 0.0 || ry <= 0.0 || (start.x - end.x).abs() < 1e-6 && (start.y - end.y).abs() < 1e-6 {
        push_point(subpaths, end);
        return;
    }
    let phi = rotation_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx = (start.x - end.x) / 2.0;
    let dy = (start.y - end.y) / 2.0;
    let x1p = cos_phi * dx + sin_phi * dy;
    let y1p = -sin_phi * dx + cos_phi * dy;
    let rx_sq = rx * rx;
    let ry_sq = ry * ry;
    let x1p_sq = x1p * x1p;
    let y1p_sq = y1p * y1p;
    let lambda = x1p_sq / rx_sq + y1p_sq / ry_sq;
    let (rx, ry, rx_sq, ry_sq) = if lambda > 1.0 {
        let scale = lambda.sqrt();
        (rx * scale, ry * scale, rx_sq * lambda, ry_sq * lambda)
    } else {
        (rx, ry, rx_sq, ry_sq)
    };
    let numerator = (rx_sq * ry_sq - rx_sq * y1p_sq - ry_sq * x1p_sq).max(0.0);
    let denominator = rx_sq * y1p_sq + ry_sq * x1p_sq;
    let factor = if denominator <= f32::EPSILON {
        0.0
    } else {
        (numerator / denominator).sqrt() * if large_arc == sweep { -1.0 } else { 1.0 }
    };
    let cxp = factor * (rx * y1p / ry);
    let cyp = factor * (-(ry * x1p) / rx);
    let cx = cos_phi * cxp - sin_phi * cyp + (start.x + end.x) / 2.0;
    let cy = sin_phi * cxp + cos_phi * cyp + (start.y + end.y) / 2.0;
    let angle_between = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let len = ((ux * ux + uy * uy) * (vx * vx + vy * vy)).sqrt();
        if len <= f32::EPSILON {
            return 0.0;
        }
        let sign = if ux * vy - uy * vx < 0.0 { -1.0 } else { 1.0 };
        sign * (dot / len).clamp(-1.0, 1.0).acos()
    };
    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;
    let theta1 = angle_between(1.0, 0.0, ux, uy);
    let mut delta = angle_between(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= std::f32::consts::TAU;
    } else if sweep && delta < 0.0 {
        delta += std::f32::consts::TAU;
    }
    let steps = ((delta.abs() * (rx.max(ry) / 2.0)).ceil() as usize).clamp(6, 64);
    for step in 1..=steps {
        let theta = theta1 + delta * (step as f32 / steps as f32);
        let (sin_t, cos_t) = theta.sin_cos();
        let x = cx + cos_phi * rx * cos_t - sin_phi * ry * sin_t;
        let y = cy + sin_phi * rx * cos_t + cos_phi * ry * sin_t;
        push_point(subpaths, Point::new(x, y));
    }
}

impl Point {
    fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
}

fn push_point(subpaths: &mut Vec<Subpath>, point: Point) {
    if subpaths.is_empty() {
        subpaths.push(Subpath::default());
    }
    if let Some(last) = subpaths.last_mut() {
        last.points.push(point);
    }
}

fn parse_points(raw: &str) -> Vec<Point> {
    let numbers = parse_numbers(raw);
    numbers.chunks_exact(2).map(|pair| Point::new(pair[0], pair[1])).collect()
}

fn rounded_rect_subpaths(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    rx: f32,
    ry: f32,
) -> Vec<Subpath> {
    let rx = rx.min(width / 2.0).max(0.0);
    let ry = ry.min(height / 2.0).max(0.0);
    if rx <= 0.0 || ry <= 0.0 {
        return vec![Subpath {
            points: vec![
                Point::new(x, y),
                Point::new(x + width, y),
                Point::new(x + width, y + height),
                Point::new(x, y + height),
            ],
            closed: true,
        }];
    }
    let kappa = 0.552_284_8;
    let mut points = Vec::new();
    let corner = |points: &mut Vec<Point>, cx: f32, cy: f32, from: Point, to: Point| {
        let c1 = Point::new(from.x + (cx - from.x) * kappa, from.y + (cy - from.y) * kappa);
        let c2 = Point::new(to.x + (cx - to.x) * kappa, to.y + (cy - to.y) * kappa);
        let steps = 8;
        for step in 0..=steps {
            let t = step as f32 / steps as f32;
            let mt = 1.0 - t;
            points.push(
                from.scale(mt * mt * mt)
                    + c1.scale(3.0 * mt * mt * t)
                    + c2.scale(3.0 * mt * t * t)
                    + to.scale(t * t * t),
            );
        }
    };
    corner(&mut points, x + rx, y + ry, Point::new(x, y + ry), Point::new(x + rx, y));
    corner(
        &mut points,
        x + width - rx,
        y + ry,
        Point::new(x + width - rx, y),
        Point::new(x + width, y + ry),
    );
    corner(
        &mut points,
        x + width - rx,
        y + height - ry,
        Point::new(x + width, y + height - ry),
        Point::new(x + width - rx, y + height),
    );
    corner(
        &mut points,
        x + rx,
        y + height - ry,
        Point::new(x + rx, y + height),
        Point::new(x, y + height - ry),
    );
    vec![Subpath { points, closed: true }]
}

fn ellipse_subpaths(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<Subpath> {
    let steps = 48;
    let mut points = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let angle = std::f32::consts::TAU * step as f32 / steps as f32;
        points.push(Point::new(cx + rx * angle.cos(), cy + ry * angle.sin()));
    }
    vec![Subpath { points, closed: true }]
}

struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        Self { width, height, pixels: vec![0; (width * height * 4) as usize] }
    }

    fn blend(&mut self, x: i32, y: i32, paint: Paint) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || paint.a == 0 {
            return;
        }
        let index = ((y as u32 * self.width + x as u32) * 4) as usize;
        let alpha = paint.a as f32 / 255.0;
        let dst_a = self.pixels[index + 3] as f32 / 255.0;
        let out_a = alpha + dst_a * (1.0 - alpha);
        if out_a <= 0.0 {
            return;
        }
        for channel in 0..3 {
            let src = match channel {
                0 => paint.r,
                1 => paint.g,
                _ => paint.b,
            } as f32;
            let dst = self.pixels[index + channel] as f32;
            let out = (src * alpha + dst * dst_a * (1.0 - alpha)) / out_a;
            self.pixels[index + channel] = out.round().clamp(0.0, 255.0) as u8;
        }
        self.pixels[index + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    fn fill_polygons<F: Fn(Point) -> Paint>(
        &mut self,
        polygons: &[Vec<Point>],
        rule: FillRule,
        paint_at: &F,
    ) {
        if polygons.iter().all(|polygon| polygon.len() < 3) {
            return;
        }
        let min_y = polygons
            .iter()
            .flat_map(|polygon| polygon.iter().map(|point| point.y))
            .fold(f32::INFINITY, f32::min);
        let max_y = polygons
            .iter()
            .flat_map(|polygon| polygon.iter().map(|point| point.y))
            .fold(f32::NEG_INFINITY, f32::max);
        let start_y = min_y.floor().max(0.0) as i32;
        let end_y = max_y.ceil().min(self.height as f32) as i32;
        for y in start_y..end_y {
            let sample_y = y as f32 + 0.5;
            let mut crossings: Vec<(f32, i32)> = Vec::new();
            for polygon in polygons {
                let len = polygon.len();
                if len < 3 {
                    continue;
                }
                for index in 0..len {
                    let a = polygon[index];
                    let b = polygon[(index + 1) % len];
                    if (a.y <= sample_y && b.y > sample_y) || (b.y <= sample_y && a.y > sample_y) {
                        let t = (sample_y - a.y) / (b.y - a.y);
                        let x = a.x + (b.x - a.x) * t;
                        let direction = if b.y > a.y { 1 } else { -1 };
                        crossings.push((x, direction));
                    }
                }
            }
            if crossings.is_empty() {
                continue;
            }
            crossings.sort_by(|left, right| {
                left.0.partial_cmp(&right.0).unwrap_or(std::cmp::Ordering::Equal)
            });
            match rule {
                FillRule::EvenOdd => {
                    let mut index = 0;
                    while index + 1 < crossings.len() {
                        let from = crossings[index].0.ceil() as i32;
                        let to = crossings[index + 1].0.floor() as i32;
                        for x in from..=to {
                            self.blend(x, y, paint_at(Point::new(x as f32 + 0.5, sample_y)));
                        }
                        index += 2;
                    }
                }
                FillRule::NonZero => {
                    let mut winding = 0i32;
                    let mut span_start: Option<f32> = None;
                    for (x, direction) in crossings {
                        let before = winding;
                        winding += direction;
                        if before == 0 && winding != 0 {
                            span_start = Some(x);
                        } else if before != 0 && winding == 0 {
                            if let Some(start) = span_start.take() {
                                let from = start.ceil() as i32;
                                let to = x.floor() as i32;
                                for px in from..=to {
                                    self.blend(
                                        px,
                                        y,
                                        paint_at(Point::new(px as f32 + 0.5, sample_y)),
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn stroke_polyline<F: Fn(Point) -> Paint>(
        &mut self,
        points: &[Point],
        closed: bool,
        width: f32,
        paint_at: &F,
    ) {
        if width <= 0.0 || points.len() < 2 {
            return;
        }
        let half = width / 2.0;
        let segment_count = if closed { points.len() } else { points.len() - 1 };
        for index in 0..segment_count {
            let a = points[index];
            let b = points[(index + 1) % points.len()];
            let delta = b.sub(a);
            let length = delta.length();
            if length <= f32::EPSILON {
                continue;
            }
            let normal = Point::new(-delta.y / length * half, delta.x / length * half);
            let quad = vec![a.add(normal), b.add(normal), b.sub(normal), a.sub(normal)];
            self.fill_polygons(&[quad], FillRule::NonZero, paint_at);
            self.fill_circle(b, half, paint_at);
            self.fill_circle(a, half, paint_at);
        }
    }

    fn fill_circle<F: Fn(Point) -> Paint>(&mut self, center: Point, radius: f32, paint_at: &F) {
        if radius <= 0.0 {
            return;
        }
        let steps = ((radius * 2.0).ceil() as usize).clamp(8, 64);
        let mut points = Vec::with_capacity(steps);
        for step in 0..steps {
            let angle = std::f32::consts::TAU * step as f32 / steps as f32;
            points
                .push(Point::new(center.x + radius * angle.cos(), center.y + radius * angle.sin()));
        }
        self.fill_polygons(&[points], FillRule::NonZero, paint_at);
    }

    /// Composites `source` over this canvas, scaled per pixel by `coverage` (0–255).
    fn composite(&mut self, source: &Canvas, coverage: &[u8]) {
        let pixel_count = (self.width * self.height) as usize;
        for index in 0..pixel_count {
            let covered = coverage.get(index).copied().unwrap_or(0) as f32 / 255.0;
            if covered <= 0.0 {
                continue;
            }
            let base = index * 4;
            let source_alpha = source.pixels[base + 3] as f32 / 255.0 * covered;
            if source_alpha <= 0.0 {
                continue;
            }
            let destination_alpha = self.pixels[base + 3] as f32 / 255.0;
            let out_alpha = source_alpha + destination_alpha * (1.0 - source_alpha);
            if out_alpha <= 0.0 {
                continue;
            }
            for channel in 0..3 {
                let src = source.pixels[base + channel] as f32;
                let dst = self.pixels[base + channel] as f32;
                let out = (src * source_alpha + dst * destination_alpha * (1.0 - source_alpha))
                    / out_alpha;
                self.pixels[base + channel] = out.round().clamp(0.0, 255.0) as u8;
            }
            self.pixels[base + 3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

struct Renderer<'a> {
    doc: &'a SvgDocument,
    gradients: &'a HashMap<usize, Gradient>,
    canvas: Canvas,
    /// Supersampled canvas edge length.
    size: u32,
    /// Active `<use>` targets, used for reference cycle detection.
    active_uses: Vec<usize>,
}

fn viewbox_transform(width: f32, height: f32, viewbox: Option<[f32; 4]>, px: u32) -> Transform {
    let Some([min_x, min_y, box_w, box_h]) = viewbox else {
        return Transform::identity();
    };
    if box_w <= 0.0 || box_h <= 0.0 {
        return Transform::identity();
    }
    let scale_x = width / box_w;
    let scale_y = height / box_h;
    let scale = scale_x.min(scale_y);
    let offset_x = (width - box_w * scale) / 2.0;
    let offset_y = (height - box_h * scale) / 2.0;
    let _ = px;
    Transform::translate(offset_x, offset_y)
        .multiply(&Transform::scale(scale, scale))
        .multiply(&Transform::translate(-min_x, -min_y))
}

fn parse_length(raw: Option<&str>) -> Option<f32> {
    raw.and_then(parse_number)
}

enum Shading {
    Solid(Paint),
    Gradient { gradient: Gradient, device_to_gradient: Transform, opacity: f32 },
}

impl Shading {
    fn paint_at(&self, point: Point) -> Paint {
        match self {
            Shading::Solid(paint) => *paint,
            Shading::Gradient { gradient, device_to_gradient, opacity } => {
                let local = device_to_gradient.apply(point);
                let t = match gradient.kind {
                    GradientKind::Linear { x1, y1, x2, y2 } => {
                        let dx = x2 - x1;
                        let dy = y2 - y1;
                        let length_sq = dx * dx + dy * dy;
                        if length_sq <= f32::EPSILON {
                            1.0
                        } else {
                            ((local.x - x1) * dx + (local.y - y1) * dy) / length_sq
                        }
                    }
                    GradientKind::Radial { cx, cy, r, fx, fy } => {
                        radial_gradient_parameter(local, cx, cy, r, fx, fy)
                    }
                };
                let t = apply_gradient_spread(t, gradient.spread);
                let mut paint = sample_gradient_stops(&gradient.stops, t);
                paint.a = (paint.a as f32 * opacity.clamp(0.0, 1.0)) as u8;
                paint
            }
        }
    }
}

fn apply_gradient_spread(t: f32, spread: GradientSpread) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    match spread {
        GradientSpread::Pad => t.clamp(0.0, 1.0),
        GradientSpread::Repeat => t - t.floor(),
        GradientSpread::Reflect => {
            let wrapped = t.rem_euclid(2.0);
            if wrapped > 1.0 { 2.0 - wrapped } else { wrapped }
        }
    }
}

fn sample_gradient_stops(stops: &[GradientStop], t: f32) -> Paint {
    if stops.is_empty() {
        return Paint { r: 0, g: 0, b: 0, a: 0 };
    }
    if stops.len() == 1 {
        return stops[0].color;
    }
    let t = t.clamp(0.0, 1.0);
    if t <= stops[0].offset {
        return stops[0].color;
    }
    for pair in stops.windows(2) {
        let (start, end) = (&pair[0], &pair[1]);
        if t <= end.offset {
            let span = end.offset - start.offset;
            if span <= f32::EPSILON {
                return end.color;
            }
            let factor = ((t - start.offset) / span).clamp(0.0, 1.0);
            let mix = |from: u8, to: u8| -> u8 {
                (from as f32 + (to as f32 - from as f32) * factor).round().clamp(0.0, 255.0) as u8
            };
            return Paint {
                r: mix(start.color.r, end.color.r),
                g: mix(start.color.g, end.color.g),
                b: mix(start.color.b, end.color.b),
                a: mix(start.color.a, end.color.a),
            };
        }
    }
    stops[stops.len() - 1].color
}

/// Gradient parameter for a point in radial-gradient space (focal point `fx, fy`).
fn radial_gradient_parameter(point: Point, cx: f32, cy: f32, r: f32, fx: f32, fy: f32) -> f32 {
    if r <= f32::EPSILON {
        return 1.0;
    }
    let dx = point.x - fx;
    let dy = point.y - fy;
    let a = dx * dx + dy * dy;
    if a <= f32::EPSILON {
        return 0.0;
    }
    let ox = fx - cx;
    let oy = fy - cy;
    let b = 2.0 * (ox * dx + oy * dy);
    let c = ox * ox + oy * oy - r * r;
    let discriminant = b * b - 4.0 * a * c;
    if discriminant < 0.0 {
        return 1.0;
    }
    let hit = (-b + discriminant.sqrt()) / (2.0 * a);
    if hit <= f32::EPSILON { 1.0 } else { 1.0 / hit }
}

fn subpaths_bounds(subpaths: &[Subpath]) -> Option<(f32, f32, f32, f32)> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for subpath in subpaths {
        for point in &subpath.points {
            min_x = min_x.min(point.x);
            min_y = min_y.min(point.y);
            max_x = max_x.max(point.x);
            max_y = max_y.max(point.y);
        }
    }
    if min_x.is_finite() && min_y.is_finite() && max_x.is_finite() && max_y.is_finite() {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn build_shading(
    source: &PaintSource,
    opacity: f32,
    paint_opacity: f32,
    transform: &Transform,
    local_bounds: Option<(f32, f32, f32, f32)>,
    gradients: &HashMap<usize, Gradient>,
) -> Result<Shading, String> {
    match source {
        PaintSource::Solid(paint) => Ok(Shading::Solid(paint.with_alpha(opacity * paint_opacity))),
        PaintSource::Gradient(index) => {
            let gradient =
                gradients.get(index).ok_or_else(|| "svg gradient was not parsed".to_string())?;
            let device_from_gradient = match gradient.units {
                GradientUnits::UserSpaceOnUse => transform.multiply(&gradient.transform),
                GradientUnits::ObjectBoundingBox => {
                    let Some((min_x, min_y, max_x, max_y)) = local_bounds else {
                        return Err("svg gradient needs element geometry bounds".to_string());
                    };
                    let width = max_x - min_x;
                    let height = max_y - min_y;
                    let bbox_map = Transform::translate(min_x, min_y)
                        .multiply(&Transform::scale(width, height));
                    transform.multiply(&bbox_map).multiply(&gradient.transform)
                }
            };
            let device_to_gradient = device_from_gradient
                .invert()
                .ok_or_else(|| "svg gradient transform is singular".to_string())?;
            Ok(Shading::Gradient {
                gradient: gradient.clone(),
                device_to_gradient,
                opacity: opacity * paint_opacity,
            })
        }
    }
}

fn emit_shape(
    canvas: &mut Canvas,
    style: &Style,
    transform: &Transform,
    subpaths: &[Subpath],
    gradients: &HashMap<usize, Gradient>,
) -> Result<(), String> {
    let mapped: Vec<Subpath> = subpaths
        .iter()
        .map(|subpath| Subpath {
            points: subpath.points.iter().map(|&point| transform.apply(point)).collect(),
            closed: subpath.closed,
        })
        .collect();
    let local_bounds = subpaths_bounds(subpaths);
    if let Some(fill) = &style.fill {
        let shading = build_shading(
            fill,
            style.opacity,
            style.fill_opacity,
            transform,
            local_bounds,
            gradients,
        )?;
        let polygons: Vec<Vec<Point>> = mapped
            .iter()
            .filter(|subpath| subpath.points.len() >= 2)
            .map(|subpath| subpath.points.clone())
            .collect();
        canvas.fill_polygons(&polygons, style.fill_rule, &|point| shading.paint_at(point));
    }
    if let Some(stroke) = &style.stroke {
        let shading = build_shading(
            stroke,
            style.opacity,
            style.stroke_opacity,
            transform,
            local_bounds,
            gradients,
        )?;
        let scale = ((transform.a * transform.a + transform.b * transform.b).sqrt()
            + (transform.c * transform.c + transform.d * transform.d).sqrt())
            / 2.0;
        let width = style.stroke_width * scale;
        for subpath in &mapped {
            canvas.stroke_polyline(&subpath.points, subpath.closed, width, &|point| {
                shading.paint_at(point)
            });
        }
    }
    Ok(())
}

fn gradient_chain(doc: &SvgDocument, start: usize) -> Result<Vec<usize>, String> {
    let mut chain = Vec::new();
    let mut seen: HashSet<usize> = HashSet::new();
    let mut current = start;
    loop {
        if !seen.insert(current) {
            return Err("svg gradient href cycle detected".into());
        }
        chain.push(current);
        let node = &doc.nodes[current];
        let Some(href) = node.attr("href").or_else(|| node.attr("xlink:href")) else {
            break;
        };
        let target = doc.resolve_href(href)?;
        let name = doc.nodes[target].name.as_str();
        if name != "lineargradient" && name != "radialgradient" {
            return Err(format!("svg gradient href does not reference a gradient: {href}"));
        }
        current = target;
    }
    Ok(chain)
}

#[derive(Clone, Copy)]
enum CoordinateAxis {
    X,
    Y,
    Radius,
}

fn parse_gradient_coordinate(raw: &str) -> Option<(f32, bool)> {
    let trimmed = raw.trim();
    if let Some(percent) = trimmed.strip_suffix('%') {
        let value = percent.trim().parse::<f32>().ok()?;
        return value.is_finite().then_some((value / 100.0, true));
    }
    parse_number(trimmed).map(|value| (value, false))
}

fn resolve_gradient_coordinate(
    raw: Option<&str>,
    default_value: f32,
    default_is_percent: bool,
    units: GradientUnits,
    axis: CoordinateAxis,
    viewport: (f32, f32),
) -> Result<f32, String> {
    let (value, is_percent) = match raw {
        Some(text) => parse_gradient_coordinate(text)
            .ok_or_else(|| format!("svg gradient coordinate is invalid: {text}"))?,
        None => (default_value, default_is_percent),
    };
    match units {
        GradientUnits::ObjectBoundingBox => Ok(value),
        GradientUnits::UserSpaceOnUse => {
            if !is_percent {
                return Ok(value);
            }
            let extent = match axis {
                CoordinateAxis::X => viewport.0,
                CoordinateAxis::Y => viewport.1,
                CoordinateAxis::Radius => {
                    ((viewport.0 * viewport.0 + viewport.1 * viewport.1) / 2.0).sqrt()
                }
            };
            Ok(value * extent)
        }
    }
}

fn parse_gradient_stop(doc: &SvgDocument, index: usize) -> Result<GradientStop, String> {
    let node = &doc.nodes[index];
    let offset_raw =
        node.attr("offset").ok_or_else(|| "svg gradient stop is missing offset".to_string())?;
    let (offset, _) = parse_gradient_coordinate(offset_raw)
        .ok_or_else(|| format!("svg gradient stop offset is invalid: {offset_raw}"))?;
    let mut color = Paint { r: 0, g: 0, b: 0, a: 255 };
    let mut alpha = 1.0f32;
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    if let Some(raw_style) = node.attr("style") {
        for declaration in raw_style.split(';') {
            if let Some((name, value)) = declaration.split_once(':') {
                pairs.push((name.trim(), value.trim()));
            }
        }
    }
    for (key, value) in &node.attrs {
        if !key.eq_ignore_ascii_case("style") {
            pairs.push((key.as_str(), value.as_str()));
        }
    }
    for (key, value) in pairs {
        match key.to_ascii_lowercase().as_str() {
            "stop-color" => match parse_color(value) {
                Some(Some(paint)) => color = paint,
                Some(None) => color = Paint { r: 0, g: 0, b: 0, a: 0 },
                None => return Err(format!("svg gradient stop-color is invalid: {value}")),
            },
            "stop-opacity" => {
                let trimmed = value.trim();
                let parsed = if let Some(percent) = trimmed.strip_suffix('%') {
                    percent.trim().parse::<f32>().map(|value| value / 100.0)
                } else {
                    trimmed.parse::<f32>()
                };
                alpha = parsed
                    .map_err(|_| format!("svg gradient stop-opacity is invalid: {value}"))?
                    .clamp(0.0, 1.0);
            }
            _ => {}
        }
    }
    color.a = (color.a as f32 * alpha).round().clamp(0.0, 255.0) as u8;
    Ok(GradientStop { offset: offset.clamp(0.0, 1.0), color })
}

fn parse_gradient_node(
    doc: &SvgDocument,
    start: usize,
    viewport: (f32, f32),
) -> Result<Gradient, String> {
    let chain = gradient_chain(doc, start)?;
    let mut attrs: HashMap<String, String> = HashMap::new();
    for &index in chain.iter().rev() {
        for (key, value) in &doc.nodes[index].attrs {
            attrs.insert(key.to_ascii_lowercase(), value.clone());
        }
    }
    let units = match attrs.get("gradientunits").map(|value| value.trim()) {
        None => GradientUnits::ObjectBoundingBox,
        Some(value) if value.eq_ignore_ascii_case("userspaceonuse") => {
            GradientUnits::UserSpaceOnUse
        }
        Some(value) if value.eq_ignore_ascii_case("objectboundingbox") => {
            GradientUnits::ObjectBoundingBox
        }
        Some(value) => return Err(format!("svg gradientUnits is unsupported: {value}")),
    };
    let spread = match attrs.get("spreadmethod").map(|value| value.trim()) {
        None => GradientSpread::Pad,
        Some(value) if value.eq_ignore_ascii_case("pad") => GradientSpread::Pad,
        Some(value) if value.eq_ignore_ascii_case("reflect") => GradientSpread::Reflect,
        Some(value) if value.eq_ignore_ascii_case("repeat") => GradientSpread::Repeat,
        Some(value) => return Err(format!("svg spreadMethod is unsupported: {value}")),
    };
    let transform = attrs
        .get("gradienttransform")
        .map(|raw| parse_transform(raw))
        .unwrap_or_else(Transform::identity);
    let get = |key: &str| attrs.get(key).map(|value| value.as_str());
    let kind = if doc.nodes[start].name == "lineargradient" {
        let x1 =
            resolve_gradient_coordinate(get("x1"), 0.0, true, units, CoordinateAxis::X, viewport)?;
        let y1 =
            resolve_gradient_coordinate(get("y1"), 0.0, true, units, CoordinateAxis::Y, viewport)?;
        let x2 =
            resolve_gradient_coordinate(get("x2"), 1.0, true, units, CoordinateAxis::X, viewport)?;
        let y2 =
            resolve_gradient_coordinate(get("y2"), 0.0, true, units, CoordinateAxis::Y, viewport)?;
        GradientKind::Linear { x1, y1, x2, y2 }
    } else {
        let cx =
            resolve_gradient_coordinate(get("cx"), 0.5, true, units, CoordinateAxis::X, viewport)?;
        let cy =
            resolve_gradient_coordinate(get("cy"), 0.5, true, units, CoordinateAxis::Y, viewport)?;
        let r = resolve_gradient_coordinate(
            get("r"),
            0.5,
            true,
            units,
            CoordinateAxis::Radius,
            viewport,
        )?;
        let fx = if get("fx").is_some() {
            resolve_gradient_coordinate(get("fx"), 0.0, true, units, CoordinateAxis::X, viewport)?
        } else {
            cx
        };
        let fy = if get("fy").is_some() {
            resolve_gradient_coordinate(get("fy"), 0.0, true, units, CoordinateAxis::Y, viewport)?
        } else {
            cy
        };
        GradientKind::Radial { cx, cy, r, fx, fy }
    };
    let mut stops: Option<Vec<GradientStop>> = None;
    for &index in &chain {
        let stop_children: Vec<usize> = doc.nodes[index]
            .children
            .iter()
            .copied()
            .filter(|&child| doc.nodes[child].name == "stop")
            .collect();
        if stop_children.is_empty() {
            continue;
        }
        let mut parsed = Vec::with_capacity(stop_children.len());
        for child in stop_children {
            parsed.push(parse_gradient_stop(doc, child)?);
        }
        stops = Some(parsed);
        break;
    }
    let mut stops = stops.ok_or_else(|| "svg gradient has no stop elements".to_string())?;
    stops.sort_by(|left, right| {
        left.offset.partial_cmp(&right.offset).unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut previous = 0.0f32;
    for stop in &mut stops {
        stop.offset = stop.offset.clamp(previous, 1.0);
        previous = stop.offset;
    }
    Ok(Gradient { kind, units, spread, transform, stops })
}

fn parse_gradients(
    doc: &SvgDocument,
    viewport: (f32, f32),
) -> Result<HashMap<usize, Gradient>, String> {
    let mut gradients = HashMap::new();
    for index in 0..doc.nodes.len() {
        let name = doc.nodes[index].name.as_str();
        if name != "lineargradient" && name != "radialgradient" {
            continue;
        }
        let gradient = parse_gradient_node(doc, index, viewport)?;
        gradients.insert(index, gradient);
    }
    Ok(gradients)
}

fn shape_subpaths(node: &Node) -> Result<Vec<Subpath>, String> {
    let subpaths = match node.name.as_str() {
        "path" => node.attr("d").map(parse_path_data).unwrap_or_default(),
        "rect" => {
            let x = parse_length(node.attr("x")).unwrap_or(0.0);
            let y = parse_length(node.attr("y")).unwrap_or(0.0);
            let width = parse_length(node.attr("width")).unwrap_or(0.0);
            let height = parse_length(node.attr("height")).unwrap_or(0.0);
            if width <= 0.0 || height <= 0.0 {
                Vec::new()
            } else {
                let rx = parse_length(node.attr("rx")).unwrap_or(0.0);
                let ry = parse_length(node.attr("ry")).unwrap_or(rx);
                rounded_rect_subpaths(x, y, width, height, rx, ry)
            }
        }
        "circle" => {
            let cx = parse_length(node.attr("cx")).unwrap_or(0.0);
            let cy = parse_length(node.attr("cy")).unwrap_or(0.0);
            let r = parse_length(node.attr("r")).unwrap_or(0.0);
            if r > 0.0 { ellipse_subpaths(cx, cy, r, r) } else { Vec::new() }
        }
        "ellipse" => {
            let cx = parse_length(node.attr("cx")).unwrap_or(0.0);
            let cy = parse_length(node.attr("cy")).unwrap_or(0.0);
            let rx = parse_length(node.attr("rx")).unwrap_or(0.0);
            let ry = parse_length(node.attr("ry")).unwrap_or(0.0);
            if rx > 0.0 && ry > 0.0 { ellipse_subpaths(cx, cy, rx, ry) } else { Vec::new() }
        }
        "line" => {
            let x1 = parse_length(node.attr("x1")).unwrap_or(0.0);
            let y1 = parse_length(node.attr("y1")).unwrap_or(0.0);
            let x2 = parse_length(node.attr("x2")).unwrap_or(0.0);
            let y2 = parse_length(node.attr("y2")).unwrap_or(0.0);
            vec![Subpath { points: vec![Point::new(x1, y1), Point::new(x2, y2)], closed: false }]
        }
        "polyline" => {
            let points = node.attr("points").map(parse_points).unwrap_or_default();
            if points.len() >= 2 { vec![Subpath { points, closed: false }] } else { Vec::new() }
        }
        "polygon" => {
            let points = node.attr("points").map(parse_points).unwrap_or_default();
            if points.len() >= 2 { vec![Subpath { points, closed: true }] } else { Vec::new() }
        }
        other => return Err(format!("svg element is not a shape: <{other}>")),
    };
    Ok(subpaths)
}

impl<'a> Renderer<'a> {
    fn render_children(
        &mut self,
        children: &[usize],
        parent_style: &Style,
        parent_transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        for &child in children {
            self.render_node(child, parent_style, parent_transform, depth)?;
        }
        Ok(())
    }

    fn render_node(
        &mut self,
        index: usize,
        parent_style: &Style,
        parent_transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 64 {
            return Err("svg element nesting is too deep".into());
        }
        let doc = self.doc;
        let node = &doc.nodes[index];
        match node.name.as_str() {
            "defs" | "title" | "desc" | "metadata" | "lineargradient" | "radialgradient"
            | "stop" | "clippath" | "mask" | "symbol" => return Ok(()),
            "style" => return Err("svg <style> element is not supported".to_string()),
            _ => {}
        }
        if style_value(node, "display")
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"))
        {
            return Ok(());
        }
        let style = apply_style(doc, parent_style, node)?;
        let local_transform =
            node.attr("transform").map(parse_transform).unwrap_or_else(Transform::identity);
        let transform = parent_transform.multiply(&local_transform);

        let clip_reference = style_value(node, "clip-path")
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
            .map(str::to_string);
        let mask_reference = style_value(node, "mask")
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
            .map(str::to_string);
        if clip_reference.is_some() || mask_reference.is_some() {
            let saved = std::mem::replace(&mut self.canvas, Canvas::new(self.size, self.size));
            let rendered = self.render_content(index, &style, &transform, depth);
            let isolated = std::mem::replace(&mut self.canvas, saved);
            rendered?;
            let coverage = self.build_coverage(
                clip_reference.as_deref(),
                mask_reference.as_deref(),
                &transform,
                depth,
            )?;
            self.canvas.composite(&isolated, &coverage);
            return Ok(());
        }
        self.render_content(index, &style, &transform, depth)
    }

    fn render_content(
        &mut self,
        index: usize,
        style: &Style,
        transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        let doc = self.doc;
        let node = &doc.nodes[index];
        match node.name.as_str() {
            "svg" | "g" | "a" => self.render_children(&node.children, style, transform, depth + 1),
            "use" => self.render_use(node, style, transform, depth + 1),
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                if style_value(node, "visibility")
                    .is_some_and(|value| value.trim().eq_ignore_ascii_case("hidden"))
                {
                    return Ok(());
                }
                let subpaths = shape_subpaths(node)?;
                if !subpaths.is_empty() && (style.fill.is_some() || style.stroke.is_some()) {
                    let gradients = self.gradients;
                    emit_shape(&mut self.canvas, style, transform, &subpaths, gradients)?;
                }
                Ok(())
            }
            other => Err(format!("svg element is not supported: <{other}>")),
        }
    }

    fn render_use(
        &mut self,
        node: &Node,
        style: &Style,
        transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        let doc = self.doc;
        let href = node
            .attr("href")
            .or_else(|| node.attr("xlink:href"))
            .ok_or_else(|| "svg <use> is missing href".to_string())?;
        let target = doc.resolve_href(href)?;
        if self.active_uses.contains(&target) {
            return Err(format!("svg <use> reference cycle: {href}"));
        }
        let x = parse_length(node.attr("x")).unwrap_or(0.0);
        let y = parse_length(node.attr("y")).unwrap_or(0.0);
        let use_transform = transform.multiply(&Transform::translate(x, y));
        let target_node = &doc.nodes[target];
        self.active_uses.push(target);
        let result = match target_node.name.as_str() {
            "symbol" => {
                let width = parse_length(node.attr("width"));
                let height = parse_length(node.attr("height"));
                let viewbox = target_node.attr("viewBox").map(|raw| {
                    let values = parse_numbers(raw);
                    if values.len() >= 4 {
                        [values[0], values[1], values[2], values[3]]
                    } else {
                        [0.0, 0.0, 0.0, 0.0]
                    }
                });
                let fitted = match (viewbox, width, height) {
                    (Some(viewbox), Some(width), Some(height))
                        if viewbox[2] > 0.0 && viewbox[3] > 0.0 && width > 0.0 && height > 0.0 =>
                    {
                        use_transform.multiply(&viewbox_transform(width, height, Some(viewbox), 0))
                    }
                    _ => use_transform,
                };
                let symbol_style = apply_style(doc, style, target_node)?;
                let symbol_local = target_node
                    .attr("transform")
                    .map(parse_transform)
                    .unwrap_or_else(Transform::identity);
                let symbol_transform = fitted.multiply(&symbol_local);
                self.render_children(&target_node.children, &symbol_style, &symbol_transform, depth)
            }
            _ => self.render_node(target, style, &use_transform, depth),
        };
        self.active_uses.pop();
        result
    }

    fn build_coverage(
        &mut self,
        clip_reference: Option<&str>,
        mask_reference: Option<&str>,
        element_transform: &Transform,
        depth: usize,
    ) -> Result<Vec<u8>, String> {
        let pixel_count = (self.size as usize) * (self.size as usize);
        let mut coverage: Option<Vec<u8>> = None;
        if let Some(reference) = clip_reference {
            let id = parse_url_id(reference)
                .ok_or_else(|| format!("svg clip-path reference is invalid: {reference}"))?;
            let doc = self.doc;
            let Some(&index) = doc.ids.get(&id) else {
                return Err(format!("svg clip-path references unknown id: #{id}"));
            };
            if doc.nodes[index].name != "clippath" {
                return Err(format!("svg clip-path reference #{id} is not a clipPath"));
            }
            if doc.nodes[index]
                .attr("clipPathUnits")
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("objectBoundingBox"))
            {
                return Err(format!("svg clipPathUnits=objectBoundingBox is not supported: #{id}"));
            }
            let clip_local = doc.nodes[index]
                .attr("transform")
                .map(parse_transform)
                .unwrap_or_else(Transform::identity);
            let clip_transform = element_transform.multiply(&clip_local);
            let children = doc.nodes[index].children.clone();
            let saved = std::mem::replace(&mut self.canvas, Canvas::new(self.size, self.size));
            let result = self.render_clip_children(&children, &clip_transform, depth + 1);
            let mask_canvas = std::mem::replace(&mut self.canvas, saved);
            result?;
            coverage = Some(mask_canvas.pixels.chunks_exact(4).map(|pixel| pixel[3]).collect());
        }
        if let Some(reference) = mask_reference {
            let id = parse_url_id(reference)
                .ok_or_else(|| format!("svg mask reference is invalid: {reference}"))?;
            let doc = self.doc;
            let Some(&index) = doc.ids.get(&id) else {
                return Err(format!("svg mask references unknown id: #{id}"));
            };
            if doc.nodes[index].name != "mask" {
                return Err(format!("svg mask reference #{id} is not a mask"));
            }
            let alpha_only = style_value(&doc.nodes[index], "mask-type")
                .unwrap_or("luminance")
                .trim()
                .eq_ignore_ascii_case("alpha");
            let children = doc.nodes[index].children.clone();
            let saved = std::mem::replace(&mut self.canvas, Canvas::new(self.size, self.size));
            let result =
                self.render_children(&children, &Style::default(), element_transform, depth + 1);
            let mask_canvas = std::mem::replace(&mut self.canvas, saved);
            result?;
            let mask_alpha: Vec<u8> = mask_canvas
                .pixels
                .chunks_exact(4)
                .map(|pixel| {
                    let alpha = pixel[3] as f32 / 255.0;
                    let coverage = if alpha_only {
                        alpha
                    } else {
                        let luminance = (0.2126 * pixel[0] as f32
                            + 0.7152 * pixel[1] as f32
                            + 0.0722 * pixel[2] as f32)
                            / 255.0;
                        luminance * alpha
                    };
                    (coverage.clamp(0.0, 1.0) * 255.0).round() as u8
                })
                .collect();
            coverage = Some(match coverage {
                Some(existing) => existing
                    .into_iter()
                    .zip(mask_alpha)
                    .map(|(left, right)| ((left as u16 * right as u16 + 127) / 255) as u8)
                    .collect(),
                None => mask_alpha,
            });
        }
        Ok(coverage.unwrap_or_else(|| vec![255; pixel_count]))
    }

    fn render_clip_children(
        &mut self,
        children: &[usize],
        parent_transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        if depth > 64 {
            return Err("svg clipPath nesting is too deep".into());
        }
        let doc = self.doc;
        for &child in children {
            let node = &doc.nodes[child];
            match node.name.as_str() {
                "title" | "desc" | "metadata" => continue,
                "g" => {
                    if style_value(node, "clip-path").is_some() {
                        return Err("nested clip-path inside clipPath is not supported".into());
                    }
                    let local = node
                        .attr("transform")
                        .map(parse_transform)
                        .unwrap_or_else(Transform::identity);
                    self.render_clip_children(
                        &node.children,
                        &parent_transform.multiply(&local),
                        depth + 1,
                    )?;
                }
                "use" => {
                    let href = node
                        .attr("href")
                        .or_else(|| node.attr("xlink:href"))
                        .ok_or_else(|| "svg clipPath <use> is missing href".to_string())?;
                    let target = doc.resolve_href(href)?;
                    if self.active_uses.contains(&target) {
                        return Err(format!("svg <use> reference cycle: {href}"));
                    }
                    let x = parse_length(node.attr("x")).unwrap_or(0.0);
                    let y = parse_length(node.attr("y")).unwrap_or(0.0);
                    let local = node
                        .attr("transform")
                        .map(parse_transform)
                        .unwrap_or_else(Transform::identity);
                    let transform =
                        parent_transform.multiply(&Transform::translate(x, y)).multiply(&local);
                    self.active_uses.push(target);
                    let result = self.render_clip_target(target, &transform, depth + 1);
                    self.active_uses.pop();
                    result?;
                }
                "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                    self.render_clip_shape(node, parent_transform)?;
                }
                other => return Err(format!("svg clipPath child is not supported: <{other}>")),
            }
        }
        Ok(())
    }

    fn render_clip_shape(
        &mut self,
        node: &Node,
        parent_transform: &Transform,
    ) -> Result<(), String> {
        let subpaths = shape_subpaths(node)?;
        if subpaths.is_empty() {
            return Ok(());
        }
        let local = node.attr("transform").map(parse_transform).unwrap_or_else(Transform::identity);
        let transform = parent_transform.multiply(&local);
        let rule = match style_value(node, "clip-rule")
            .unwrap_or("nonzero")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "evenodd" => FillRule::EvenOdd,
            _ => FillRule::NonZero,
        };
        let mapped: Vec<Subpath> = subpaths
            .iter()
            .map(|subpath| Subpath {
                points: subpath.points.iter().map(|&point| transform.apply(point)).collect(),
                closed: subpath.closed,
            })
            .collect();
        let polygons: Vec<Vec<Point>> = mapped
            .iter()
            .filter(|subpath| subpath.points.len() >= 2)
            .map(|subpath| subpath.points.clone())
            .collect();
        let white = Paint { r: 255, g: 255, b: 255, a: 255 };
        self.canvas.fill_polygons(&polygons, rule, &|_| white);
        Ok(())
    }

    fn render_clip_target(
        &mut self,
        target: usize,
        transform: &Transform,
        depth: usize,
    ) -> Result<(), String> {
        let doc = self.doc;
        let node = &doc.nodes[target];
        match node.name.as_str() {
            "g" | "symbol" => {
                let local =
                    node.attr("transform").map(parse_transform).unwrap_or_else(Transform::identity);
                self.render_clip_children(&node.children, &transform.multiply(&local), depth)
            }
            "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon" => {
                self.render_clip_shape(node, transform)
            }
            "use" => self.render_clip_children(&[target], transform, depth),
            other => Err(format!("svg clipPath reference is not supported: <{other}>")),
        }
    }
}

fn rasterize_surface(svg: &str, px: u32) -> Result<Vec<u8>, String> {
    if px == 0 {
        return Err("svg target size must be positive".into());
    }
    let doc = parse_svg_document(svg)?;
    let root = &doc.nodes[doc.root];
    if root.name != "svg" {
        return Err("svg parse failed: missing <svg> root".into());
    }
    let viewbox = root.attr("viewBox").map(|raw| {
        let values = parse_numbers(raw);
        if values.len() >= 4 {
            [values[0], values[1], values[2], values[3]]
        } else {
            [0.0, 0.0, 0.0, 0.0]
        }
    });
    let width = parse_length(root.attr("width"))
        .filter(|value| *value > 0.0)
        .or_else(|| viewbox.map(|box_| box_[2]).filter(|value| *value > 0.0))
        .ok_or_else(|| "svg has empty size".to_string())?;
    let height = parse_length(root.attr("height"))
        .filter(|value| *value > 0.0)
        .or_else(|| viewbox.map(|box_| box_[3]).filter(|value| *value > 0.0))
        .ok_or_else(|| "svg has empty size".to_string())?;

    let gradients = parse_gradients(&doc, (width, height))?;

    let supersampled = px * SUPERSAMPLE;
    let view_transform = viewbox_transform(width, height, viewbox, px);
    let pixel_scale = Transform::scale(supersampled as f32 / width, supersampled as f32 / height);
    let base_transform = pixel_scale.multiply(&view_transform);

    let mut renderer = Renderer {
        doc: &doc,
        gradients: &gradients,
        canvas: Canvas::new(supersampled, supersampled),
        size: supersampled,
        active_uses: Vec::new(),
    };
    let root_style = apply_style(&doc, &Style::default(), root)?;
    let root_transform = match root.attr("transform") {
        Some(raw) => base_transform.multiply(&parse_transform(raw)),
        None => base_transform,
    };
    renderer.render_children(&root.children, &root_style, &root_transform, 0)?;

    let source = &renderer.canvas;
    let mut out = Canvas::new(px, px);
    let ss = SUPERSAMPLE;
    for y in 0..px {
        for x in 0..px {
            let mut r = 0u32;
            let mut g = 0u32;
            let mut b = 0u32;
            let mut a = 0u32;
            for sy in 0..ss {
                for sx in 0..ss {
                    let index = (((y * ss + sy) * supersampled + (x * ss + sx)) * 4) as usize;
                    let pixel = &source.pixels[index..index + 4];
                    let alpha = pixel[3] as u32;
                    r += pixel[0] as u32 * alpha;
                    g += pixel[1] as u32 * alpha;
                    b += pixel[2] as u32 * alpha;
                    a += alpha;
                }
            }
            let total = (ss * ss) as u32;
            let out_index = ((y * px + x) * 4) as usize;
            if a == 0 {
                out.pixels[out_index..out_index + 4].fill(0);
            } else {
                out.pixels[out_index] = (r / a) as u8;
                out.pixels[out_index + 1] = (g / a) as u8;
                out.pixels[out_index + 2] = (b / a) as u8;
                out.pixels[out_index + 3] = (a / total) as u8;
            }
        }
    }
    Ok(out.pixels)
}

/// Rasterize SVG markup to a square RGBA PNG of `px` × `px`.
pub fn rasterize_svg_png(svg: &str, px: u32) -> Result<Vec<u8>, String> {
    let pixels = rasterize_surface(svg, px)?;
    encode_png_rgba(px, px, &pixels).map_err(|error| format!("png encode failed: {error}"))
}

fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let expected = (width as usize) * (height as usize) * 4;
    if rgba.len() != expected {
        return Err(format!("expected {expected} bytes, got {}", rgba.len()));
    }
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    for row in 0..height as usize {
        raw.push(0); // filter: None
        let start = row * width as usize * 4;
        raw.extend_from_slice(&rgba[start..start + width as usize * 4]);
    }
    let mut zlib = Vec::new();
    zlib.extend_from_slice(&[0x78, 0x01]);
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk = (raw.len() - offset).min(65_535);
        let last = offset + chunk >= raw.len();
        zlib.push(if last { 1 } else { 0 });
        let len = chunk as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk]);
        offset += chunk;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_chunk(&mut png, *b"IHDR", &ihdr);
    write_chunk(&mut png, *b"IDAT", &zlib);
    write_chunk(&mut png, *b"IEND", &[]);
    Ok(png)
}

fn write_chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    png.extend_from_slice(&kind);
    png.extend_from_slice(data);
    let mut crc_input = Vec::with_capacity(4 + data.len());
    crc_input.extend_from_slice(&kind);
    crc_input.extend_from_slice(data);
    png.extend_from_slice(&crc32(&crc_input).to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in data {
        a = (a + byte as u32) % MOD;
        b = (b + a) % MOD;
    }
    (b << 16) | a
}

#[cfg(test)]
mod tests {
    use super::{
        Point, decode_entities, encode_png_rgba, parse_color, parse_path_data, rasterize_surface,
    };

    #[test]
    fn rasterizes_rect_to_rgba_with_alpha_supersampling() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><rect width="24" height="24" fill="#ff0000"/></svg>"##;
        let pixels = rasterize_surface(svg, 8).unwrap();
        assert_eq!(pixels.len(), 8 * 8 * 4);
        assert_eq!(&pixels[0..4], &[255, 0, 0, 255]);
        assert_eq!(&pixels[(7 * 8 + 7) * 4..][..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn rasterizes_circle_and_rounded_rect_with_transparent_corners() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="0" y="0" width="10" height="10" rx="5" fill="#00ff00"/></svg>"##;
        let pixels = rasterize_surface(svg, 10).unwrap();
        assert_eq!(pixels[3], 0, "corner of rounded rect should be transparent");
        assert_eq!(pixels[(5 * 10 + 5) * 4], 0);
        assert_eq!(pixels[(5 * 10 + 5) * 4 + 1], 255, "center should be green");
    }

    #[test]
    fn parses_path_commands_and_entities_and_colors() {
        let subpaths = parse_path_data("M0 0 L10 0 L10 10 Z M2 2 h4 v4 z");
        assert_eq!(subpaths.len(), 2);
        assert!(subpaths[0].closed);
        assert_eq!(subpaths[1].points.len(), 3);
        assert_eq!(subpaths[1].points[0], Point::new(2.0, 2.0));
        assert_eq!(subpaths[1].points[2], Point::new(6.0, 6.0));
        assert_eq!(decode_entities("a &amp; &#x41; &lt;"), "a & A <");
        assert_eq!(parse_color("#0f08"), Some(Some(super::Paint { r: 0, g: 255, b: 0, a: 136 })));
        assert_eq!(parse_color("none"), Some(None));
        assert_eq!(
            parse_color("rgb(255, 0, 0)"),
            Some(Some(super::Paint { r: 255, g: 0, b: 0, a: 255 }))
        );
        assert_eq!(parse_color("not-a-color"), None);
    }

    #[test]
    fn encodes_valid_png_structure() {
        let rgba = vec![10u8; 4 * 4 * 4];
        let png = encode_png_rgba(4, 4, &rgba).unwrap();
        assert_eq!(&png[0..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        assert!(png.windows(4).any(|window| window == b"IDAT"));
        assert!(png.windows(4).any(|window| window == b"IEND"));
    }

    #[test]
    fn rejects_missing_svg_or_empty_size() {
        assert!(rasterize_surface("<div/>", 8).is_err());
        assert!(rasterize_surface("<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>", 8).is_err());
    }

    fn pixel_at(pixels: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let index = ((y * width + x) * 4) as usize;
        [pixels[index], pixels[index + 1], pixels[index + 2], pixels[index + 3]]
    }

    #[test]
    fn clips_shapes_through_referenced_clip_path() {
        let svg = r##"<svg viewBox="0 0 10 10"><defs><clipPath id="left"><rect width="5" height="10"/></clipPath></defs><rect width="10" height="10" fill="#ff0000" clip-path="url(#left)"/></svg>"##;
        let pixels = rasterize_surface(svg, 10).unwrap();
        assert_eq!(pixel_at(&pixels, 10, 2, 5), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&pixels, 10, 8, 5)[3], 0);
    }

    #[test]
    fn renders_use_references_with_inherited_paint() {
        let svg = r##"<svg viewBox="0 0 10 10"><defs><path id="box" d="M0 0 H10 V10 H0 Z"/></defs><use href="#box" fill="#ff0000"/></svg>"##;
        let pixels = rasterize_surface(svg, 10).unwrap();
        assert_eq!(pixel_at(&pixels, 10, 2, 5), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&pixels, 10, 8, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn rejects_use_and_gradient_cycles() {
        let cycle = r##"<svg viewBox="0 0 10 10"><g id="loop"><use href="#loop"/></g></svg>"##;
        let error = rasterize_surface(cycle, 10).unwrap_err();
        assert!(error.contains("cycle"), "{error}");
        let gradient_cycle = r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="a" href="#b"/><linearGradient id="b" href="#a"/></defs><rect width="10" height="10" fill="url(#a)"/></svg>"##;
        assert!(rasterize_surface(gradient_cycle, 10).is_err());
    }

    #[test]
    fn paints_linear_and_radial_gradients() {
        let linear = r##"<svg viewBox="0 0 10 10"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#0000ff"/></linearGradient></defs><rect width="10" height="10" fill="url(#g)"/></svg>"##;
        let pixels = rasterize_surface(linear, 10).unwrap();
        let left = pixel_at(&pixels, 10, 2, 5);
        let right = pixel_at(&pixels, 10, 8, 5);
        assert!(left[0] > 170 && left[2] < 90, "left={left:?}");
        assert!(right[0] < 90 && right[2] > 170, "right={right:?}");

        let radial = r##"<svg viewBox="0 0 10 10"><defs><radialGradient id="r"><stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#000000"/></radialGradient></defs><rect width="10" height="10" fill="url(#r)"/></svg>"##;
        let pixels = rasterize_surface(radial, 10).unwrap();
        assert!(pixel_at(&pixels, 10, 5, 5)[0] > 200);
        assert!(pixel_at(&pixels, 10, 0, 0)[0] < 60);
    }

    #[test]
    fn applies_luminance_mask_to_element() {
        let svg = r##"<svg viewBox="0 0 10 10"><defs><mask id="m"><rect width="5" height="10" fill="#ffffff"/></mask></defs><rect width="10" height="10" fill="#ff0000" mask="url(#m)"/></svg>"##;
        let pixels = rasterize_surface(svg, 10).unwrap();
        assert_eq!(pixel_at(&pixels, 10, 2, 5), [255, 0, 0, 255]);
        assert_eq!(pixel_at(&pixels, 10, 8, 5)[3], 0);
    }

    #[test]
    fn reports_unsupported_or_unresolved_svg_content() {
        let unknown_element = r##"<svg viewBox="0 0 10 10"><text>hola</text></svg>"##;
        assert!(rasterize_surface(unknown_element, 10).unwrap_err().contains("not supported"));
        let missing_paint = r##"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="url(#missing)"/></svg>"##;
        assert!(rasterize_surface(missing_paint, 10).unwrap_err().contains("unknown id"));
        let clip_not_found = r##"<svg viewBox="0 0 10 10"><rect width="10" height="10" clip-path="url(#missing)"/></svg>"##;
        assert!(rasterize_surface(clip_not_found, 10).unwrap_err().contains("unknown id"));
        let style_element = r##"<svg viewBox="0 0 10 10"><style>.a{fill:red}</style><rect class="a" width="10" height="10"/></svg>"##;
        assert!(rasterize_surface(style_element, 10).unwrap_err().contains("<style>"));
    }
}
