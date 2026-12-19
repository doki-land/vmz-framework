//! TypeScript type erasure over the `data.text` TypeScript lexer token stream.
//!
//! `data.text`'s TypeScript parser does not materialize class member annotations,
//! parameter annotations or return types as CST/AST nodes, so those ranges
//! cannot be removed through syntax-node spans. Erasure therefore runs on
//! lexer tokens: it deletes type-only ranges and keeps every other source byte,
//! which preserves formatting, comments and line numbering.

use data_text_core::{Lexer, NoLexerCache, SourceText};
use data_text_typescript::{TypeScriptLanguage, TypeScriptLexer, TypeScriptTokenType as T};

/// A significant (non-trivia) lexer token.
#[derive(Clone, Copy)]
struct Token {
    kind: T,
    start: usize,
    end: usize,
}

/// Removed type range.
struct TypeSpan {
    /// Index of the first token after the type.
    next: usize,
    /// Byte offset where the type ends.
    end: usize,
}

/// One `{ ... }` import / export specifier list with inline `type` specifiers
/// removed.
struct SpecifierList {
    /// Token index of the closing `}`.
    close: usize,
    /// Whether at least one inline type specifier was removed.
    removed: bool,
    /// Number of specifiers left in the list.
    remaining: usize,
}

/// One specifier between two commas of an import / export list.
#[derive(Clone, Copy)]
struct SpecItem {
    first: usize,
    last: usize,
    /// Token index of the comma before the specifier.
    leading_comma: Option<usize>,
    /// Token index of the comma after the specifier.
    trailing_comma: Option<usize>,
}

#[derive(Clone, Copy)]
enum FrameKind {
    ClassBody,
    Block,
    ObjectLiteral,
    Params,
    Paren,
    Bracket,
}

struct Frame {
    kind: FrameKind,
    /// Number of `?` tokens still waiting for their `:` in a ternary.
    ternary: usize,
}

/// Erase TypeScript-only syntax from `source` and return JavaScript.
///
/// Returns an error for syntax that cannot be erased without changing runtime
/// behavior, such as `enum` and `namespace`. Ambient `declare` forms — including
/// `declare global`, `declare module` and `declare namespace` — are type-only and
/// are erased with the rest of the declaration.
pub fn erase_types(source: &str) -> Result<String, String> {
    Ok(erase_types_with_deletions(source)?.0)
}

/// Erase TypeScript syntax and report the removed byte ranges.
///
/// The ranges are sorted and merged, so they can be used to map erased output
/// offsets back to the original source and to keep the minifier from emitting
/// type-only tokens.
pub fn erase_types_with_deletions(source: &str) -> Result<(String, Vec<(usize, usize)>), String> {
    let text = SourceText::new(source);
    let language = TypeScriptLanguage::default();
    let lexer = TypeScriptLexer::new(&language);
    let mut cache = NoLexerCache;
    let lexed = lexer.lex(&text, &[], &mut cache);
    let tokens =
        lexed.result.map_err(|error| format!("`data.text` TypeScript lexer failed: {error:?}"))?;
    let mut significant = Vec::with_capacity(tokens.len());
    for token in tokens.iter() {
        if is_trivia(token.kind) {
            continue;
        }
        if token.kind == T::Eof {
            break;
        }
        if token.kind == T::Error {
            return Err(format!(
                "`data.text` TypeScript lexer rejected byte offset {}",
                token.span.start
            ));
        }
        significant.push(Token { kind: token.kind, start: token.span.start, end: token.span.end });
    }
    Eraser { source, tokens: significant, deletions: Vec::new() }.run()
}
struct Eraser<'a> {
    source: &'a str,
    tokens: Vec<Token>,
    deletions: Vec<(usize, usize)>,
}

impl<'a> Eraser<'a> {
    fn run(mut self) -> Result<(String, Vec<(usize, usize)>), String> {
        let mut frames: Vec<Frame> = Vec::new();
        let mut pending_class = false;
        let mut var_decl_depth: Option<usize> = None;
        let mut case_head = false;
        let mut root_ternary = 0usize;
        let mut i = 0usize;
        while i < self.tokens.len() {
            let token = self.tokens[i];
            let prev = i.checked_sub(1).map(|index| self.tokens[index].kind);
            let frame = frames.last().map(|frame| frame.kind);
            if let Some(depth) = var_decl_depth {
                if depth >= frames.len() && i > 0 {
                    let previous = self.tokens[i - 1];
                    if self.has_newline(previous.end, token.start)
                        && ends_statement(previous.kind)
                        && !continues_expression(token.kind)
                    {
                        var_decl_depth = None;
                    }
                }
            }
            match token.kind {
                T::Semicolon => {
                    if var_decl_depth.is_some_and(|depth| depth >= frames.len()) {
                        var_decl_depth = None;
                    }
                    case_head = false;
                    i += 1;
                }
                T::Case | T::Default => {
                    // `.case` / `.default` 是合法成员名：点访问后不得进入
                    // case 标签状态，否则后续冒号会被误当 case 冒号吞掉。
                    if !self.is_member_name(i) {
                        case_head = true;
                    }
                    i += 1;
                }
                T::Import => {
                    if self.kind(i + 1) == Some(T::Type) {
                        let end = self.statement_end(i);
                        self.delete_to(i, end);
                        i = end;
                        continue;
                    }
                    if let Some(open) = self.import_specifier_brace(i) {
                        let list = self.erase_specifier_list(open)?;
                        let clause_binding = self.tokens[i + 1..open]
                            .iter()
                            .any(|token| matches!(token.kind, T::IdentifierName | T::Star));
                        if list.removed && list.remaining == 0 && !clause_binding {
                            let end = self.statement_end(i);
                            self.delete_to(i, end);
                            i = end;
                            continue;
                        }
                        i = list.close + 1;
                        continue;
                    }
                    i += 1;
                }
                T::Export => {
                    if self.kind(i + 1) == Some(T::LeftBrace) {
                        let list = self.erase_specifier_list(i + 1)?;
                        if list.removed && list.remaining == 0 {
                            let end = self.statement_end(i);
                            self.delete_to(i, end);
                            i = end;
                            continue;
                        }
                        i = list.close + 1;
                        continue;
                    }
                    i += 1;
                }
                T::Interface => {
                    let statement_start = matches!(
                        prev,
                        None | Some(
                            T::Semicolon | T::LeftBrace | T::RightBrace | T::Export | T::Default
                        )
                    );
                    if !statement_start {
                        i += 1;
                        continue;
                    }
                    let start = if prev == Some(T::Export) {
                        self.tokens[i - 1].start
                    } else {
                        token.start
                    };
                    let Some(body) = self.find_body_brace(i + 1) else {
                        return Err("type erasure cannot find an `interface` body to remove".into());
                    };
                    let Some(close) = self.matching(body) else {
                        return Err("type erasure found an unterminated `interface` body".into());
                    };
                    self.delete(start, self.tokens[close].end);
                    i = close + 1;
                }
                T::Type => {
                    let alias = matches!(self.kind(i + 1), Some(T::IdentifierName));
                    let reexport = self.kind(i + 1) == Some(T::LeftBrace);
                    if !alias && !reexport {
                        i += 1;
                        continue;
                    }
                    let start = if prev == Some(T::Export) {
                        self.tokens[i - 1].start
                    } else {
                        token.start
                    };
                    let end = if reexport {
                        self.statement_end(i)
                    } else {
                        let Some(equal) = (i + 1..self.tokens.len()).find(|&index| {
                            matches!(
                                self.tokens[index].kind,
                                T::Equal | T::Semicolon | T::LeftBrace
                            )
                        }) else {
                            i += 1;
                            continue;
                        };
                        if self.tokens[equal].kind != T::Equal {
                            i += 1;
                            continue;
                        }
                        match self.type_end(equal + 1, false) {
                            Some(span) if self.kind(span.next) == Some(T::Semicolon) => {
                                span.next + 1
                            }
                            Some(span) => span.next,
                            None => equal + 1,
                        }
                    };
                    let end_byte = if end == 0 { token.end } else { self.tokens[end - 1].end };
                    self.delete(start, end_byte);
                    i = end;
                }
                T::Declare => {
                    let statement_start = matches!(
                        prev,
                        None | Some(T::Semicolon | T::LeftBrace | T::RightBrace | T::Export)
                    );
                    let declares = matches!(
                        self.kind(i + 1),
                        Some(
                            T::IdentifierName
                                | T::StringLiteral
                                | T::Class
                                | T::Function
                                | T::Const
                                | T::Let
                                | T::Var
                                | T::Namespace
                                | T::Global
                        )
                    );
                    if statement_start && declares {
                        // Ambient `declare global` / `declare module` / `declare namespace`
                        // blocks are type-only: erase the whole statement like any other
                        // `declare` form instead of rejecting it.
                        let end = self.statement_end(i);
                        self.delete_to(i, end);
                        i = end;
                        continue;
                    }
                    i += 1;
                }
                T::Enum | T::Namespace => {
                    let statement_start = matches!(
                        prev,
                        None | Some(
                            T::Semicolon | T::LeftBrace | T::RightBrace | T::Export | T::Declare
                        )
                    );
                    let declares =
                        matches!(self.kind(i + 1), Some(T::IdentifierName | T::StringLiteral));
                    if statement_start && declares {
                        let keyword = if token.kind == T::Enum { "enum" } else { "namespace" };
                        return Err(format!(
                            "type erasure does not support `{keyword}` declarations"
                        ));
                    }
                    i += 1;
                }
                T::Class => {
                    // `.class` 是合法成员名，不进入类头追踪。
                    if !self.is_member_name(i) {
                        pending_class = true;
                    }
                    i += 1;
                }
                T::Implements => {
                    let header = pending_class
                        || matches!(
                            prev,
                            Some(T::IdentifierName | T::RightParen | T::RightBrace | T::Greater)
                        );
                    if !header {
                        i += 1;
                        continue;
                    }
                    let brace = (i + 1..self.tokens.len())
                        .find(|&index| self.tokens[index].kind == T::LeftBrace);
                    if let Some(brace) = brace {
                        let interrupted = self.tokens[i + 1..brace]
                            .iter()
                            .any(|token| matches!(token.kind, T::Semicolon | T::RightBrace));
                        if !interrupted {
                            self.delete(token.start, self.tokens[brace].start);
                            i = brace;
                            continue;
                        }
                    }
                    i += 1;
                }
                T::LeftBrace => {
                    let kind = if pending_class {
                        pending_class = false;
                        FrameKind::ClassBody
                    } else if is_object_literal_brace(prev) {
                        FrameKind::ObjectLiteral
                    } else {
                        FrameKind::Block
                    };
                    frames.push(Frame { kind, ternary: 0 });
                    case_head = false;
                    i += 1;
                }
                T::RightBrace => {
                    frames.pop();
                    if var_decl_depth.is_some_and(|depth| depth > frames.len()) {
                        var_decl_depth = None;
                    }
                    case_head = false;
                    i += 1;
                }
                T::LeftParen => {
                    let kind = if self.is_params_paren(i, prev) {
                        FrameKind::Params
                    } else {
                        FrameKind::Paren
                    };
                    frames.push(Frame { kind, ternary: 0 });
                    i += 1;
                }
                T::RightParen => {
                    if matches!(frame, Some(FrameKind::Params | FrameKind::Paren)) {
                        frames.pop();
                    }
                    i += 1;
                }
                T::LeftBracket => {
                    frames.push(Frame { kind: FrameKind::Bracket, ternary: 0 });
                    i += 1;
                }
                T::RightBracket => {
                    if matches!(frame, Some(FrameKind::Bracket)) {
                        frames.pop();
                    }
                    i += 1;
                }
                T::Less => {
                    let adjacent = i > 0
                        && self.tokens[i - 1].kind == T::IdentifierName
                        && self.tokens[i - 1].end == token.start;
                    let Some(close) = self.matching_angle(i) else {
                        i += 1;
                        continue;
                    };
                    let continues = matches!(
                        self.kind(close + 1),
                        Some(T::LeftParen | T::LeftBrace | T::Extends | T::Implements)
                    );
                    if adjacent && continues {
                        self.delete(token.start, self.tokens[close].end);
                        i = close + 1;
                        continue;
                    }
                    // `<T>expr` 前缀断言 / 泛型箭头：表达式起点位置的 `<` 不可能是
                    // 比较（比较左侧必为已结束的表达式），JSX 在 VMZ 禁用。
                    if !adjacent && !self.ends_expression_at(i) {
                        match self.kind(close + 1) {
                            Some(kind) if can_start_expression(kind) => {
                                self.delete(token.start, self.tokens[close].end);
                                i = close + 1;
                                continue;
                            }
                            _ => {
                                return Err(format!(
                                    "type erasure cannot find an expression after a `<…>` assertion at byte {}",
                                    token.start
                                ));
                            }
                        }
                    }
                    i += 1;
                }
                T::Colon => {
                    if case_head {
                        case_head = false;
                        i += 1;
                        continue;
                    }
                    if let Some(frame) = frames.last_mut() {
                        if frame.ternary > 0 {
                            frame.ternary -= 1;
                            i += 1;
                            continue;
                        }
                    } else if root_ternary > 0 {
                        root_ternary -= 1;
                        i += 1;
                        continue;
                    }
                    let in_var_decl = var_decl_depth == Some(frames.len());
                    if self.is_annotation_position(prev, frame, in_var_decl) {
                        if let Some(span) = self.type_end(i + 1, false) {
                            self.delete(token.start, span.end);
                            i = span.next;
                            continue;
                        }
                    }
                    i += 1;
                }
                T::Question => {
                    let next = self.kind(i + 1);
                    let member = matches!(frame, Some(FrameKind::ClassBody));
                    let params = matches!(frame, Some(FrameKind::Params));
                    let optional = if can_end_binding(prev.unwrap_or(T::Eof)) && (member || params)
                    {
                        match next {
                            Some(
                                T::Colon
                                | T::Comma
                                | T::RightParen
                                | T::Equal
                                | T::Semicolon
                                | T::LeftBrace,
                            ) => true,
                            Some(T::LeftParen) if member => self
                                .matching(i + 1)
                                .and_then(|close| self.kind(close + 1))
                                .is_some_and(|kind| {
                                    matches!(kind, T::Colon | T::LeftBrace | T::Semicolon)
                                }),
                            _ => false,
                        }
                    } else {
                        false
                    };
                    if optional {
                        self.delete_token(i);
                        i += 1;
                        continue;
                    }
                    if let Some(frame) = frames.last_mut() {
                        frame.ternary += 1;
                    } else {
                        root_ternary += 1;
                    }
                    i += 1;
                }
                T::Exclamation => {
                    let next = self.kind(i + 1);
                    let postfix =
                        self.ends_expression_at(i) && next.map_or(true, is_after_non_null);
                    if postfix {
                        self.delete_token(i);
                    }
                    i += 1;
                }
                T::As => {
                    let cast = self.ends_expression_at(i) && !self.in_import_clause(i);
                    if cast {
                        let start = i + 1;
                        if start >= self.tokens.len() || !can_start_type(self.tokens[start].kind) {
                            return Err(format!(
                                "type erasure cannot find a type after `as` at byte {}",
                                token.start
                            ));
                        }
                        if let Some(span) = self.type_end(start, true) {
                            self.delete(self.space_trimmed_start(i), span.end);
                            i = span.next;
                            continue;
                        }
                    }
                    i += 1;
                }
                T::Public | T::Private | T::Protected | T::Readonly | T::Abstract | T::Override => {
                    let name_like = self.kind(i + 1).is_some_and(|kind| {
                        matches!(
                            kind,
                            T::IdentifierName
                                | T::StringLiteral
                                | T::NumericLiteral
                                | T::LeftBracket
                                | T::Star
                        ) || is_member_name_keyword(kind)
                    });
                    let property_access = matches!(prev, Some(T::Dot | T::QuestionDot));
                    if name_like && !property_access {
                        self.delete_token(i);
                    }
                    i += 1;
                }
                T::Const | T::Let | T::Var => {
                    var_decl_depth = Some(frames.len());
                    i += 1;
                }
                T::IdentifierName => {
                    // `satisfies` 词法上是普通标识符：仅在已结束表达式之后、
                    // 且后随类型起点时才是 TS 断言，按 `as` 同规则剥离。
                    let is_satisfies = self.text(i) == Some("satisfies");
                    if is_satisfies && self.ends_expression_at(i) && !self.in_import_clause(i) {
                        let start = i + 1;
                        if start >= self.tokens.len() || !can_start_type(self.tokens[start].kind) {
                            return Err(format!(
                                "type erasure cannot find a type after `satisfies` at byte {}",
                                token.start
                            ));
                        }
                        if let Some(span) = self.type_end(start, true) {
                            self.delete(self.space_trimmed_start(i), span.end);
                            i = span.next;
                            continue;
                        }
                    }
                    i += 1;
                }
                T::TemplateString => {
                    let nested = self.template_substitution_deletions(token.start, token.end)?;
                    self.deletions.extend(nested);
                    i += 1;
                }
                _ => i += 1,
            }
        }
        Ok(self.apply())
    }

    /// 模板字面量内部的 `${ ... }` 表达式仍可能含 TS 语法（如 `as` 断言）；
    /// 词法器把整个模板当单个 token，因此这里递归擦除每个替换表达式。
    fn template_substitution_deletions(
        &self,
        start: usize,
        end: usize,
    ) -> Result<Vec<(usize, usize)>, String> {
        let bytes = self.source.as_bytes();
        if bytes.get(start) != Some(&b'`')
            || end < start + 2
            || bytes.get(end - 1) != Some(&b'`')
        {
            return Ok(Vec::new());
        }
        let inner_end = end - 1;
        let mut nested = Vec::new();
        let mut cursor = start + 1;
        while cursor < inner_end {
            match bytes[cursor] {
                b'\\' => cursor += 2,
                b'$' if cursor + 1 < inner_end && bytes[cursor + 1] == b'{' => {
                    let expr_start = cursor + 2;
                    let expr_end = find_template_expr_end(bytes, expr_start, inner_end)?;
                    let slice = self
                        .source
                        .get(expr_start..expr_end)
                        .ok_or_else(|| "模板表达式不是有效的 UTF-8 边界".to_string())?;
                    let (_, inner) = erase_types_with_deletions(slice)?;
                    for (from, to) in inner {
                        nested.push((expr_start + from, expr_start + to));
                    }
                    cursor = expr_end + 1;
                }
                _ => cursor += 1,
            }
        }
        Ok(nested)
    }

    fn apply(mut self) -> (String, Vec<(usize, usize)>) {
        self.deletions.sort_unstable();
        let mut out = String::with_capacity(self.source.len());
        let mut merged: Vec<(usize, usize)> = Vec::with_capacity(self.deletions.len());
        let mut cursor = 0usize;
        for (start, end) in self.deletions {
            let start = start.max(cursor).min(self.source.len());
            let end = end.max(start).min(self.source.len());
            if start > cursor {
                out.push_str(&self.source[cursor..start]);
            }
            if end > start {
                if let Some(last) = merged.last_mut()
                    && last.1 >= start
                {
                    last.1 = last.1.max(end);
                } else {
                    merged.push((start, end));
                }
            }
            cursor = end;
        }
        if cursor < self.source.len() {
            out.push_str(&self.source[cursor..]);
        }
        (out, merged)
    }

    fn kind(&self, index: usize) -> Option<T> {
        self.tokens.get(index).map(|token| token.kind)
    }

    fn text(&self, index: usize) -> Option<&'a str> {
        let token = self.tokens.get(index)?;
        self.source.get(token.start..token.end)
    }

    fn has_newline(&self, from: usize, to: usize) -> bool {
        self.source.get(from..to).is_some_and(|slice| slice.contains('\n'))
    }

    /// `tokens[index]` sits in member-name position (`.x` / `?.x`). Keywords are
    /// legal member names there (`mod.default`, `foo?.class`), so handling keyed
    /// on the keyword kind must not fire for them.
    fn is_member_name(&self, index: usize) -> bool {
        index > 0 && matches!(self.tokens[index - 1].kind, T::Dot | T::QuestionDot)
    }

    /// Whether the token before `index` ends an expression, treating keyword
    /// member names (`mod.default`) as the identifiers they act as.
    fn ends_expression_at(&self, index: usize) -> bool {
        let Some(prev) = index.checked_sub(1).map(|slot| self.tokens[slot].kind) else {
            return false;
        };
        ends_expression(prev) || self.is_member_name(index - 1)
    }

    fn space_trimmed_start(&self, index: usize) -> usize {
        let start = self.tokens[index].start;
        if index == 0 {
            return start;
        }
        let prev_end = self.tokens[index - 1].end;
        if self.has_newline(prev_end, start) {
            return start;
        }
        let bytes = self.source.as_bytes();
        let mut trimmed = start;
        while trimmed > prev_end && matches!(bytes[trimmed - 1], b' ' | b'\t') {
            trimmed -= 1;
        }
        trimmed
    }

    fn delete(&mut self, start: usize, end: usize) {
        if end > start {
            self.deletions.push((start, end));
        }
    }

    fn delete_token(&mut self, index: usize) {
        let token = self.tokens[index];
        let end = match self.tokens.get(index + 1) {
            Some(next) if !self.has_newline(token.end, next.start) => next.start,
            _ => token.end,
        };
        self.delete(token.start, end);
    }

    fn delete_to(&mut self, start: usize, end: usize) {
        if end > start {
            self.delete(self.tokens[start].start, self.tokens[end - 1].end);
        }
    }

    fn matching(&self, open: usize) -> Option<usize> {
        let (left, right) = match self.tokens[open].kind {
            T::LeftBrace => (T::LeftBrace, T::RightBrace),
            T::LeftParen => (T::LeftParen, T::RightParen),
            T::LeftBracket => (T::LeftBracket, T::RightBracket),
            _ => return None,
        };
        let mut depth = 0usize;
        for index in open..self.tokens.len() {
            let kind = self.tokens[index].kind;
            if kind == left {
                depth += 1;
            } else if kind == right {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
        }
        None
    }

    fn matching_angle(&self, open: usize) -> Option<usize> {
        let mut depth = 0usize;
        for index in open..self.tokens.len() {
            match self.tokens[index].kind {
                T::Less => depth += 1,
                T::Greater => {
                    if depth == 0 {
                        return None;
                    }
                    depth -= 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                T::RightShift if depth >= 2 => {
                    depth -= 2;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                T::RightShift if depth == 1 => return Some(index),
                T::Semicolon | T::RightBrace => return None,
                _ => {}
            }
        }
        None
    }

    fn find_body_brace(&self, from: usize) -> Option<usize> {
        (from..self.tokens.len()).find(|&index| matches!(self.tokens[index].kind, T::LeftBrace))
    }

    fn is_params_paren(&self, open: usize, prev: Option<T>) -> bool {
        let Some(close) = self.matching(open) else {
            return false;
        };
        let Some(after) = self.kind(close + 1) else {
            return false;
        };
        let head = matches!(after, T::LeftBrace | T::Arrow | T::Colon);
        if !head {
            return false;
        }
        let caller = matches!(
            prev,
            Some(
                T::IdentifierName
                    | T::RightParen
                    | T::Constructor
                    | T::Catch
                    | T::Function
                    | T::Get
                    | T::Set
                    | T::Static
                    | T::Async
                    | T::Star
                    | T::Equal
                    | T::Comma
                    | T::LeftParen
                    | T::Return
                    | T::Question
                    | T::Colon
                    | T::Arrow
                    | T::Default
                    | T::Export
                    | T::DotDotDot
                    | T::Greater
            )
        );
        caller || after == T::Arrow
    }

    fn is_annotation_position(
        &self,
        prev: Option<T>,
        frame: Option<FrameKind>,
        in_var_decl: bool,
    ) -> bool {
        let Some(prev) = prev else {
            return false;
        };
        let keyword_member = matches!(frame, Some(FrameKind::ClassBody | FrameKind::Params))
            && is_member_name_keyword(prev);
        if !can_end_binding(prev) && !keyword_member {
            return false;
        }
        if prev == T::RightParen {
            return true;
        }
        match frame {
            Some(FrameKind::ClassBody | FrameKind::Params) => true,
            Some(FrameKind::Block) | None => in_var_decl,
            Some(FrameKind::ObjectLiteral | FrameKind::Paren | FrameKind::Bracket) => false,
        }
    }

    /// Locate the `{ ... }` named-import list that follows `import` at `at`.
    ///
    /// Returns `None` for side-effect imports, namespace imports and dynamic
    /// `import(...)` / `import.meta` expressions.
    fn import_specifier_brace(&self, at: usize) -> Option<usize> {
        let mut index = at + 1;
        while index < self.tokens.len() {
            match self.tokens[index].kind {
                T::LeftBrace => return Some(index),
                T::IdentifierName | T::Comma | T::Star | T::As => index += 1,
                _ => return None,
            }
        }
        None
    }

    /// Remove inline `type` specifiers from the `{ ... }` list opened at `open`.
    ///
    /// Each `type X` / `type X as Y` specifier is deleted together with the
    /// comma after it, falling back to the comma before it for the last entry,
    /// so the remaining list keeps valid comma syntax at every position.
    fn erase_specifier_list(&mut self, open: usize) -> Result<SpecifierList, String> {
        let Some(close) = self.matching(open) else {
            return Err(format!(
                "type erasure found an unterminated import/export specifier list at byte {}",
                self.tokens[open].start
            ));
        };
        let mut items: Vec<SpecItem> = Vec::new();
        let mut leading: Option<usize> = None;
        let mut first = open + 1;
        let mut index = open + 1;
        while index < close {
            if self.tokens[index].kind == T::Comma {
                if index > first {
                    items.push(SpecItem {
                        first,
                        last: index - 1,
                        leading_comma: leading,
                        trailing_comma: Some(index),
                    });
                }
                leading = Some(index);
                first = index + 1;
            }
            index += 1;
        }
        if close > first {
            items.push(SpecItem {
                first,
                last: close - 1,
                leading_comma: leading,
                trailing_comma: None,
            });
        }
        let mut removed = false;
        let mut remaining = 0usize;
        for item in &items {
            if !self.is_inline_type_specifier(item.first, item.last)? {
                remaining += 1;
                continue;
            }
            let (start, end) = match (item.trailing_comma, item.leading_comma) {
                (Some(comma), _) => (self.tokens[item.first].start, self.tokens[comma].end),
                (None, Some(comma)) => (self.tokens[comma].start, self.tokens[item.last].end),
                (None, None) => (self.tokens[item.first].start, self.tokens[item.last].end),
            };
            self.check_splice(start, end)?;
            self.delete(start, end);
            removed = true;
        }
        Ok(SpecifierList { close, removed, remaining })
    }

    /// Decide whether the specifier spanning `first..=last` is inline type-only.
    fn is_inline_type_specifier(&self, first: usize, last: usize) -> Result<bool, String> {
        // A lone `type` entry imports the value named `type`.
        if self.tokens[first].kind != T::Type || first == last {
            return Ok(false);
        }
        match self.kind(first + 1) {
            Some(T::IdentifierName | T::StringLiteral) if first + 1 == last => Ok(true),
            Some(T::IdentifierName | T::StringLiteral)
                if self.kind(first + 2) == Some(T::As)
                    && matches!(
                        self.kind(first + 3),
                        Some(T::IdentifierName | T::StringLiteral)
                    )
                    && first + 3 == last =>
            {
                Ok(true)
            }
            // `import { type as local }` imports the value named `type`.
            Some(T::As) => Ok(false),
            _ => Err(format!(
                "type erasure cannot parse the import/export specifier at byte {}",
                self.tokens[first].start
            )),
        }
    }

    /// Reject removals that would glue the surrounding bytes into another token.
    fn check_splice(&self, start: usize, end: usize) -> Result<(), String> {
        let bytes = self.source.as_bytes();
        let before = start.checked_sub(1).and_then(|index| bytes.get(index)).copied();
        let after = bytes.get(end).copied();
        let ident = |byte: Option<u8>| {
            byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$'))
        };
        if ident(before) && ident(after) {
            return Err(format!(
                "type erasure cannot remove the inline type specifier at byte {start} without gluing identifiers"
            ));
        }
        if before == Some(b'/') && matches!(after, Some(b'/' | b'*')) {
            return Err(format!(
                "type erasure cannot remove the inline type specifier at byte {start} without gluing a comment"
            ));
        }
        Ok(())
    }

    fn in_import_clause(&self, at: usize) -> bool {
        let mut index = at;
        while index > 0 {
            index -= 1;
            match self.tokens[index].kind {
                T::LeftBrace => {
                    let before = index.checked_sub(1).map(|slot| self.tokens[slot].kind);
                    if matches!(before, Some(T::Import | T::Export)) {
                        return true;
                    }
                    let type_clause = before == Some(T::Type)
                        && index >= 2
                        && matches!(self.tokens[index - 2].kind, T::Import | T::Export);
                    return type_clause;
                }
                T::Semicolon | T::RightBrace => return false,
                T::Import => {
                    let statement_start = index == 0
                        || matches!(
                            self.tokens[index - 1].kind,
                            T::Semicolon | T::LeftBrace | T::RightBrace
                        );
                    return statement_start;
                }
                T::Export => {
                    // `export { a as b }` 由上面的 LeftBrace 臂识别；扫到裸
                    // `export` 说明是 `export default` / `export const` 等声明，
                    // 其中的 `as` 是表达式断言，不在说明符子句内。
                    return false;
                }
                _ => {}
            }
        }
        false
    }

    fn statement_end(&self, start: usize) -> usize {
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut brace = 0usize;
        let mut index = start;
        while index < self.tokens.len() {
            let token = self.tokens[index];
            match token.kind {
                T::RightBrace if brace == 0 => return index,
                _ => {}
            }
            if paren == 0 && bracket == 0 && brace == 0 && index > start {
                let previous = self.tokens[index - 1];
                if self.has_newline(previous.end, token.start)
                    && ends_statement(previous.kind)
                    && !continues_expression(token.kind)
                {
                    return index;
                }
            }
            match token.kind {
                T::Semicolon if paren == 0 && bracket == 0 && brace == 0 => return index + 1,
                T::LeftParen => paren += 1,
                T::RightParen => paren = paren.saturating_sub(1),
                T::LeftBracket => bracket += 1,
                T::RightBracket => bracket = bracket.saturating_sub(1),
                T::LeftBrace => brace += 1,
                T::RightBrace => brace = brace.saturating_sub(1),
                _ => {}
            }
            index += 1;
        }
        self.tokens.len()
    }

    fn type_end(&self, start: usize, expr: bool) -> Option<TypeSpan> {
        if start >= self.tokens.len() {
            return None;
        }
        let type_start = self.tokens[start].kind;
        let mut paren = 0usize;
        let mut bracket = 0usize;
        let mut brace = 0usize;
        let mut angle = 0usize;
        let mut index = start;
        let mut last_end = 0usize;
        let mut consumed = false;
        while index < self.tokens.len() {
            let token = self.tokens[index];
            let depth_zero = paren == 0 && bracket == 0 && brace == 0 && angle == 0;
            if depth_zero && consumed {
                let previous = self.tokens[index - 1];
                if self.has_newline(previous.end, token.start)
                    && !continues_type(token.kind)
                    && !continues_expression(token.kind)
                {
                    break;
                }
                if is_type_terminator(token.kind, expr, type_start) {
                    break;
                }
            }
            match token.kind {
                T::LeftParen => paren += 1,
                T::RightParen => {
                    if paren == 0 {
                        break;
                    }
                    paren -= 1;
                }
                T::LeftBracket => bracket += 1,
                T::RightBracket => {
                    if bracket == 0 {
                        break;
                    }
                    bracket -= 1;
                }
                T::LeftBrace => {
                    let continues = index == start
                        || matches!(
                            self.tokens[index - 1].kind,
                            T::Pipe
                                | T::Ampersand
                                | T::Less
                                | T::Colon
                                | T::Comma
                                | T::LeftParen
                                | T::Question
                                | T::Arrow
                        );
                    if !continues && depth_zero {
                        break;
                    }
                    brace += 1;
                }
                T::RightBrace => {
                    if brace == 0 {
                        break;
                    }
                    brace -= 1;
                }
                T::Less => angle += 1,
                T::Greater => {
                    if angle == 0 {
                        break;
                    }
                    angle -= 1;
                }
                T::RightShift => {
                    if angle >= 2 {
                        angle -= 2;
                    } else if angle == 1 {
                        angle = 0;
                    } else {
                        break;
                    }
                }
                _ => {}
            }
            consumed = true;
            last_end = token.end;
            index += 1;
        }
        consumed.then_some(TypeSpan { next: index, end: last_end })
    }
}

fn is_trivia(kind: T) -> bool {
    matches!(kind, T::Whitespace | T::Newline | T::LineComment | T::BlockComment)
}

/// Tokens that can open a type after `as`. Anything else means the cast is
/// malformed; erasure reports it instead of swallowing following tokens.
fn can_start_type(kind: T) -> bool {
    matches!(
        kind,
        T::IdentifierName
            | T::StringLiteral
            | T::NumericLiteral
            | T::BigIntLiteral
            | T::BooleanLiteral
            | T::TemplateString
            | T::LeftParen
            | T::LeftBrace
            | T::LeftBracket
            // Leading union / intersection separator.
            | T::Pipe
            | T::Ampersand
            // Negative numeric literal.
            | T::Minus
            | T::Const
            | T::Typeof
            | T::Keyof
            | T::Infer
            | T::New
            | T::Readonly
            | T::Unique
            | T::Any
            | T::Number
            | T::String
            | T::Boolean
            | T::Object
            | T::Symbol
            | T::Unknown
            | T::Never
            | T::Void
            | T::Null
            | T::Undefined
            | T::True
            | T::False
            | T::This
    )
}

/// Tokens that can begin the operand of a `<T>…` prefix assertion.
fn can_start_expression(kind: T) -> bool {
    matches!(
        kind,
        T::IdentifierName
            | T::StringLiteral
            | T::NumericLiteral
            | T::BigIntLiteral
            | T::BooleanLiteral
            | T::TemplateString
            | T::RegexLiteral
            | T::LeftParen
            | T::LeftBracket
            | T::LeftBrace
            // Nested assertion.
            | T::Less
            | T::Plus
            | T::Minus
            | T::Exclamation
            | T::Tilde
            | T::New
            | T::This
            | T::Super
            | T::True
            | T::False
            | T::Null
            | T::Undefined
            | T::Await
            | T::Async
            | T::Typeof
            | T::Void
            | T::Delete
            | T::Function
            | T::Class
    )
}

fn is_object_literal_brace(prev: Option<T>) -> bool {
    matches!(
        prev,
        Some(
            T::Equal
                | T::LeftParen
                | T::Comma
                | T::Colon
                | T::LeftBracket
                | T::Return
                | T::Question
                | T::DotDotDot
                | T::AmpersandAmpersand
                | T::PipePipe
                | T::QuestionQuestion
        )
    )
}

fn is_type_terminator(kind: T, expr: bool, type_start: T) -> bool {
    match kind {
        T::Comma | T::Semicolon | T::Equal => true,
        T::Arrow => !matches!(type_start, T::LeftParen | T::New),
        T::Question | T::Colon => expr,
        T::Plus | T::Minus | T::Star | T::Slash | T::Percent => expr,
        T::EqualEqual | T::NotEqual | T::EqualEqualEqual | T::NotEqualEqual => expr,
        T::AmpersandAmpersand | T::PipePipe | T::QuestionQuestion => expr,
        T::LessEqual | T::GreaterEqual => expr,
        // `as A | null` / `as A & B` are casts to union / intersection types, so a
        // single separator must stay inside the erased type. Logical `||` / `&&`
        // still terminate above.
        T::Pipe | T::Ampersand => false,
        T::In | T::Instanceof => expr,
        _ => false,
    }
}

fn continues_type(kind: T) -> bool {
    matches!(
        kind,
        T::Pipe
            | T::Ampersand
            | T::Dot
            | T::Less
            | T::Greater
            | T::LeftBracket
            | T::Question
            | T::Colon
            | T::Arrow
            | T::Extends
            | T::Keyof
            | T::Typeof
            | T::Readonly
            | T::Infer
            | T::Is
            | T::New
            | T::LeftParen
            | T::Star
    )
}

fn continues_expression(kind: T) -> bool {
    matches!(
        kind,
        T::Dot
            | T::QuestionDot
            | T::LeftParen
            | T::LeftBracket
            | T::Comma
            | T::Question
            | T::Colon
            | T::Arrow
            | T::Plus
            | T::Minus
            | T::Star
            | T::Slash
            | T::Percent
            | T::Equal
            | T::PlusEqual
            | T::MinusEqual
            | T::StarEqual
            | T::SlashEqual
            | T::PercentEqual
            | T::AmpersandAmpersand
            | T::PipePipe
            | T::QuestionQuestion
            | T::EqualEqual
            | T::NotEqual
            | T::EqualEqualEqual
            | T::NotEqualEqual
            | T::Less
            | T::Greater
            | T::LessEqual
            | T::GreaterEqual
            | T::Ampersand
            | T::Pipe
            | T::Caret
            | T::TemplateString
            | T::In
            | T::Instanceof
    )
}

fn ends_statement(kind: T) -> bool {
    matches!(
        kind,
        T::IdentifierName
            | T::StringLiteral
            | T::NumericLiteral
            | T::BigIntLiteral
            | T::BooleanLiteral
            | T::TemplateString
            | T::RegexLiteral
            | T::RightParen
            | T::RightBracket
            | T::RightBrace
            | T::PlusPlus
            | T::MinusMinus
            | T::This
            | T::Super
            | T::True
            | T::False
            | T::Null
            | T::Undefined
    )
}

fn can_end_binding(kind: T) -> bool {
    matches!(
        kind,
        T::IdentifierName
            | T::StringLiteral
            | T::NumericLiteral
            | T::RightParen
            | T::RightBracket
            | T::RightBrace
            | T::Question
            | T::Exclamation
            | T::This
            | T::Super
            | T::Get
            | T::Set
            | T::Constructor
    )
}

/// Keyword tokens that are legal class member names once the modifier prefix is
/// stripped (`public type`, `public readonly`, `static get`, ...).
///
/// Structural keywords that drive frame or statement tracking in [`Eraser::run`]
/// (`class`, `interface`, `enum`, `namespace`, `case`, `default`, ...) are
/// intentionally absent so a member named like them cannot corrupt that state.
fn is_member_name_keyword(kind: T) -> bool {
    matches!(
        kind,
        T::Type
            | T::Readonly
            | T::Get
            | T::Set
            | T::Static
            | T::Async
            | T::New
            | T::Constructor
            | T::Public
            | T::Private
            | T::Protected
            | T::Abstract
            | T::Override
            | T::Implements
            | T::Extends
            | T::Keyof
            | T::Infer
            | T::Is
            | T::As
            | T::Asserts
            | T::Unique
            | T::Any
            | T::Boolean
            | T::Number
            | T::Object
            | T::String
            | T::Symbol
            | T::Unknown
            | T::Never
            | T::Void
            | T::Null
            | T::True
            | T::False
            | T::This
            | T::Super
            | T::Delete
            | T::Typeof
            | T::Instanceof
            | T::In
            | T::Of
            | T::From
    )
}

fn ends_expression(kind: T) -> bool {
    matches!(
        kind,
        T::IdentifierName
            | T::StringLiteral
            | T::NumericLiteral
            | T::BigIntLiteral
            | T::BooleanLiteral
            | T::TemplateString
            | T::RegexLiteral
            | T::RightParen
            | T::RightBracket
            | T::RightBrace
            | T::This
            | T::Super
            | T::True
            | T::False
            | T::Null
            | T::Undefined
            | T::PlusPlus
            | T::MinusMinus
    )
}

fn is_after_non_null(kind: T) -> bool {
    matches!(
        kind,
        T::Dot
            | T::QuestionDot
            | T::LeftBracket
            | T::LeftParen
            | T::RightParen
            | T::Comma
            | T::Semicolon
            | T::RightBracket
            | T::RightBrace
            | T::Equal
            | T::Question
            | T::Colon
            | T::Arrow
            | T::Plus
            | T::Minus
            | T::Star
            | T::Slash
            | T::Percent
            | T::EqualEqual
            | T::NotEqual
            | T::EqualEqualEqual
            | T::NotEqualEqual
            | T::AmpersandAmpersand
            | T::PipePipe
            | T::QuestionQuestion
            | T::Less
            | T::Greater
            | T::LessEqual
            | T::GreaterEqual
            | T::In
            | T::Instanceof
    )
}

/// 从 `${` 之后的 `from` 开始扫描，返回与 `${` 配对的 `}` 字节偏移。
pub(crate) fn find_template_expr_end(bytes: &[u8], from: usize, limit: usize) -> Result<usize, String> {
    let mut depth = 1usize;
    let mut cursor = from;
    while cursor < limit {
        match bytes[cursor] {
            b'\'' | b'"' => cursor = skip_quoted_literal(bytes, cursor, limit)?,
            b'`' => cursor = skip_template_literal(bytes, cursor, limit)?,
            b'/' if cursor + 1 < limit && bytes[cursor + 1] == b'/' => {
                cursor += 2;
                while cursor < limit && bytes[cursor] != b'\n' {
                    cursor += 1;
                }
            }
            b'/' if cursor + 1 < limit && bytes[cursor + 1] == b'*' => {
                cursor += 2;
                while cursor + 1 < limit
                    && !(bytes[cursor] == b'*' && bytes[cursor + 1] == b'/')
                {
                    cursor += 1;
                }
                if cursor + 1 >= limit {
                    return Err("模板表达式内的块注释没有闭合".into());
                }
                cursor += 2;
            }
            b'{' => {
                depth += 1;
                cursor += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(cursor);
                }
                cursor += 1;
            }
            _ => cursor += 1,
        }
    }
    Err("模板表达式的 `${` 没有闭合".into())
}

fn skip_quoted_literal(bytes: &[u8], start: usize, limit: usize) -> Result<usize, String> {
    let quote = bytes[start];
    let mut cursor = start + 1;
    while cursor < limit {
        match bytes[cursor] {
            b'\\' => cursor += 2,
            byte if byte == quote => return Ok(cursor + 1),
            _ => cursor += 1,
        }
    }
    Err("模板表达式内的字符串没有闭合".into())
}

pub(crate) fn skip_template_literal(bytes: &[u8], start: usize, limit: usize) -> Result<usize, String> {
    let mut cursor = start + 1;
    while cursor < limit {
        match bytes[cursor] {
            b'\\' => cursor += 2,
            b'`' => return Ok(cursor + 1),
            b'$' if cursor + 1 < limit && bytes[cursor + 1] == b'{' => {
                let close = find_template_expr_end(bytes, cursor + 2, limit)?;
                cursor = close + 1;
            }
            _ => cursor += 1,
        }
    }
    Err("嵌套模板字面量没有闭合".into())
}

#[cfg(test)]
mod tests {
    use super::{erase_types, erase_types_with_deletions};

    #[test]
    fn erases_trailing_inline_type_specifier() {
        let js = erase_types("import { a, type B } from \"./x\";\nconst value = a;\n").unwrap();
        assert_eq!(js, "import { a } from \"./x\";\nconst value = a;\n");
    }

    #[test]
    fn erases_leading_inline_type_specifier() {
        let js = erase_types("import { type B, a } from \"./x\";\n").unwrap();
        assert!(!js.contains("type"), "{js}");
        assert!(js.contains("a } from \"./x\";"), "{js}");
    }

    #[test]
    fn erases_aliased_inline_type_specifier() {
        let js = erase_types("import { a, type B as C } from \"./x\";\n").unwrap();
        assert_eq!(js, "import { a } from \"./x\";\n");
    }

    #[test]
    fn erases_multiline_inline_type_specifiers() {
        let js =
            erase_types("import {\n  a,\n  type B,\n  c,\n} from \"./x\";\nconst value = a + c;\n")
                .unwrap();
        assert!(!js.contains("type B"), "{js}");
        assert!(js.contains("  a,"), "{js}");
        assert!(js.contains("  c,"), "{js}");
        assert!(js.contains("} from \"./x\";"), "{js}");
    }

    #[test]
    fn erases_inline_type_specifiers_from_export_lists() {
        let js = erase_types("export { type B, keep };\n").unwrap();
        assert_eq!(js, "export {  keep };\n");
        let only_type = erase_types("const keep = 1;\nexport { type B };\n").unwrap();
        assert!(!only_type.contains("export"), "{only_type}");
        assert!(only_type.contains("const keep = 1;"), "{only_type}");
    }

    #[test]
    fn erases_all_type_only_import_lists() {
        let js =
            erase_types("import { type B, type C as D } from \"./x\";\nconst a = 1;\n").unwrap();
        assert!(!js.contains("import"), "{js}");
        assert!(js.contains("const a = 1;"), "{js}");
    }

    #[test]
    fn erases_ambient_global_and_module_declarations() {
        let js = erase_types(
            "declare global {\n  interface Window { bridge?: string }\n}\nconst ok = 1;\n",
        )
        .unwrap();
        assert!(!js.contains("declare"), "{js}");
        assert!(!js.contains("interface Window"), "{js}");
        assert!(js.contains("const ok = 1;"), "{js}");

        let module = erase_types(
            "declare module \"./x\" {\n  const value: number;\n}\nexport const keep = 2;\n",
        )
        .unwrap();
        assert!(!module.contains("declare"), "{module}");
        assert!(module.contains("export const keep = 2;"), "{module}");

        let namespace =
            erase_types("declare namespace A {\n  const b: number;\n}\nconst c = 3;\n").unwrap();
        assert!(!namespace.contains("declare"), "{namespace}");
        assert!(namespace.contains("const c = 3;"), "{namespace}");
    }

    #[test]
    fn keeps_value_bindings_named_type() {
        let js = erase_types("import { type } from \"./x\";\nimport { type as t } from \"./y\";\n")
            .unwrap();
        assert!(js.contains("import { type } from \"./x\";"), "{js}");
        assert!(js.contains("import { type as t } from \"./y\";"), "{js}");
    }

    #[test]
    fn keeps_whole_statement_type_only_imports_erased() {
        let js = erase_types(
            "import type { X } from \"./x\";\nimport type Y from \"./y\";\nconst value = 1;\n",
        )
        .unwrap();
        assert!(!js.contains("import"), "{js}");
        assert!(js.contains("const value = 1;"), "{js}");
    }

    #[test]
    fn reports_specifier_deletions_with_the_comma() {
        let (js, deletions) =
            erase_types_with_deletions("import { a, type B } from \"./x\";\n").unwrap();
        assert_eq!(js, "import { a } from \"./x\";\n");
        assert_eq!(deletions, vec![(10, 18)]);
        let source = "import { a, type B } from \"./x\";\n";
        assert_eq!(&source[deletions[0].0..deletions[0].1], ", type B");
    }

    #[test]
    fn reports_monotonic_specifier_deletions() {
        let source = "import { type A, b, type C } from \"./x\";\nexport { type D, e };\n";
        let (js, deletions) = erase_types_with_deletions(source).unwrap();
        assert!(!js.contains("type"), "{js}");
        let mut previous_end = 0usize;
        for (start, end) in &deletions {
            assert!(start < end, "{deletions:?}");
            assert!(previous_end <= *start, "{deletions:?}");
            previous_end = *end;
        }
    }

    #[test]
    fn erases_type_assertions_inside_template_substitutions() {
        let js = erase_types("const x = `${e && (e as Error).message ? (e as Error).message : e}`;\nexport { x };\n")
            .unwrap();
        assert_eq!(js, "const x = `${e && (e).message ? (e).message : e}`;\nexport { x };\n");
    }

    #[test]
    fn erases_types_inside_nested_templates_and_braced_expressions() {
        let js = erase_types(
            "const inner = `${`${(a as number) + 1}`}`;\nconst obj = `${fn({ a: 1 }) + '}' + (y as string)}`;\nexport { inner, obj };\n",
        )
        .unwrap();
        assert!(!js.contains(" as "), "{js}");
        assert!(js.contains("(a) + 1"), "{js}");
        assert!(js.contains("fn({ a: 1 }) + '}' + (y)"), "{js}");
    }

    #[test]
    fn keeps_escaped_template_text_and_reports_deletions() {
        let source = "const s = `\\${notExpr} ${(v as number)}`;\nexport { s };\n";
        let (js, deletions) = erase_types_with_deletions(source).unwrap();
        assert!(js.contains("`\\${notExpr} ${(v)}`"), "{js}");
        assert_eq!(deletions.len(), 1);
        assert_eq!(&source[deletions[0].0..deletions[0].1], " as number");
    }

    #[test]
    fn erases_function_type_aliases_with_object_return_types() {
        let js = erase_types(
            "type ParseHtml = (html: string) => { document: any };\ntype G = () => { a: number };\nconst keep = 1;\nexport { keep };\n",
        )
        .unwrap();
        assert!(!js.contains("ParseHtml"), "{js}");
        assert!(!js.contains("document: any"), "{js}");
        assert!(!js.contains("a: number"), "{js}");
        assert!(js.contains("const keep = 1;"), "{js}");
    }
}
