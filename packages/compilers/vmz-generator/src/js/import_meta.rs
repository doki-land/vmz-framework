//! 将模块内的 `import.meta.url` / `import.meta.dirname` / `import.meta.filename`
//! 重写为指定字符串字面量。
//!
//! 配置预编译把 TypeScript 模块写入缓存目录；为了让
//! `new URL('./data.json', import.meta.url)` 与 `import.meta.dirname` 仍指向作者原始文件，
//! 把这些成员改写为源码文件路径字面量（旧 Node 缺少 `dirname`/`filename` 时也保持一致语义）。
//! 只匹配词法 token 序列，字符串与注释中的同名文本不会被替换；
//! 模板字符串的 `${}` 表达式递归处理。

use data_text_core::{Lexer, NoLexerCache, SourceText};
use data_text_typescript::{TypeScriptLanguage, TypeScriptLexer, TypeScriptTokenType as T};

use super::erase::{find_template_expr_end, skip_template_literal};

/// 一个被改写的 `import.meta.<member>` 目标。
pub struct ImportMetaField<'a> {
    /// 成员名：`url` / `dirname` / `filename`。
    pub member: &'a str,
    /// 替换成的字符串值。
    pub value: &'a str,
}

/// 按给定字段表改写源码中的 `import.meta.<member>` 表达式。
pub fn rewrite_import_meta(source: &str, fields: &[ImportMetaField<'_>]) -> Result<String, String> {
    if fields.is_empty() {
        return Ok(source.to_string());
    }
    let mut literals = Vec::with_capacity(fields.len());
    for field in fields {
        let literal = data_text_json::data::to_json_string(&data_model::DataValue::String(
            field.value.to_owned(),
        ))
        .map_err(|error| format!("import.meta.{} 字面量编码失败: {error}", field.member))?;
        literals.push((field.member, literal));
    }
    let mut patches = Vec::new();
    collect_patches(source, &literals, &mut patches)?;
    patches.sort_by(|left, right| right.0.cmp(&left.0));
    let mut out = source.to_string();
    for (start, end, text) in patches {
        if end <= out.len() && start <= end {
            out.replace_range(start..end, &text);
        }
    }
    Ok(out)
}

/// 仅改写 `import.meta.url`。
pub fn rewrite_import_meta_url(source: &str, url: &str) -> Result<String, String> {
    rewrite_import_meta(source, &[ImportMetaField { member: "url", value: url }])
}

fn collect_patches(
    source: &str,
    literals: &[(&str, String)],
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
        {
            let member = &source[significant[index + 4].1..significant[index + 4].2];
            if let Some((_, literal)) = literals.iter().find(|(name, _)| *name == member) {
                patches.push((
                    significant[index].1,
                    significant[index + 4].2,
                    literal.clone(),
                ));
                index += 5;
                continue;
            }
        }
        if significant[index].0 == T::TemplateString {
            collect_template_patches(
                source,
                significant[index].1,
                significant[index].2,
                literals,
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
    literals: &[(&str, String)],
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
                collect_patches(slice, literals, &mut inner)?;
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
    use super::{ImportMetaField, rewrite_import_meta, rewrite_import_meta_url};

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

    #[test]
    fn rewrites_dirname_and_filename_but_not_unlisted_members() {
        let source = "const d = import.meta.dirname;\nconst f = import.meta.filename;\nconst r = import.meta.resolve;\nexport { d, f, r };\n";
        let out = rewrite_import_meta(
            source,
            &[
                ImportMetaField { member: "dirname", value: "/proj" },
                ImportMetaField { member: "filename", value: "/proj/vmz.config.ts" },
            ],
        )
        .unwrap();
        assert!(out.contains("const d = \"/proj\";"), "{out}");
        assert!(out.contains("const f = \"/proj/vmz.config.ts\";"), "{out}");
        assert!(out.contains("const r = import.meta.resolve;"), "{out}");
    }
}
