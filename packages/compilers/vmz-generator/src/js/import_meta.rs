//! 将模块内的 `import.meta.url` 重写为指定字符串字面量。
//!
//! 配置预编译把 TypeScript 模块写入缓存目录；为了让
//! `new URL('./data.json', import.meta.url)` 仍指向作者原始文件，把
//! `import.meta.url` 改写为源码文件 URL 字面量。只匹配词法 token 序列，
//! 字符串与注释中的同名文本不会被替换；模板字符串的 `${}` 表达式递归处理。

use data_text_core::{Lexer, NoLexerCache, SourceText};
use data_text_typescript::{TypeScriptLanguage, TypeScriptLexer, TypeScriptTokenType as T};

use super::erase::{find_template_expr_end, skip_template_literal};

/// 用 `replacement` 的字符串字面量替换 `source` 中每一处 `import.meta.url`。
pub fn rewrite_import_meta_url(source: &str, replacement: &str) -> Result<String, String> {
    let literal = serde_json::to_string(replacement)
        .map_err(|error| format!("import.meta.url 字面量编码失败: {error}"))?;
    let mut patches = Vec::new();
    collect_patches(source, &literal, &mut patches)?;
    patches.sort_by(|left, right| right.0.cmp(&left.0));
    let mut out = source.to_string();
    for (start, end, text) in patches {
        if end <= out.len() && start <= end {
            out.replace_range(start..end, &text);
        }
    }
    Ok(out)
}

fn collect_patches(
    source: &str,
    literal: &str,
    patches: &mut Vec<(usize, usize, String)>,
) -> Result<(), String> {
    let text = SourceText::new(source);
    let language = TypeScriptLanguage::default();
    let lexer = TypeScriptLexer::new(&language);
    let mut cache = NoLexerCache;
    let lexed = lexer.lex(&text, &[], &mut cache);
    let tokens =
        lexed.result.map_err(|error| format!("`data.text` TypeScript lexer failed: {error:?}"))?;
    let mut significant: Vec<(T, usize, usize)> = Vec::new();
    for token in tokens.iter() {
        if matches!(token.kind, T::Whitespace | T::Newline | T::LineComment | T::BlockComment) {
            continue;
        }
        if token.kind == T::Eof {
            break;
        }
        significant.push((token.kind, token.span.start, token.span.end));
    }
    let mut index = 0usize;
    while index < significant.len() {
        if index + 4 < significant.len()
            && significant[index].0 == T::Import
            && significant[index + 1].0 == T::Dot
            && significant[index + 2].0 == T::IdentifierName
            && &source[significant[index + 2].1..significant[index + 2].2] == "meta"
            && significant[index + 3].0 == T::Dot
            && significant[index + 4].0 == T::IdentifierName
            && &source[significant[index + 4].1..significant[index + 4].2] == "url"
        {
            patches.push((significant[index].1, significant[index + 4].2, literal.to_string()));
            index += 5;
            continue;
        }
        if significant[index].0 == T::TemplateString {
            collect_template_patches(
                source,
                significant[index].1,
                significant[index].2,
                literal,
                patches,
            )?;
        }
        index += 1;
    }
    Ok(())
}

fn collect_template_patches(
    source: &str,
    start: usize,
    end: usize,
    literal: &str,
    patches: &mut Vec<(usize, usize, String)>,
) -> Result<(), String> {
    let bytes = source.as_bytes();
    if bytes.get(start) != Some(&b'`') || end < start + 2 || bytes.get(end - 1) != Some(&b'`') {
        return Ok(());
    }
    let inner_end = end - 1;
    let mut cursor = start + 1;
    while cursor < inner_end {
        match bytes[cursor] {
            b'\\' => cursor += 2,
            b'$' if cursor + 1 < inner_end && bytes[cursor + 1] == b'{' => {
                let expr_start = cursor + 2;
                let expr_end = find_template_expr_end(bytes, expr_start, inner_end)?;
                let slice = source
                    .get(expr_start..expr_end)
                    .ok_or_else(|| "模板表达式不是有效的 UTF-8 边界".to_string())?;
                let mut inner = Vec::new();
                collect_patches(slice, literal, &mut inner)?;
                for (from, to, text) in inner {
                    patches.push((expr_start + from, expr_start + to, text));
                }
                cursor = expr_end + 1;
            }
            b'`' => cursor = skip_template_literal(bytes, cursor, inner_end)?,
            _ => cursor += 1,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::rewrite_import_meta_url;

    #[test]
    fn rewrites_code_occurrences_only() {
        let source = "const text = 'import.meta.url';\n// import.meta.url\nconst dir = new URL('./data.json', import.meta.url);\nexport { dir, text };\n";
        let out = rewrite_import_meta_url(source, "file:///proj/vmz.config.ts").unwrap();
        assert!(out.contains("const text = 'import.meta.url';"), "{out}");
        assert!(out.contains("// import.meta.url"), "{out}");
        assert!(
            out.contains("new URL('./data.json', \"file:///proj/vmz.config.ts\")"),
            "{out}"
        );
    }

    #[test]
    fn rewrites_template_substitutions_and_preserves_template_text() {
        let source = "const a = `${import.meta.url}/x`;\nconst b = `import.meta.url`;\nexport { a, b };\n";
        let out = rewrite_import_meta_url(source, "file:///p/cfg.ts").unwrap();
        assert!(out.contains("`${\"file:///p/cfg.ts\"}/x`"), "{out}");
        assert!(out.contains("`import.meta.url`"), "{out}");
    }
}
