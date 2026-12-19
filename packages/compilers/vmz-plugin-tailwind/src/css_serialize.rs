//! Canonical Style Module → reference CSS text.
//!
//! In-tree serializer over the neutral `tailwind` module types; `tailwind-css`
//! is not a runtime dependency of VMZ. Semantics match the reference lowering:
//! one rule per line, escaped class selectors, selector transforms, nested
//! at-rules with source-order nesting.

use tailwind::{
    AtRuleCondition, CanonicalRule, CanonicalStyleModule, ConditionTree, CssValue, Declaration,
    SelectorCondition,
};

/// Escape a candidate key so it is safe as a CSS class name (without the leading `.`).
pub fn escape_class_name(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for (index, ch) in raw.chars().enumerate() {
        let safe = matches!(ch, 'a'..='z' | 'A'..='Z' | '_' | '-')
            || (ch.is_ascii_digit() && index > 0);
        if safe {
            out.push(ch);
        } else {
            out.push('\\');
            out.push(ch);
        }
    }
    out
}

/// Serialize an entire canonical module to a CSS stylesheet string.
pub fn serialize_module(module: &CanonicalStyleModule) -> String {
    module.rules.iter().map(serialize_rule).collect::<Vec<_>>().join("\n")
}

/// Serialize one canonical rule to a CSS rule (possibly wrapped in at-rules).
pub fn serialize_rule(rule: &CanonicalRule) -> String {
    let class = escape_class_name(&rule.candidate_key);
    let base_selector = format!(".{class}");
    let body = format_declarations(&rule.declarations);
    emit_under_conditions(&rule.conditions, &base_selector, &body)
}

fn format_declarations(declarations: &[Declaration]) -> String {
    declarations
        .iter()
        .map(|decl| {
            let value = format_css_value(&decl.value);
            if decl.important {
                format!("{}:{}!important", decl.property, value)
            } else {
                format!("{}:{}", decl.property, value)
            }
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn format_css_value(value: &CssValue) -> String {
    match value {
        CssValue::Keyword(s)
        | CssValue::Number(s)
        | CssValue::Ratio(s)
        | CssValue::Shadow(s)
        | CssValue::Image(s)
        | CssValue::Raw(s) => s.clone(),
        CssValue::Length(length) => length.css.clone(),
        CssValue::Color(color) => color.css.clone(),
    }
}

fn emit_under_conditions(conditions: &ConditionTree, selector: &str, body: &str) -> String {
    match conditions {
        ConditionTree::None => format!("{selector}{{{body}}}"),
        ConditionTree::Selector(sel) => {
            let next = apply_selector_transform(selector, sel);
            format!("{next}{{{body}}}")
        }
        ConditionTree::AtRule(at) => {
            let inner = format!("{selector}{{{body}}}");
            wrap_at_rule(at, &inner)
        }
        ConditionTree::Compound(parts) => {
            let mut selector = selector.to_string();
            let mut at_rules: Vec<&AtRuleCondition> = Vec::new();
            flatten_conditions(parts, &mut selector, &mut at_rules);
            let mut css = format!("{selector}{{{body}}}");
            // First at-rule in source order is outermost.
            for at in at_rules.iter().rev() {
                css = wrap_at_rule(at, &css);
            }
            css
        }
    }
}

fn flatten_conditions<'a>(
    parts: &'a [ConditionTree],
    selector: &mut String,
    at_rules: &mut Vec<&'a AtRuleCondition>,
) {
    for part in parts {
        match part {
            ConditionTree::None => {}
            ConditionTree::Selector(sel) => {
                *selector = apply_selector_transform(selector, sel);
            }
            ConditionTree::AtRule(at) => at_rules.push(at),
            ConditionTree::Compound(inner) => flatten_conditions(inner, selector, at_rules),
        }
    }
}

fn apply_selector_transform(selector: &str, sel: &SelectorCondition) -> String {
    let transform = sel.transform.as_str();
    if transform.contains('&') {
        transform.replace('&', selector)
    } else {
        format!("{selector}{transform}")
    }
}

fn wrap_at_rule(at: &AtRuleCondition, inner: &str) -> String {
    if at.query.is_empty() {
        format!("@{}{{{inner}}}", at.name)
    } else {
        format!("@{} {}{{{inner}}}", at.name, at.query)
    }
}

#[cfg(test)]
mod tests {
    use super::{escape_class_name, serialize_rule};
    use tailwind::{
        AtRuleCondition, CanonicalRule, ColorValue, ConditionTree, CssValue, Declaration,
        LengthValue, OrderKey, Provenance, SelectorCondition, SourceRef,
    };

    fn rule(key: &str, conditions: ConditionTree, declarations: Vec<Declaration>) -> CanonicalRule {
        CanonicalRule {
            candidate_key: key.into(),
            conditions,
            declarations,
            order: OrderKey { layer: 3, variant_rank: 0, utility_rank: 0, tie: key.into() },
            provenance: vec![Provenance { source: SourceRef::new("t"), candidate_index: Some(0) }],
        }
    }

    #[test]
    fn escapes_variant_and_arbitrary_class_names() {
        assert_eq!(escape_class_name("hover:bg-red-500"), r"hover\:bg-red-500");
        assert_eq!(escape_class_name("!p-4"), r"\!p-4");
        assert_eq!(escape_class_name("p-[1.5rem]"), r"p-\[1\.5rem\]");
        assert_eq!(escape_class_name("w-1/2"), r"w-1\/2");
    }

    #[test]
    fn serializes_base_hover_important_and_media_rules() {
        let base = rule(
            "p-4",
            ConditionTree::None,
            vec![Declaration {
                property: "padding".into(),
                value: CssValue::Length(LengthValue { css: "1rem".into() }),
                important: false,
            }],
        );
        assert_eq!(serialize_rule(&base), ".p-4{padding:1rem}");

        let hover = rule(
            "hover:bg-red-500",
            ConditionTree::Selector(SelectorCondition { transform: ":hover".into() }),
            vec![Declaration {
                property: "background-color".into(),
                value: CssValue::Color(ColorValue { css: "#ef4444".into() }),
                important: false,
            }],
        );
        assert_eq!(serialize_rule(&hover), r".hover\:bg-red-500:hover{background-color:#ef4444}");

        let important = rule(
            "!p-4",
            ConditionTree::None,
            vec![Declaration {
                property: "padding".into(),
                value: CssValue::Length(LengthValue { css: "1rem".into() }),
                important: true,
            }],
        );
        assert_eq!(serialize_rule(&important), r".\!p-4{padding:1rem!important}");

        let media = rule(
            "md:p-4",
            ConditionTree::AtRule(AtRuleCondition {
                name: "media".into(),
                query: "(min-width: 768px)".into(),
            }),
            vec![Declaration {
                property: "padding".into(),
                value: CssValue::Length(LengthValue { css: "1rem".into() }),
                important: false,
            }],
        );
        assert_eq!(serialize_rule(&media), "@media (min-width: 768px){.md\\:p-4{padding:1rem}}");
    }
}
