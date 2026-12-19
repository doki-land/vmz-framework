//! JSON5 author-data parser and printer.
//!
//! In-tree replacement for the external `json5` crate over the syntax VMZ
//! authors use: `//` and `/* */` comments, unquoted identifier keys, single or
//! double quoted strings with escapes, trailing commas, `+` signs, leading or
//! trailing decimal points, hex integers and exponents. Non-finite numbers
//! (`Infinity` / `NaN`) are rejected because `serde_json::Value` cannot carry
//! them. The printer is deterministic: two-space indent, unquoted legal keys,
//! strict JSON scalars.

use std::fmt;

use serde::Serialize;
use serde_json::{Map, Number, Value};

/// JSON5 parse or print failure with source position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Json5Error {
    message: String,
    line: usize,
    column: usize,
}

impl Json5Error {
    fn at(message: impl Into<String>, line: usize, column: usize) -> Self {
        Self { message: message.into(), line, column }
    }

    /// One-based line number.
    pub fn line(&self) -> usize {
        self.line
    }

    /// One-based column number.
    pub fn column(&self) -> usize {
        self.column
    }
}

impl fmt::Display for Json5Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {} column {}: {}", self.line, self.column, self.message)
    }
}

impl std::error::Error for Json5Error {}

/// Parse a JSON5 document into a `serde_json::Value`.
pub fn parse(source: &str) -> Result<Value, Json5Error> {
    let mut parser = Parser::new(source);
    parser.skip_ws()?;
    let value = parser.parse_value()?;
    parser.skip_ws()?;
    if !parser.eof() {
        return Err(parser.error("unexpected trailing input"));
    }
    Ok(value)
}

/// Print a JSON5 value: two-space indent, legal identifier keys unquoted.
pub fn to_string<T: Serialize>(value: &T) -> Result<String, Json5Error> {
    let value = serde_json::to_value(value)
        .map_err(|error| Json5Error::at(format!("serialize failed: {error}"), 1, 1))?;
    let mut out = String::new();
    write_value(&value, 0, &mut out);
    Ok(out)
}

fn write_value(value: &Value, indent: usize, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(number) => out.push_str(&number.to_string()),
        Value::String(text) => out.push_str(&quote_string(text)),
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Array(items) => {
            out.push_str("[\n");
            for (index, item) in items.iter().enumerate() {
                push_indent(out, indent + 2);
                write_value(item, indent + 2, out);
                if index + 1 < items.len() {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(out, indent);
            out.push(']');
        }
        Value::Object(map) if map.is_empty() => out.push_str("{}"),
        Value::Object(map) => {
            out.push_str("{\n");
            let total = map.len();
            for (index, (key, item)) in map.iter().enumerate() {
                push_indent(out, indent + 2);
                if is_identifier_key(key) {
                    out.push_str(key);
                } else {
                    out.push_str(&quote_string(key));
                }
                out.push_str(": ");
                write_value(item, indent + 2, out);
                if index + 1 < total {
                    out.push(',');
                }
                out.push('\n');
            }
            push_indent(out, indent);
            out.push('}');
        }
    }
}

fn push_indent(out: &mut String, indent: usize) {
    for _ in 0..indent {
        out.push(' ');
    }
}

fn quote_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}

fn is_identifier_key(key: &str) -> bool {
    let mut chars = key.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let start_ok = first.is_ascii_alphabetic() || first == '_' || first == '$' || first.is_alphabetic();
    if !start_ok {
        return false;
    }
    chars.all(|ch| {
        ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' || ch.is_alphanumeric()
    })
}

struct Parser<'a> {
    source: &'a str,
    position: usize,
    line: usize,
    column: usize,
}

impl<'a> Parser<'a> {
    fn new(source: &'a str) -> Self {
        Self { source, position: 0, line: 1, column: 1 }
    }

    fn eof(&self) -> bool {
        self.position >= self.source.len()
    }

    fn peek(&self) -> Option<char> {
        self.source[self.position..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.position += ch.len_utf8();
        if ch == '\n' {
            self.line += 1;
            self.column = 1;
        } else {
            self.column += 1;
        }
        Some(ch)
    }

    fn error(&self, message: impl Into<String>) -> Json5Error {
        Json5Error::at(message, self.line, self.column)
    }

    fn skip_ws(&mut self) -> Result<(), Json5Error> {
        loop {
            let Some(ch) = self.peek() else {
                return Ok(());
            };
            if ch.is_whitespace() || ch == '\u{feff}' {
                self.bump();
                continue;
            }
            if ch == '/' {
                let mut clone = self.source[self.position..].chars();
                clone.next();
                match clone.next() {
                    Some('/') => {
                        while let Some(c) = self.peek() {
                            if c == '\n' || c == '\r' || c == '\u{2028}' || c == '\u{2029}' {
                                break;
                            }
                            self.bump();
                        }
                        continue;
                    }
                    Some('*') => {
                        let (line, column) = (self.line, self.column);
                        self.bump();
                        self.bump();
                        let mut closed = false;
                        while let Some(c) = self.bump() {
                            if c == '*' && self.peek() == Some('/') {
                                self.bump();
                                closed = true;
                                break;
                            }
                        }
                        if !closed {
                            return Err(Json5Error::at("unterminated block comment", line, column));
                        }
                        continue;
                    }
                    _ => return Ok(()),
                }
            }
            return Ok(());
        }
    }

    fn parse_value(&mut self) -> Result<Value, Json5Error> {
        self.skip_ws()?;
        match self.peek() {
            None => Err(self.error("unexpected end of input")),
            Some('{') => self.parse_object(),
            Some('[') => self.parse_array(),
            Some('"') | Some('\'') => self.parse_string().map(Value::String),
            Some('t') => self.expect_keyword("true", Value::Bool(true)),
            Some('f') => self.expect_keyword("false", Value::Bool(false)),
            Some('n') => self.expect_keyword("null", Value::Null),
            Some(ch) if ch == '+' || ch == '-' || ch == '.' || ch.is_ascii_digit() => {
                self.parse_number()
            }
            Some('I') | Some('N') => {
                Err(self.error("non-finite numbers (Infinity/NaN) are not supported"))
            }
            Some(ch) => Err(self.error(format!("unexpected character '{ch}'"))),
        }
    }

    fn expect_keyword(&mut self, keyword: &str, value: Value) -> Result<Value, Json5Error> {
        let rest = &self.source[self.position..];
        if rest.starts_with(keyword) {
            let next = rest[keyword.len()..].chars().next();
            if next.is_none_or(|ch| !(ch.is_alphanumeric() || ch == '_' || ch == '$')) {
                for _ in keyword.chars() {
                    self.bump();
                }
                return Ok(value);
            }
        }
        Err(self.error(format!("expected '{keyword}'")))
    }

    fn parse_object(&mut self) -> Result<Value, Json5Error> {
        self.bump(); // {
        let mut map = Map::new();
        loop {
            self.skip_ws()?;
            match self.peek() {
                Some('}') => {
                    self.bump();
                    return Ok(Value::Object(map));
                }
                None => return Err(self.error("unterminated object")),
                Some('"') | Some('\'') => {
                    let key = self.parse_string()?;
                    self.skip_ws()?;
                    if self.bump() != Some(':') {
                        return Err(self.error("expected ':' after object key"));
                    }
                    let value = self.parse_value()?;
                    map.insert(key, value);
                }
                Some(ch) if is_identifier_start(ch) => {
                    let key = self.parse_identifier();
                    self.skip_ws()?;
                    if self.bump() != Some(':') {
                        return Err(self.error("expected ':' after object key"));
                    }
                    let value = self.parse_value()?;
                    map.insert(key, value);
                }
                Some(ch) => return Err(self.error(format!("unexpected character '{ch}' in object"))),
            }
            self.skip_ws()?;
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some('}') => {
                    self.bump();
                    return Ok(Value::Object(map));
                }
                None => return Err(self.error("unterminated object")),
                Some(ch) => return Err(self.error(format!("expected ',' or '}}' got '{ch}'"))),
            }
        }
    }

    fn parse_identifier(&mut self) -> String {
        let mut out = String::new();
        if let Some(ch) = self.peek() {
            if is_identifier_start(ch) {
                out.push(ch);
                self.bump();
            }
        }
        while let Some(ch) = self.peek() {
            if is_identifier_continue(ch) {
                out.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        out
    }

    fn parse_array(&mut self) -> Result<Value, Json5Error> {
        self.bump(); // [
        let mut items = Vec::new();
        loop {
            self.skip_ws()?;
            match self.peek() {
                Some(']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                None => return Err(self.error("unterminated array")),
                _ => {
                    items.push(self.parse_value()?);
                }
            }
            self.skip_ws()?;
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some(']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                None => return Err(self.error("unterminated array")),
                Some(ch) => return Err(self.error(format!("expected ',' or ']' got '{ch}'"))),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, Json5Error> {
        let quote = self.bump().ok_or_else(|| self.error("unterminated string"))?;
        let mut out = String::new();
        while let Some(ch) = self.bump() {
            if ch == quote {
                return Ok(out);
            }
            if ch == '\n' || ch == '\r' {
                return Err(self.error("unescaped line break in string"));
            }
            if ch != '\\' {
                out.push(ch);
                continue;
            }
            let Some(escape) = self.bump() else {
                return Err(self.error("unterminated string escape"));
            };
            match escape {
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                'b' => out.push('\u{0008}'),
                'f' => out.push('\u{000c}'),
                'v' => out.push('\u{000b}'),
                '0' => out.push('\0'),
                'x' => out.push(self.parse_hex_escape(2)?),
                'u' => {
                    if self.peek() == Some('{') {
                        self.bump();
                        let mut digits = String::new();
                        let mut closed = false;
                        while let Some(ch) = self.peek() {
                            if ch == '}' {
                                self.bump();
                                closed = true;
                                break;
                            }
                            if !ch.is_ascii_hexdigit() {
                                return Err(self.error("invalid unicode escape"));
                            }
                            digits.push(ch);
                            self.bump();
                        }
                        if !closed || digits.is_empty() || digits.len() > 6 {
                            return Err(self.error("invalid unicode escape"));
                        }
                        let code = u32::from_str_radix(&digits, 16)
                            .map_err(|_| self.error("invalid unicode escape"))?;
                        out.push(
                            char::from_u32(code).ok_or_else(|| self.error("invalid unicode scalar"))?,
                        );
                    } else {
                        out.push(self.parse_hex_escape(4)?);
                    }
                }
                '\n' => {}
                '\r' => {
                    if self.peek() == Some('\n') {
                        self.bump();
                    }
                }
                other if other.is_ascii_digit() => {
                    return Err(self.error("numeric escape must be \\0 without following digit"));
                }
                other => out.push(other),
            }
        }
        Err(self.error("unterminated string"))
    }

    fn parse_hex_escape(&mut self, digits: usize) -> Result<char, Json5Error> {
        let mut value = 0u32;
        for _ in 0..digits {
            let Some(ch) = self.bump() else {
                return Err(self.error("truncated hex escape"));
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(self.error("invalid hex escape"));
            };
            value = value * 16 + digit;
        }
        char::from_u32(value).ok_or_else(|| self.error("invalid unicode scalar"))
    }

    fn parse_number(&mut self) -> Result<Value, Json5Error> {
        let start = self.position;
        let mut sign = 1i64;
        if matches!(self.peek(), Some('+') | Some('-')) {
            if self.peek() == Some('-') {
                sign = -1;
            }
            self.bump();
        }

        let rest = &self.source[self.position..];
        if rest.starts_with("0x") || rest.starts_with("0X") {
            self.bump();
            self.bump();
            let digits_start = self.position;
            while let Some(ch) = self.peek() {
                if ch.is_ascii_hexdigit() {
                    self.bump();
                } else {
                    break;
                }
            }
            if self.position == digits_start {
                return Err(self.error("expected hex digits"));
            }
            let digits = &self.source[digits_start..self.position];
            let unsigned = u64::from_str_radix(digits, 16)
                .map_err(|_| self.error("hex integer out of range"))?;
            let value = if sign < 0 {
                if unsigned > (i64::MAX as u64) + 1 {
                    return Err(self.error("hex integer out of range"));
                }
                (unsigned as i128) * -1
            } else {
                i128::from(unsigned)
            };
            return Ok(Value::Number(integer_number(value)?));
        }

        let mut saw_digit = false;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() {
                saw_digit = true;
                self.bump();
            } else {
                break;
            }
        }
        let mut is_float = false;
        if self.peek() == Some('.') {
            is_float = true;
            self.bump();
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() {
                    saw_digit = true;
                    self.bump();
                } else {
                    break;
                }
            }
        }
        if !saw_digit {
            return Err(self.error("invalid number"));
        }
        if matches!(self.peek(), Some('e') | Some('E')) {
            is_float = true;
            self.bump();
            if matches!(self.peek(), Some('+') | Some('-')) {
                self.bump();
            }
            let exp_start = self.position;
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() {
                    self.bump();
                } else {
                    break;
                }
            }
            if self.position == exp_start {
                return Err(self.error("expected exponent digits"));
            }
        }
        if let Some(ch) = self.peek() {
            if ch.is_alphanumeric() || ch == '_' || ch == '$' {
                return Err(self.error("invalid character after number"));
            }
        }
        let raw = &self.source[start..self.position];
        if !is_float {
            if let Ok(value) = raw.parse::<i64>() {
                return Ok(Value::Number(Number::from(value)));
            }
            if let Ok(value) = raw.parse::<u64>() {
                return Ok(Value::Number(Number::from(value)));
            }
        }
        let value = raw
            .parse::<f64>()
            .map_err(|_| self.error("invalid number literal"))?;
        let number = Number::from_f64(value)
            .ok_or_else(|| self.error("number is out of representable range"))?;
        Ok(Value::Number(number))
    }
}

fn integer_number(value: i128) -> Result<Number, Json5Error> {
    if let Ok(value) = i64::try_from(value) {
        return Ok(Number::from(value));
    }
    if let Ok(value) = u64::try_from(value) {
        return Ok(Number::from(value));
    }
    Err(Json5Error::at("integer out of range", 1, 1))
}

fn is_identifier_start(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_' || ch == '$' || ch.is_alphabetic()
}

fn is_identifier_continue(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' || ch.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::{parse, to_string};
    use serde_json::json;

    #[test]
    fn parses_comments_unquoted_keys_trailing_commas_and_single_quotes() {
        let value = parse(
            "{\n  // comment\n  foo: 42,\n  'bar': 'baz',\n  list: [1, 2,],\n  /* block */\n}\n",
        )
        .unwrap();
        assert_eq!(value, json!({ "foo": 42, "bar": "baz", "list": [1, 2] }));
    }

    #[test]
    fn parses_number_forms_and_escapes() {
        let value = parse("{ hex: 0x10, plus: +3, lead: .5, trail: 5., exp: 1e2, neg: -7, s: 'a\\nb\\x41\\u0042' }").unwrap();
        assert_eq!(value["hex"], 16);
        assert_eq!(value["plus"], 3);
        assert_eq!(value["lead"], 0.5);
        assert_eq!(value["trail"], 5.0);
        assert_eq!(value["exp"], 100.0);
        assert_eq!(value["neg"], -7);
        assert_eq!(value["s"], "a\nbAB");
    }

    #[test]
    fn rejects_non_finite_numbers_with_position() {
        let error = parse("{ a: Infinity }").unwrap_err();
        assert!(error.line() >= 1);
        assert!(error.to_string().contains("non-finite"));
        let error = parse("{ a: 1, b: }").unwrap_err();
        assert!(error.to_string().contains("line 1"));
    }

    #[test]
    fn prints_deterministic_identifiers_and_roundtrips() {
        let value = json!({ "foo": 42, "with space": "x", "nested": { "ok": true }, "list": [1, "a"] });
        let text = to_string(&value).unwrap();
        assert!(text.contains("  foo: 42,"), "{text}");
        assert!(text.contains("\"with space\": \"x\""), "{text}");
        assert_eq!(parse(&text).unwrap(), value);
    }
}
