//! Direct create/patch codegen from Native View (Native View / production Direct emit).
//!
//! Eligible Native View trees emit `__vmzCreate(api)` so mount/SSR/hydrate/resume
//! share one schedule. Structure comes from [`ViewView::roots`] only -- not TemplateIr.
//! Coverage: element / text / attr / event / if / each / ternary / component / slot.
//! Production products do **not** emit blueprint `render` (production Direct emit full close).

#![allow(clippy::too_many_arguments)]

use super::deps::collect_template_deps;
use super::emit_ir::IrDepCursor;
use super::helpers::{
    HandlerResolution, bind_field_idents_ctx, component_event_name, component_prop_wire_name,
    event_dom_type, is_component_event_attr, is_event_attr, is_html_attr, is_memo_marker,
    is_once_marker, is_show_attr, is_text_attr, looks_like_ternary, parse_this_method_call_arrow,
    sanitize_interp, single_field_binding_target, split_ternary_parts, wrap_event_handler_body,
};
use std::collections::HashMap;

use vmz_types::{BindingId, ViewAttr, ViewAttrValue, ViewEach, ViewNode, ViewStatus, ViewView};

fn q(s: &str) -> String {
    super::print::js_string_literal(s)
}

fn deps_js(deps: &[String]) -> String {
    deps.iter().map(|d| q(d)).collect::<Vec<_>>().join(", ")
}

/// One ordered `class` / `style` merge source.
///
/// Source order is preserved: static class/style, `:class` / `:style`, and the
/// `class` / `style` members of `v-bind="obj"` all participate in the same list,
/// so later sources win property-by-property and class values concatenate in the
/// order Vue's `mergeProps` would produce.
enum MergePart {
    Static(String),
    Bind {
        expr: String,
        binding: Option<BindingId>,
        /// `v-bind="obj"` source: `expr` is the object, the value is `.class` / `.style`.
        from_object: bool,
    },
}

struct MergeAttrPlan {
    class_parts: Vec<MergePart>,
    style_parts: Vec<MergePart>,
}

fn norm_attr_name(name: &str) -> &str {
    if name == "className" { "class" } else { name }
}

fn append_merge_static(parts: &mut Vec<MergePart>, sep: char, add: &str) {
    if add.is_empty() {
        return;
    }
    match parts.last_mut() {
        Some(MergePart::Static(s)) => {
            if !s.is_empty() {
                s.push(sep);
            }
            s.push_str(add);
        }
        _ => parts.push(MergePart::Static(add.to_string())),
    }
}

fn collect_merge_attr_plan(attrs: &[ViewAttr]) -> MergeAttrPlan {
    let mut plan = MergeAttrPlan { class_parts: Vec::new(), style_parts: Vec::new() };
    for a in attrs {
        if a.name == "style:tw" {
            continue;
        }
        let name = norm_attr_name(&a.name);
        match (name, &a.value) {
            ("class", ViewAttrValue::Static { value }) => {
                append_merge_static(&mut plan.class_parts, ' ', value)
            }
            ("class", ViewAttrValue::Interp { expr }) => {
                plan.class_parts.push(MergePart::Bind {
                    expr: sanitize_interp(expr),
                    binding: a.binding,
                    from_object: false,
                });
            }
            ("style", ViewAttrValue::Static { value }) => {
                append_merge_static(&mut plan.style_parts, ';', value)
            }
            ("style", ViewAttrValue::Interp { expr }) => {
                plan.style_parts.push(MergePart::Bind {
                    expr: sanitize_interp(expr),
                    binding: a.binding,
                    from_object: false,
                });
            }
            ("v-bind", ViewAttrValue::Interp { expr }) => {
                let expr = sanitize_interp(expr);
                plan.class_parts.push(MergePart::Bind {
                    expr: expr.clone(),
                    binding: a.binding,
                    from_object: true,
                });
                plan.style_parts.push(MergePart::Bind {
                    expr,
                    binding: a.binding,
                    from_object: true,
                });
            }
            _ => {}
        }
    }
    plan
}

fn is_merge_attr(name: &str) -> bool {
    matches!(norm_attr_name(name), "class" | "style")
}

/// `v-once` present on this element's own attrs (a create-once region marker).
fn has_once_marker(attrs: &[ViewAttr]) -> bool {
    attrs.iter().any(|a| is_once_marker(&a.name))
}

/// `v-once` on the node itself (shallow — descendants carry their own marker).
fn node_has_once_marker(node: &ViewNode) -> bool {
    match node {
        ViewNode::Element { attrs, .. }
        | ViewNode::Component { attrs, .. }
        | ViewNode::Slot { attrs, .. } => has_once_marker(attrs),
        ViewNode::Text { .. } | ViewNode::Interp { .. } | ViewNode::If { .. } => false,
    }
}

/// `v-once` anywhere in this subtree — a row kernel must not keep patching it.
fn subtree_has_once_marker(node: &ViewNode) -> bool {
    match node {
        ViewNode::Element { attrs, children, .. }
        | ViewNode::Component { attrs, children, .. }
        | ViewNode::Slot { attrs, children, .. } => {
            has_once_marker(attrs) || children.iter().any(subtree_has_once_marker)
        }
        ViewNode::If { branches, .. } => branches.iter().any(|b| subtree_has_once_marker(&b.body)),
        ViewNode::Text { .. } | ViewNode::Interp { .. } => false,
    }
}

/// `v-memo` present on this element's own attrs.
fn has_memo_marker(attrs: &[ViewAttr]) -> bool {
    attrs.iter().any(|a| is_memo_marker(&a.name))
}

/// `v-memo` dependency array text (lowering keeps it on the marker's static value).
fn memo_marker_expr(attrs: &[ViewAttr]) -> Option<&str> {
    attrs.iter().find(|a| is_memo_marker(&a.name)).and_then(|a| match &a.value {
        ViewAttrValue::Static { value } if !value.trim().is_empty() => Some(value.as_str()),
        ViewAttrValue::Interp { expr } if !expr.trim().is_empty() => Some(expr.as_str()),
        _ => None,
    })
}

/// `v-memo` anywhere in this subtree — a row kernel cannot honor the snapshot gate.
fn subtree_has_memo_marker(node: &ViewNode) -> bool {
    match node {
        ViewNode::Element { attrs, children, .. }
        | ViewNode::Component { attrs, children, .. }
        | ViewNode::Slot { attrs, children, .. } => {
            has_memo_marker(attrs) || children.iter().any(subtree_has_memo_marker)
        }
        ViewNode::If { branches, .. } => branches.iter().any(|b| subtree_has_memo_marker(&b.body)),
        ViewNode::Text { .. } | ViewNode::Interp { .. } => false,
    }
}

/// `v-memo` 门控上下文。
///
/// 子树内**每个补丁**持有自己的快照变量（create 时求值一次），补丁执行前重新求值 memo
/// 数组并逐项 `Object.is` 浅比较：相同则跳过本次更新，不同则推进自己的快照后继续应用。
/// 快照必须逐补丁隔离：同一轮里多个补丁都要按各自的旧值决定，共享一份快照会让后执行
/// 的补丁把「刚被第一个补丁消费掉的变更」误判成未变。
/// 嵌套 `v-memo` 时内层元素使用最近一层的上下文，外层只门控自己的属性和非 memo 子节点。
struct MemoCtx {
    /// 生成的浅比较函数名（纯函数，无共享状态）。
    same: String,
    /// memo 数组表达式（已绑定 `this`）。
    expr: String,
    /// memo 数组表达式的根依赖，追加进每个补丁的依赖列表。
    roots: Vec<String>,
}

/// 生成 memo 浅比较函数，返回子树补丁共享的上下文。
fn emit_memo_gate(
    deps_expr: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    stmts: &mut Vec<String>,
    next_id: &mut u32,
) -> MemoCtx {
    let same = fresh("memoSame", next_id);
    let body = bind_template_expr(deps_expr, fields, methods, scope, aliases);
    stmts.push(format!(
        "function {same}(a, b) {{\n\
  if (a === b) return true;\n\
  if (!a || !b || a.length !== b.length) return false;\n\
  for (var i = 0; i < a.length; i++) {{\n\
    if (!Object.is(a[i], b[i])) return false;\n\
  }}\n\
  return true;\n\
}}"
    ));
    MemoCtx { same, expr: body, roots: collect_template_deps(deps_expr, fields, scope) }
}

/// 把 memo 根依赖追加进补丁依赖列表（重复项跳过）。
fn with_memo_deps(deps: Vec<String>, memo: Option<&MemoCtx>) -> Vec<String> {
    let Some(m) = memo else {
        return deps;
    };
    let mut out = deps;
    for r in &m.roots {
        if !out.iter().any(|d| d == r) {
            out.push(r.clone());
        }
    }
    out
}

/// 补丁函数体的 memo 门控前置语句。
///
/// 快照变量声明进补丁所在的 `stmts` 作用域（每个补丁一份，列表行 / 分支各自实例化）。
/// `skip_return` 是跳过时补丁应返回的值：普通 DOM 补丁直接 `return;`，组件 prop 补丁
/// 必须回写上一次已应用的值。
fn memo_gate_prelude(
    memo: Option<&MemoCtx>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    skip_return: &str,
) -> String {
    let Some(m) = memo else {
        return String::new();
    };
    let snap = fresh("memoSnap", next_id);
    let set = fresh("memoSet", next_id);
    stmts.push(format!("var {snap} = null, {set} = false;"));
    format!(
        "var __memoNext; try {{ __memoNext = {expr}; }} catch {{ __memoNext = null; }} \
if (!Array.isArray(__memoNext)) __memoNext = null; \
if ({set} && {same}({snap}, __memoNext)) {skip_return} {snap} = __memoNext; {set} = true; ",
        expr = m.expr,
        same = m.same
    )
}

/// memo 根依赖的 JS 字面量（无 memo 时为空数组，便于模板统一）。
fn memo_roots_js(memo: Option<&MemoCtx>) -> String {
    match memo {
        Some(m) if !m.roots.is_empty() => format!("[{}]", deps_js(&m.roots)),
        _ => "[]".to_string(),
    }
}

/// Merge-source evaluator for one [`MergePart::Bind`].
///
/// `v-bind="obj"` contributes `obj.class` (or `obj.className`) / `obj.style`,
/// while a plain `:class` / `:style` contributes its expression value directly.
fn merge_part_eval(part: &MergePart, attr_name: &str, i: usize, body: &str) -> String {
    let (_, _, from_object) = match part {
        MergePart::Bind { expr, binding, from_object } => (expr, binding, from_object),
        MergePart::Static(_) => return String::new(),
    };
    if !from_object {
        return format!("var __v{i}; try {{ __v{i} = {body}; }} catch {{ __v{i} = null; }} ");
    }
    let pick = if attr_name == "class" {
        format!("__o{i}.class != null ? __o{i}.class : __o{i}.className")
    } else {
        format!("__o{i}.style")
    };
    format!(
        "var __o{i}; try {{ __o{i} = {body}; }} catch {{ __o{i} = null; }} \
var __v{i} = __o{i} && typeof __o{i} === 'object' ? ({pick}) : null; "
    )
}

fn emit_merge_attr(
    attr_name: &str,
    merge_api: &str,
    parts: &[MergePart],
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    once: bool,
    memo: Option<&MemoCtx>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
) {
    if parts.is_empty() {
        return;
    }
    let has_bind = parts.iter().any(|p| matches!(p, MergePart::Bind { .. }));
    if !has_bind {
        let joined = parts
            .iter()
            .filter_map(|p| match p {
                MergePart::Static(s) if !s.is_empty() => Some(s.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(if attr_name == "class" { " " } else { ";" });
        if !joined.is_empty() {
            stmts.push(format!("api.attr({el}, {}, {});", q(attr_name), q(&joined)));
        }
        return;
    }

    // `v-once`: evaluate once at create time, never register a patch.
    if once {
        let mut eval_stmts = String::new();
        let mut merge_args: Vec<String> = Vec::new();
        for (i, p) in parts.iter().enumerate() {
            match p {
                MergePart::Static(s) if !s.is_empty() => merge_args.push(q(s)),
                MergePart::Static(_) => {}
                MergePart::Bind { expr, .. } => {
                    let body = bind_template_expr(expr, fields, methods, scope, aliases);
                    eval_stmts.push_str(&merge_part_eval(p, attr_name, i, &body));
                    merge_args.push(format!("__v{i}"));
                }
            }
        }
        stmts.push(format!(
            "{{ {eval_stmts}api.attr({el}, {}, api.{merge_api}({args})); }}",
            q(attr_name),
            args = merge_args.join(", ")
        ));
        return;
    }

    let mut all_deps: Vec<String> = Vec::new();
    let mut binding_id: Option<u32> = None;
    for p in parts {
        let MergePart::Bind { expr, binding, .. } = p else {
            continue;
        };
        let (bid, deps, _) = bind_payload(expr, *binding, fields, methods, scope, aliases, ir);
        for d in deps {
            if !all_deps.iter().any(|x| x == &d) {
                all_deps.push(d);
            }
        }
        if binding_id.is_none() {
            binding_id = bid;
        }
    }
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let deps_js = deps_js(&with_memo_deps(all_deps, memo));
    let gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let name_q = q(attr_name);

    if memo.is_none()
        && parts.len() == 1
        && let MergePart::Bind { expr, from_object: false, .. } = &parts[0]
        && let Some(field) = single_field_binding_target(expr, fields, scope, aliases)
    {
        stmts.push(format!("api.specFieldAttr(this, {id_arg}, {}, {el}, {});", q(&field), name_q));
        return;
    }

    let mut eval_stmts = String::new();
    let mut merge_args: Vec<String> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        match p {
            MergePart::Static(s) if !s.is_empty() => merge_args.push(q(s)),
            MergePart::Static(_) => {}
            MergePart::Bind { expr, .. } => {
                let body = bind_template_expr(expr, fields, methods, scope, aliases);
                eval_stmts.push_str(&merge_part_eval(p, attr_name, i, &body));
                merge_args.push(format!("__v{i}"));
            }
        }
    }
    stmts.push(format!(
        "api.trackPatch(this, [{deps_js}], function() {{ {gate}{eval_stmts}api.attr({el}, {name_q}, api.{merge_api}({args})); }}, {id_arg});",
        args = merge_args.join(", ")
    ));
}

/// True when the Native View can be compiled to `__vmzCreate`.
pub fn is_direct_eligible(view: &ViewView) -> bool {
    view.status == ViewStatus::Native && nodes_eligible(&view.roots)
}

fn nodes_eligible(nodes: &[ViewNode]) -> bool {
    nodes.iter().all(node_eligible)
}

fn node_eligible(node: &ViewNode) -> bool {
    match node {
        ViewNode::Text { .. } | ViewNode::Interp { .. } => true,
        ViewNode::Element { attrs, children, .. } => {
            for a in attrs {
                if let ViewAttrValue::Interp { expr: e } = &a.value
                    && !is_event_attr(&a.name)
                {
                    let _ = e; // ternary attrs allowed (CF bind)
                }
            }
            nodes_eligible(children)
        }
        ViewNode::If { branches, .. } => branches.iter().all(|b| node_eligible(&b.body)),
        ViewNode::Component { children, .. } | ViewNode::Slot { children, .. } => {
            nodes_eligible(children)
        }
    }
}

/// Class method / prop tables for handler resolution and specialized binding emit.
#[derive(Debug, Clone, Copy)]
pub struct ComponentHandlerCtx<'a> {
    /// Public instance method names on the authoring class.
    pub methods: &'a [String],
    /// Public prop names on the authoring class.
    pub props: &'a [String],
}

/// Emit `__vmzDirect` + `__vmzCreate(api)` from Native View roots.
///
/// Create body statements are built as text from the Native View tree. Control
/// flow / interp / events lower through the same statement builders. The whole
/// factory is assembled once; SSR reuses the same function with a serialize host
/// API.
pub fn emit_direct_create(
    name: &str,
    view: &ViewView,
    fields: &[String],
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    child_ctors: &HashMap<String, String>,
) -> Result<String, String> {
    if !is_direct_eligible(view) {
        return Err(format!("vmz: component `{name}` is not Direct-eligible"));
    }
    let mut next_id = 0u32;
    let body = emit_create_body(
        &view.roots,
        fields,
        &[],
        &[],
        0,
        handler_ctx,
        ir,
        &mut next_id,
        child_ctors,
    )?;
    Ok(format!(
        "\n{name}.__vmzDirect = true;\n{name}.__vmzTag = {};\n{name}.__vmzCreate = function __vmzCreate(api) {{\n{body}}};\n{name}.__vmzSerialize = {name}.__vmzCreate;\n",
        q(name)
    ))
}

/// Parse an already-wrapped handler body into a single `this.<method>` name.
///
/// Accepts the same arrow shapes as [`parse_this_method_call_arrow`] but is
/// tolerant of the exact parameter name after [`wrap_event_handler_body`]:
/// `(ev) => this.method(ev)`, `(e) => this.method(e)`, `click => this.handleClick(click)`,
/// and bare `(ev) => this.method` without a call — all collapse to `Some("method")`.
fn parse_wrapped_instance_method(handler: &str) -> Option<String> {
    let h = handler.trim();
    let i = h.find("=>")?;
    let params = h[..i].trim();
    let rest = h[i + 2..].trim();
    let param_name = if params == "()" {
        None
    } else if let Some(inner) = params.strip_prefix('(').and_then(|p| p.strip_suffix(')')) {
        let inner = inner.trim();
        if inner.is_empty() || inner.contains(',') {
            return None;
        }
        Some(inner)
    } else if params.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == '$')
        && params.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    {
        Some(params)
    } else {
        return None;
    };
    let rest = rest.trim_end_matches(';').trim();
    let after_this = rest.strip_prefix("this.")?;
    // bare reference: `this.method`
    if after_this.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
        if !after_this.is_empty() {
            return Some(after_this.to_string());
        }
    }
    // call: `this.method(args)`
    let (name, call) = after_this.split_once('(')?;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
        return None;
    }
    let close = call.find(')')?;
    let args = call[..close].trim();
    let trail = call[close + 1..].trim();
    if !trail.is_empty() {
        return None;
    }
    if !args.is_empty() {
        if !args.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            return None;
        }
        // if the arrow declared a param, args must match it (passthrough)
        if let Some(p) = param_name {
            if args != p {
                return None;
            }
        }
    }
    Some(name.to_string())
}

fn handler_resolution<'a>(
    handler_ctx: ComponentHandlerCtx<'a>,
    scope: &'a [String],
) -> HandlerResolution<'a> {
    HandlerResolution { methods: handler_ctx.methods, props: handler_ctx.props, locals: scope }
}

fn wrap_handler(
    body: &str,
    handler_ctx: ComponentHandlerCtx<'_>,
    scope: &[String],
) -> Result<String, String> {
    wrap_event_handler_body(body, handler_resolution(handler_ctx, scope))
}

fn bind_template_expr(
    expr: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
) -> String {
    bind_field_idents_ctx(expr, fields, methods, scope, aliases)
}

/// Emit `__vmzPlan` literal matching `units[].plan` in program.json (shared identity).
pub fn emit_vmz_plan(name: &str, plan: &vmz_types::ExecutionPlan) -> String {
    format!(
        "\n{name}.__vmzPlan = {};\n",
        data_text_json::data::to_json_string(&data_model::ToData::to_data(plan))
            .unwrap_or_else(|_| "null".into())
    )
}

fn emit_create_body(
    nodes: &[ViewNode],
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
) -> Result<String, String> {
    let mut stmts = Vec::new();
    let roots = emit_nodes(
        nodes,
        fields,
        scope,
        aliases,
        each_depth,
        handler_ctx,
        ir,
        &mut stmts,
        next_id,
        child_ctors,
        false,
        None,
    )?;
    let return_expr = match roots.len() {
        0 => "null".to_string(),
        1 => roots[0].clone(),
        _ => {
            let frag = fresh("f", next_id);
            stmts.insert(0, format!("var {frag} = api.frag();"));
            for r in &roots {
                stmts.push(format!("{frag}.appendChild({r});"));
            }
            frag
        }
    };
    Ok(format!("{}  return {};\n", indent_block(&stmts.join("\n")), return_expr))
}

fn indent_block(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    s.lines().map(|l| format!("  {l}\n")).collect()
}

fn fresh(prefix: &str, next_id: &mut u32) -> String {
    let id = *next_id;
    *next_id += 1;
    format!("{prefix}{id}")
}

fn binding_deps(
    ir: &IrDepCursor<'_>,
    id: Option<BindingId>,
    fallback_expr: &str,
    fields: &[String],
    scope: &[String],
) -> (Option<u32>, Vec<String>) {
    if let Some(bid) = id {
        let deps = ir.deps_for_binding(bid.0).unwrap_or_default();
        return (Some(bid.0), deps);
    }
    (None, collect_template_deps(fallback_expr, fields, scope))
}

fn emit_nodes(
    nodes: &[ViewNode],
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for node in nodes {
        out.push(emit_node(
            node,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
        )?);
    }
    Ok(out)
}

fn emit_node(
    node: &ViewNode,
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    match node {
        ViewNode::Text { value: t } => {
            let v = fresh("t", next_id);
            stmts.push(format!("var {v} = api.text({});", q(t)));
            Ok(v)
        }
        ViewNode::Interp { expr, binding } => emit_bind_text(
            expr,
            *binding,
            fields,
            scope,
            aliases,
            handler_ctx,
            ir,
            stmts,
            next_id,
            once,
            memo,
        ),
        ViewNode::Element { .. } => emit_element(
            node,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
        ),
        ViewNode::If { .. } => emit_if_block(
            node,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
        ),
        ViewNode::Component { tag, attrs, children, each } => {
            if let Some(each) = each {
                // `v-for` on a component iterates rows exactly like on an
                // element: the item scope lives inside the row closure.
                return emit_each_block(
                    tag,
                    attrs,
                    children,
                    each,
                    fields,
                    scope,
                    aliases,
                    each_depth,
                    handler_ctx,
                    ir,
                    stmts,
                    next_id,
                    child_ctors,
                    once,
                    memo,
                    RowEmit::Component,
                );
            }
            emit_component(
                tag,
                attrs,
                children,
                fields,
                scope,
                aliases,
                each_depth,
                handler_ctx,
                ir,
                stmts,
                next_id,
                child_ctors,
                once,
                memo,
                None,
            )
        }
        ViewNode::Slot { name, attrs, children } => {
            let mut attrs = attrs.clone();
            if let Some(n) = name
                && !attrs.iter().any(|a| a.name == "name")
            {
                attrs.insert(
                    0,
                    ViewAttr {
                        name: "name".into(),
                        value: ViewAttrValue::Static { value: n.clone() },
                        binding: None,
                        modifiers: vec![],
                    },
                );
            }
            emit_plain_element(
                "slot",
                &attrs,
                children,
                fields,
                scope,
                aliases,
                each_depth,
                handler_ctx,
                ir,
                stmts,
                next_id,
                child_ctors,
                once,
                memo,
                None,
            )
        }
    }
}

fn emit_if_block(
    node: &ViewNode,
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    let ViewNode::If { binding, branches, region } = node else {
        return Ok("null".to_string());
    };
    // `v-once` on a branch element freezes the whole if region (control + contents).
    let once = once || branches.iter().any(|b| node_has_once_marker(&b.body));
    let first_cond = branches.iter().find_map(|b| b.cond.as_deref()).unwrap_or("");
    let (binding_id, all_deps) = binding_deps(ir, *binding, first_cond, fields, scope);
    let deps = deps_js(&with_memo_deps(all_deps, memo));
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let region_arg = region.map(|r| r.0.to_string()).unwrap_or_else(|| "null".into());
    let mut branch_objs = Vec::new();
    for br in branches {
        let create_fn = emit_branch_create_fn(
            &br.body,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            next_id,
            child_ctors,
            once,
            memo,
        )?;
        match &br.cond {
            Some(c) => {
                let expr = bind_template_expr(c, fields, handler_ctx.methods, scope, aliases);
                branch_objs.push(format!(
                    "{{ cond: function() {{ return ({expr}); }}, create: {create_fn} }}"
                ));
            }
            None => {
                branch_objs.push(format!("{{ create: {create_fn} }}"));
            }
        }
    }
    let v = fresh("i", next_id);
    // `v-once`: apply once at create, never subscribe the branch condition.
    let track_line = if once {
        String::new()
    } else {
        format!(
            "  api.trackPatch(inst, [{deps}], apply, {id_arg});\n  if (api._itemPatches) api._itemPatches.push(apply);\n"
        )
    };
    // `v-memo`: 条件切换同样被最近一层 memo 门控。
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    stmts.push(format!(
        "var {v} = (function() {{
  var inst = this;
  var start = api.comment(\"vmz-if\");
  var end = api.comment(\"/vmz-if\");
  if ({region_arg} != null) start.__vmzRegion = {region_arg};
  var frag = api.frag();
  frag.appendChild(start);
  var regionHost = null;
  function regionMountKind(node) {{
    var cur = node;
    var insideSvg = false;
    while (cur) {{
      if (cur.__kind === 'frag' || cur.nodeType === 11) {{
        cur = cur.parentNode;
        continue;
      }}
      if (cur.namespaceURI === 'http://www.w3.org/2000/svg') insideSvg = true;
      if (cur.tagName && String(cur.tagName).toLowerCase() === 'svg') insideSvg = true;
      if (cur.__kind === 'el' && String(cur.tag || '').toLowerCase() === 'svg') insideSvg = true;
      if (insideSvg) return 'svg';
      if (cur.__kind === 'el' || cur.nodeType === 1) return 'html';
      cur = cur.parentNode;
    }}
    return null;
  }}
  function ensureRegionHost() {{
    if (regionHost != null || {region_arg} == null) return regionHost;
    var parent = end.parentNode;
    if (!parent) return null;
    var mountKind = regionMountKind(end);
    if (!mountKind) return null;
    if (mountKind === 'svg') {{
      regionHost = typeof api.elNS === 'function'
        ? api.elNS('http://www.w3.org/2000/svg', 'g')
        : api.el('g');
    }} else {{
      regionHost = api.el('span');
      regionHost.style.display = 'contents';
    }}
    regionHost.setAttribute('data-vmz-region', String({region_arg}));
    parent.insertBefore(regionHost, end);
    return regionHost;
  }}
  function tagRegionFallback(node, id) {{
    if (id == null || node == null) return;
    if (node.nodeType === 11) {{
      for (var __ri = 0; __ri < node.childNodes.length; __ri++) {{
        tagRegionFallback(node.childNodes[__ri], id);
        return;
      }}
      return;
    }}
    if (typeof node.setAttribute === 'function') {{
      node.setAttribute('data-vmz-region', String(id));
      return;
    }}
    if (node.__kind === 'el') {{
      if (!node.attrs) node.attrs = {{}};
      node.attrs['data-vmz-region'] = String(id);
    }}
  }}
  frag.appendChild(end);
  var branches = [{branch_objs}];
  var cached = branches.map(function() {{ return null; }});
  var branchBinds = branches.map(function() {{ return []; }});
  var active = -1;
  var gen = 0;
  function pick() {{
    for (var i = 0; i < branches.length; i++) {{
      var b = branches[i];
      if (!b.cond) return i;
      try {{ if (b.cond.call(inst)) return i; }} catch {{}}
    }}
    return -1;
  }}
  function wireBranch(idx) {{
    if (idx < 0) return;
    for (var j = 0; j < branchBinds[idx].length; j++) {{
      var bb = branchBinds[idx][j];
      api.trackPatch(inst, bb.deps, bb.fn, bb.bindingId);
    }}
  }}
  function unwireBranch(idx) {{
    if (idx < 0) return;
    for (var j = 0; j < branchBinds[idx].length; j++) {{
      var bb = branchBinds[idx][j];
      api.untrackPatch(inst, bb.deps, bb.fn, bb.bindingId);
    }}
  }}
  function apply() {{
    if (inst.__vmzDestroyed) return;
    {memo_gate}var applied = ++gen;
    var next = pick();
    if (next === active) return;
    if (next >= 0 && !cached[next]) {{
      var binds = [];
      var prevSink = api._branchBinds;
      var prevInst = api._inst;
      api._branchBinds = binds;
      api._inst = inst;
      var created = null;
      var adopt = api._resumeAdopt;
      var endBranch = adopt && typeof adopt.beginBranchScope === 'function' ? adopt.beginBranchScope() : null;
      try {{ created = branches[next].create.call(inst, api); }} finally {{
        if (typeof endBranch === 'function') endBranch();
        api._branchBinds = prevSink;
        api._inst = prevInst;
      }}
      if (applied !== gen || inst.__vmzDestroyed) return;
      if (!cached[next]) {{ cached[next] = created; branchBinds[next] = binds; }}
    }}
    if (applied !== gen || inst.__vmzDestroyed) return;
    if (active >= 0) {{
      unwireBranch(active);
      if (cached[active]) {{
        // Vue `v-if` unmounts the branch: dispose runs child `onDestroy`, drops
        // their subscriptions and detaches every patch before the node leaves the
        // document. Keeping the detached subtree cached let a re-shown branch
        // replay stale state onto nodes that were no longer in the tree.
        api.disposeTree(cached[active]);
        if (cached[active].parentNode) api.removeNode(cached[active]);
      }}
      cached[active] = null;
      branchBinds[active] = [];
    }}
    active = next;
    if (next < 0) return;
    wireBranch(next);
    if (cached[next] && end.parentNode) {{
      var __regionHost = ensureRegionHost();
      if (__regionHost) __regionHost.appendChild(cached[next]);
      else {{
        tagRegionFallback(cached[next], {region_arg});
        end.parentNode.insertBefore(cached[next], end);
      }}
    }}
  }}
{track_line}  start.__vmzDispose = function() {{
    for (var i = 0; i < cached.length; i++) {{
      unwireBranch(i);
      if (cached[i]) api.disposeTree(cached[i]);
      cached[i] = null;
    }}
    active = -1;
  }};
  apply();
  return frag;
}}).call(this);",
        v = v,
        region_arg = region_arg,
        branch_objs = branch_objs.join(", "),
        track_line = track_line,
        memo_gate = memo_gate
    ));
    Ok(v)
}

fn emit_branch_create_fn(
    node: &ViewNode,
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    let mut stmts = Vec::new();
    let root = emit_node(
        node,
        fields,
        scope,
        aliases,
        each_depth,
        handler_ctx,
        ir,
        &mut stmts,
        next_id,
        child_ctors,
        once,
        memo,
    )?;
    Ok(format!("function(api) {{\n{}  return {root};\n}}", indent_block(&stmts.join("\n"))))
}

fn emit_element(
    node: &ViewNode,
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    let ViewNode::Element { tag, attrs, children, each, verbatim } = node else {
        return Ok("null".to_string());
    };
    if *verbatim {
        return emit_verbatim_element(
            tag,
            attrs,
            children,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
        );
    }
    if let Some(each) = each {
        let row = if tag == "template" { RowEmit::Template } else { RowEmit::Element };
        return emit_each_block(
            tag,
            attrs,
            children,
            each,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
            row,
        );
    }
    emit_plain_element(
        tag,
        attrs,
        children,
        fields,
        scope,
        aliases,
        each_depth,
        handler_ctx,
        ir,
        stmts,
        next_id,
        child_ctors,
        once,
        memo,
        None,
    )
}

/// Attribute names that a `v-bind="obj"` spread may own on an element.
///
/// Names handled by other emitters keep their own channel and must not be written
/// twice: `class` / `style` go through the merge plan, `@` events through the
/// listener binder, `v-html` / `v-show` / `v-text` through their dedicated
/// binders, and `v-once` / `v-memo` / slot markers are compile-time only.
fn spread_attr_target(a: &ViewAttr) -> Option<String> {
    if a.name == "style:tw"
        || is_merge_attr(&a.name)
        || is_once_marker(&a.name)
        || is_memo_marker(&a.name)
        || a.name == "v-bind"
        || a.name == "v-on"
        || a.name.starts_with('#')
        || a.name.starts_with("client:")
        || is_html_attr(&a.name)
        || is_show_attr(&a.name)
        || is_text_attr(&a.name)
        || is_event_attr(&a.name)
        || dynamic_arg_inner(&a.name).is_some()
        || matches!(a.value, ViewAttrValue::Bare)
    {
        return None;
    }
    Some(norm_attr_name(&a.name).to_string())
}

/// Object literal of compile-time names, null-prototype so a key such as
/// `toString` never resolves through `Object.prototype`.
fn null_proto_names_var(var: &str, names: &[String]) -> String {
    let mut out = format!("var {var} = Object.create(null); ");
    for name in names {
        out.push_str(&format!("{var}[{}] = 1; ", q(name)));
    }
    out
}

/// `v-bind="obj"` on an element.
///
/// Vue merges every source in template order, so:
/// - `class` / `className` / `style` inside the object join the merge plan at the
///   spread's source position (later sources win, classes concatenate).
/// - `onXxx` keys become listeners through the call-site listener bag.
/// - any other key writes through `api.attr`; a key that appears **after** the
///   spread blocks the object (the later explicit attribute wins), and a key that
///   appeared **before** the spread is restored when the object drops it.
/// - keys that disappear from the object remove their attribute instead of
///   leaving a zombie value.
fn emit_bind_object(
    attrs: &[ViewAttr],
    spread_at: usize,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let ViewAttrValue::Interp { expr } = &attrs[spread_at].value else {
        return;
    };
    let e = sanitize_interp(expr);
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    let slot = format!("{el}:b{spread_at}");
    let mut blocked: Vec<String> = Vec::new();
    let mut fallback: Vec<(String, String)> = Vec::new();
    for (i, other) in attrs.iter().enumerate() {
        if i == spread_at {
            continue;
        }
        let Some(name) = spread_attr_target(other) else {
            continue;
        };
        if i > spread_at {
            if !blocked.iter().any(|n| n == &name) {
                blocked.push(name);
            }
        } else if !fallback.iter().any(|(n, _)| n == &name) {
            let val = match &other.value {
                ViewAttrValue::Static { value: s } => q(s),
                ViewAttrValue::Interp { expr } => {
                    bind_template_expr(&sanitize_interp(expr), fields, methods, scope, aliases)
                }
                ViewAttrValue::Bare => continue,
            };
            fallback.push((name, val));
        }
    }
    let blocked_var = null_proto_names_var("__blocked", &blocked);
    let skip_keys = "'class' || __k === 'className' || __k === 'style'";

    // `v-once`: write once at create and never register a patch.
    if once {
        stmts.push(format!(
            "{{ {blocked_var}var __src; try {{ __src = {body}; }} catch {{ __src = null; }} \
if (__src && typeof __src === 'object') {{\n\
  var __keys = Object.keys(__src);\n\
  for (var __i = 0; __i < __keys.length; __i++) {{\n\
    var __k = __keys[__i];\n\
    if (__k === {skip_keys}) continue;\n\
    if (/^on[^a-z]/.test(__k)) continue;\n\
    if (__k in __blocked) continue;\n\
    api.attr({el}, __k, __src[__k]);\n\
  }}\n\
}}\n\
api.bindObjectListeners({el}, {slot}, __src, this, 'bind'); }}",
            slot = q(&slot)
        ));
        return;
    }

    let (binding_id, deps, _cf_js) =
        bind_payload(&e, attrs[spread_at].binding, fields, methods, scope, aliases, ir);
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let patch_name = format!(
        "__patchBindObj{}",
        binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into())
    );
    let fallback_var = if fallback.is_empty() {
        "var __fallback = Object.create(null);".to_string()
    } else {
        let mut out = String::from("var __fallback = Object.create(null); ");
        for (name, val) in &fallback {
            out.push_str(&format!("__fallback[{}] = function() {{ return {val}; }}; ", q(name)));
        }
        out
    };
    stmts.push(format!(
        "(function() {{\n\
  {blocked_var}{fallback_var}var __prev = null;\n\
  function {patch_name}() {{\n\
    {gate}var __src;\n\
    try {{ __src = {body}; }} catch {{ __src = null; }}\n\
    var __next = []; var __vals = Object.create(null);\n\
    if (__src && typeof __src === 'object') {{\n\
      for (var __k in __src) {{\n\
        if (!Object.prototype.hasOwnProperty.call(__src, __k)) continue;\n\
        if (__k === {skip_keys}) continue;\n\
        if (/^on[^a-z]/.test(__k)) continue;\n\
        if (__k in __blocked) continue;\n\
        __next.push(__k); __vals[__k] = __src[__k];\n\
      }}\n\
    }}\n\
    if (__prev) {{\n\
      for (var __i = 0; __i < __prev.length; __i++) {{\n\
        var __pk = __prev[__i];\n\
        if (!Object.prototype.hasOwnProperty.call(__vals, __pk)) continue;\n\
        if (__fallback[__pk]) api.attr({el}, __pk, __fallback[__pk].call(this));\n\
        else api.attr({el}, __pk, null);\n\
      }}\n\
    }}\n\
    for (var __j = 0; __j < __next.length; __j++) api.attr({el}, __next[__j], __vals[__next[__j]]);\n\
    __prev = __next;\n\
    api.bindObjectListeners({el}, {slot}, __src, this, 'bind');\n\
  }}\n\
  api.trackPatch(this, [{deps_js}], {patch_name}, {id_arg});\n\
}}).call(this);",
        slot = q(&slot)
    ));
}

/// `v-on="obj"` on an element: event keys attach through the per-call-site bag so
/// a key that leaves the object detaches its listener.
fn emit_event_object(
    attrs: &[ViewAttr],
    at: usize,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let ViewAttrValue::Interp { expr } = &attrs[at].value else {
        return;
    };
    let e = sanitize_interp(expr);
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    let slot = q(&format!("{el}:o{at}"));
    if once {
        stmts.push(format!(
            "{{ var __src; try {{ __src = {body}; }} catch {{ __src = null; }} api.bindObjectListeners({el}, {slot}, __src, this, 'on'); }}"
        ));
        return;
    }
    let (binding_id, deps, _cf_js) =
        bind_payload(&e, attrs[at].binding, fields, methods, scope, aliases, ir);
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let patch_name = format!(
        "__patchObjEvt{}",
        binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into())
    );
    stmts.push(format!(
        "api.trackPatch(this, [{deps_js}], function {patch_name}() {{ {gate}var __src; try {{ __src = {body}; }} catch {{ __src = null; }} api.bindObjectListeners({el}, {slot}, __src, this, 'on'); }}, {id_arg});"
    ));
}

fn emit_plain_element(
    tag: &str,
    attrs: &[ViewAttr],
    children: &[ViewNode],
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
    row_key: Option<&str>,
) -> Result<String, String> {
    // `<template>` is a transparent wrapper: it never becomes a DOM element, so
    // its body renders as a fragment at the same position (Vue `<template v-if>` /
    // `<template v-for>` semantics). Rendering a literal `<template>` element put
    // the children into inert content, which dropped them from the page.
    if tag == "template" {
        let frag = fresh("f", next_id);
        stmts.push(format!("var {frag} = api.frag();"));
        for child in emit_nodes(
            children,
            fields,
            scope,
            aliases,
            each_depth,
            handler_ctx,
            ir,
            stmts,
            next_id,
            child_ctors,
            once,
            memo,
        )? {
            stmts.push(format!("{frag}.appendChild({child});"));
        }
        return Ok(frag);
    }
    // `v-once` on this element freezes this subtree (all descendants inherit it).
    let once = once || has_once_marker(attrs);
    let el = fresh("e", next_id);
    // A keyed row root carries its key so SSR can emit `data-vmz-key` and resume
    // can reclaim the row by identity instead of tag order.
    let key_arg = row_key.map(|k| format!(", {k}")).unwrap_or_default();
    stmts.push(format!("var {el} = api.el({}{key_arg});", q(tag)));
    stmts.push(format!("api.adoptEnter({el});"));
    // `v-memo`：v-once 优先；否则本元素成为子树最近一层 memo 门控。
    let memo_owned;
    let memo = if once {
        memo
    } else if let Some(deps_expr) = memo_marker_expr(attrs) {
        memo_owned =
            emit_memo_gate(deps_expr, fields, handler_ctx.methods, scope, aliases, stmts, next_id);
        Some(&memo_owned)
    } else {
        memo
    };
    let merge_plan = collect_merge_attr_plan(attrs);
    for (ai, a) in attrs.iter().enumerate() {
        if a.name == "style:tw"
            || is_merge_attr(&a.name)
            || is_once_marker(&a.name)
            || is_memo_marker(&a.name)
        {
            continue;
        }
        match &a.value {
            ViewAttrValue::Static { value: s } if is_html_attr(&a.name) => {
                stmts.push(format!("api.setHtml({el}, {});", q(s)));
            }
            ViewAttrValue::Static { value: s } if is_show_attr(&a.name) => {
                let cond = bind_template_expr(s, fields, handler_ctx.methods, scope, aliases);
                stmts.push(format!("api.setShow({el}, {cond});"));
            }
            ViewAttrValue::Static { value: s } if is_text_attr(&a.name) => {
                stmts.push(format!("api.setText({el}, {});", q(s)));
            }
            ViewAttrValue::Static { value: s } => {
                let attr_name = if a.name == "className" { "class" } else { a.name.as_str() };
                stmts.push(format!("api.attr({el}, {}, {});", q(attr_name), q(s)));
            }
            // `<button disabled>` / `<option value>` carry no value in the template,
            // so they must still reach the DOM. `true` is the empty-attribute
            // sentinel shared with `BOOLEAN_HTML_ATTRS` and SSR serialization.
            ViewAttrValue::Bare => {
                stmts.push(format!("api.attr({el}, {}, true);", q(&a.name)));
            }
            ViewAttrValue::Interp { expr: e } if is_show_attr(&a.name) => {
                emit_bind_show(
                    e,
                    a.binding,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
            ViewAttrValue::Interp { expr: e } if is_text_attr(&a.name) => {
                emit_bind_text_content(
                    e,
                    a.binding,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
            // `@[expr]` — the listener type comes from the evaluated expression.
            // Re-key the listener whenever that value changes.
            ViewAttrValue::Interp { expr: e } if dynamic_event_inner(&a.name).is_some() => {
                let dyn_expr = dynamic_event_inner(&a.name).expect("guard checked");
                let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
                let name_body =
                    bind_template_expr(dyn_expr, fields, handler_ctx.methods, scope, aliases);
                let raw = wrap_handler(&body, handler_ctx, scope)?;
                let guards = event_guards(&a.modifiers, &el);
                let handler = if guards.is_empty() {
                    raw
                } else {
                    format!("(ev) => {{ {guards} return ({raw})(ev); }}")
                };
                let slot = *next_id;
                *next_id += 1;
                if once {
                    stmts.push(format!(
                        "{{ var __vmzEvtName{slot}; try {{ __vmzEvtName{slot} = {name_body}; }} catch {{ __vmzEvtName{slot} = null; }} api.bindObjectListeners({el}, {slot}, __vmzEvtName{slot} == null ? null : {{ [String(__vmzEvtName{slot})]: {handler} }}, this, \"on\"); }}"
                    ));
                } else {
                    let deps: Vec<String> = collect_template_deps(dyn_expr, fields, scope);
                    let deps_js = deps_js(&with_memo_deps(deps, memo));
                    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
                    let id_arg =
                        a.binding.map(|id| id.0.to_string()).unwrap_or_else(|| "null".into());
                    stmts.push(format!(
                        "(function() {{
  var __vmzOwner{slot} = this;
  function __patchEvt{slot}() {{
    {memo_gate}var __vmzEvtName{slot};
    try {{ __vmzEvtName{slot} = {name_body}; }} catch {{ __vmzEvtName{slot} = null; }}
    api.bindObjectListeners({el}, {slot}, __vmzEvtName{slot} == null ? null : {{ [String(__vmzEvtName{slot})]: {handler} }}, __vmzOwner{slot}, \"on\");
  }}
  api.trackPatch(this, [{deps_js}], __patchEvt{slot}, {id_arg});
}}).call(this);"
                    ));
                }
            }
            ViewAttrValue::Interp { expr: e } if is_event_attr(&a.name) => {
                let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
                let type_name = event_dom_type(&a.name);

                // ---- modifiers extraction ----
                let mods = &a.modifiers;
                let has_capture = mods.iter().any(|m| m == "capture");
                let has_passive = mods.iter().any(|m| m == "passive");
                let has_once = mods.iter().any(|m| m == "once");
                let has_trim = mods.iter().any(|m| m == "trim");
                let has_number = mods.iter().any(|m| m == "number");

                // v-model: @update:xxx → input (default) / change (.lazy)
                let is_vmodel_event = a.name.strip_prefix("@update:").is_some();
                let effective_type = if is_vmodel_event {
                    let has_lazy = mods.iter().any(|m| m == "lazy");
                    if has_lazy { "change".to_string() } else { "input".to_string() }
                } else {
                    type_name.clone()
                };

                // v-model .trim / .number: rewrite handler body `$event`
                let body = if is_vmodel_event && (has_trim || has_number) {
                    let replacement = match (has_trim, has_number) {
                        (true, true) => number_model_cast("$event.trim()"),
                        (true, false) => "$event.trim()".to_string(),
                        (false, true) => number_model_cast("$event"),
                        (false, false) => unreachable!(),
                    };
                    body.replace("= $event)", &format!("= {replacement})"))
                } else {
                    body
                };

                if mods.is_empty() {
                    // ---- no modifiers: zero-overhead path, keep onMethod optimization ----
                    if let Some(method) = parse_this_method_call_arrow(&body) {
                        stmts.push(format!(
                            "api.onMethod({el}, {}, {});",
                            q(&effective_type),
                            q(&method)
                        ));
                    } else {
                        let handler = wrap_handler(&body, handler_ctx, scope)?;
                        if let Some(method) = parse_wrapped_instance_method(&handler) {
                            stmts.push(format!(
                                "api.onMethod({el}, {}, {});",
                                q(&effective_type),
                                q(&method)
                            ));
                        } else {
                            stmts.push(format!("api.on({el}, {}, {handler});", q(&effective_type)));
                        }
                    }
                } else {
                    // ---- with modifiers: inline guards + addEventListener options ----
                    let handler = wrap_handler(&body, handler_ctx, scope)?;

                    // capture / passive / once → addEventListener options object
                    let opts_str = if has_capture || has_passive || has_once {
                        let mut parts = Vec::new();
                        if has_capture {
                            parts.push("capture: true".to_string());
                        }
                        if has_passive {
                            parts.push("passive: true".to_string());
                        }
                        if has_once {
                            parts.push("once: true".to_string());
                        }
                        format!("{{{}}}", parts.join(", "))
                    } else {
                        "undefined".to_string()
                    };

                    // stop / prevent / self → guards prepended to handler body
                    let guards = event_guards(mods, &el);
                    let wrapped = if guards.is_empty() {
                        handler
                    } else {
                        format!("(ev) => {{ {guards} return ({handler})(ev); }}")
                    };

                    stmts.push(format!(
                        "api.on({el}, {}, {wrapped}, {opts_str});",
                        q(&effective_type)
                    ));
                }
            }
            ViewAttrValue::Interp { expr: e } if is_html_attr(&a.name) => {
                emit_bind_html(
                    e,
                    a.binding,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
            // `v-bind="obj"`: keys spread onto the element with removal semantics.
            ViewAttrValue::Interp { .. } if a.name == "v-bind" => {
                emit_bind_object(
                    attrs,
                    ai,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
            // `v-on="obj"`: event names attach through the call-site listener bag.
            ViewAttrValue::Interp { .. } if a.name == "v-on" => {
                emit_event_object(
                    attrs,
                    ai,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
            ViewAttrValue::Interp { expr: e } => {
                emit_bind_attr(
                    e,
                    a.binding,
                    &a.name,
                    &el,
                    fields,
                    handler_ctx.methods,
                    scope,
                    aliases,
                    ir,
                    stmts,
                    once,
                    memo,
                    next_id,
                );
            }
        }
    }
    emit_merge_attr(
        "class",
        "mergeClass",
        &merge_plan.class_parts,
        &el,
        fields,
        handler_ctx.methods,
        scope,
        aliases,
        ir,
        once,
        memo,
        stmts,
        next_id,
    );
    emit_merge_attr(
        "style",
        "mergeStyle",
        &merge_plan.style_parts,
        &el,
        fields,
        handler_ctx.methods,
        scope,
        aliases,
        ir,
        once,
        memo,
        stmts,
        next_id,
    );
    for child in emit_nodes(
        children,
        fields,
        scope,
        aliases,
        each_depth,
        handler_ctx,
        ir,
        stmts,
        next_id,
        child_ctors,
        once,
        memo,
    )? {
        stmts.push(format!("{el}.appendChild({child});"));
    }
    stmts.push("api.adoptLeave();".to_string());
    Ok(el)
}

/// `v-pre` element: the author's spelling is the output.
///
/// Deliberately skips every named-attribute plan (`class`/`style` merge, `v-html`,
/// `v-show`, `v-text`, `v-once`/`v-memo` markers, `className` → `class`) and binds
/// nothing. The node carries `__vmzVerbatim` so SSR skips its special attribute
/// branches for the same element instead of re-deriving the rule.
#[allow(clippy::too_many_arguments)]
fn emit_verbatim_element(
    tag: &str,
    attrs: &[ViewAttr],
    children: &[ViewNode],
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    let el = fresh("e", next_id);
    stmts.push(format!("var {el} = api.el({});", q(tag)));
    stmts.push(format!("{el}.__vmzVerbatim = true;"));
    stmts.push(format!("api.adoptEnter({el});"));
    for a in attrs {
        match &a.value {
            ViewAttrValue::Bare => stmts.push(format!("api.attr({el}, {}, true);", q(&a.name))),
            ViewAttrValue::Static { value: s } => {
                stmts.push(format!("api.attr({el}, {}, {});", q(&a.name), q(s)))
            }
            // Verbatim attrs are lowered as static text. Keeping the expression
            // string literal is the only non-fabricating fallback.
            ViewAttrValue::Interp { expr: e } => {
                stmts.push(format!("api.attr({el}, {}, {});", q(&a.name), q(e)))
            }
        }
    }
    for child in emit_nodes(
        children,
        fields,
        scope,
        aliases,
        each_depth,
        handler_ctx,
        ir,
        stmts,
        next_id,
        child_ctors,
        once,
        memo,
    )? {
        stmts.push(format!("{el}.appendChild({child});"));
    }
    stmts.push("api.adoptLeave();".to_string());
    Ok(el)
}

/// Vue leaves non-prop attributes on the component's root node. VMZ exposes the
/// component boundary as a host element, so these write there instead of being
/// camelized into instance props (`data-testid` → `dataTestid`).
fn is_component_host_attr(name: &str) -> bool {
    name == "id" || name.starts_with("data-") || name.starts_with("aria-")
}

/// Event modifiers that change listener behavior instead of naming a key.
/// Every other modifier is treated as a `KeyboardEvent.key` name, which is how
/// Vue's `withKeys` behaves (`@keydown.page-down`, `@keydown.f1`, …).
const EVENT_BEHAVIOR_MODIFIERS: &[&str] = &[
    "self", "stop", "prevent", "capture", "passive", "once", "exact", "ctrl", "alt", "shift",
    "meta", "lazy", "number", "trim",
];

/// Vue key-modifier aliases mapped to the hyphenated `KeyboardEvent.key` names
/// they accept (`delete` also covers backspace, `esc` covers escape).
fn key_modifier_candidates(modifier: &str) -> &'static [&'static str] {
    match modifier {
        "enter" => &["enter"],
        "tab" => &["tab"],
        "esc" => &["escape", "esc"],
        "space" => &[" ", "space"],
        "delete" => &["delete", "backspace"],
        "up" => &["arrow-up"],
        "down" => &["arrow-down"],
        "left" => &["arrow-left"],
        "right" => &["arrow-right"],
        _ => &[],
    }
}

/// `pageDown` → `page-down`, matching Vue's `hyphenate(event.key)`.
fn hyphenate_key_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (index, ch) in name.chars().enumerate() {
        if ch.is_ascii_uppercase() {
            if index > 0 {
                out.push('-');
            }
            out.extend(ch.to_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// Collect the `KeyboardEvent.key` candidates for a modifier list. Unknown
/// modifiers become key names themselves (Vue parity) so nothing is dropped
/// silently; multiple key modifiers keep Vue's "any of" semantics.
fn collect_key_candidates(mods: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for modifier in mods {
        if EVENT_BEHAVIOR_MODIFIERS.contains(&modifier.as_str()) {
            continue;
        }
        let aliases = key_modifier_candidates(modifier);
        if aliases.is_empty() {
            let key = hyphenate_key_name(modifier);
            if !out.contains(&key) {
                out.push(key);
            }
        } else {
            for key in aliases {
                if !out.iter().any(|existing| existing == key) {
                    out.push((*key).to_string());
                }
            }
        }
    }
    out
}

/// `v-model.number` cast shared with native model lowering: empty and
/// non-numeric values stay strings and only real numbers are converted.
fn number_model_cast(value: &str) -> String {
    format!(
        "((__vmzV) => {{ const __vmzN = Number(__vmzV); return __vmzV === \"\" || Number.isNaN(__vmzN) ? __vmzV : __vmzN; }})({value})"
    )
}

/// Modifier guards shared by static and dynamic event names. Order matches Vue:
/// self → stop → prevent → system keys → `.exact` → key filter.
fn event_guards(mods: &[String], el: &str) -> String {
    let mut guards = String::new();
    if mods.iter().any(|m| m == "self") {
        guards.push_str(&format!("if (ev.target !== {el}) return; "));
    }
    if mods.iter().any(|m| m == "stop") {
        guards.push_str("ev.stopPropagation(); ");
    }
    if mods.iter().any(|m| m == "prevent") {
        guards.push_str("ev.preventDefault(); ");
    }
    // System modifiers: requested keys must be held, and `.exact` rejects
    // every other system key (Vue `withModifiers`).
    let has_exact = mods.iter().any(|m| m == "exact");
    for (mod_name, flag) in
        [("ctrl", "ctrlKey"), ("alt", "altKey"), ("shift", "shiftKey"), ("meta", "metaKey")]
    {
        if mods.iter().any(|m| m == mod_name) {
            guards.push_str(&format!("if (!ev.{flag}) return; "));
        } else if has_exact {
            guards.push_str(&format!("if (ev.{flag}) return; "));
        }
    }
    // Key modifiers filter after the modifier guards (Vue `withKeys`
    // hyphenates `event.key` and skips events without a key). The extra
    // `isComposing` guard keeps an IME confirmation Enter from submitting:
    // browsers report it as `key: "Enter"` with `keyCode 229`.
    let keys = collect_key_candidates(mods);
    if !keys.is_empty() {
        let list = keys.iter().map(|k| q(k)).collect::<Vec<_>>().join(",");
        guards.push_str(&format!(
            r"if ('key' in ev) {{ if (ev.isComposing || ev.keyCode === 229) return; var __vmzKey = String(ev.key).replace(/\B([A-Z])/g, '-$1').toLowerCase(); if ([{list}].indexOf(__vmzKey) < 0) return; }} "
        ));
    }
    guards
}

fn emit_component(
    tag: &str,
    attrs: &[ViewAttr],
    children: &[ViewNode],
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
    row_key: Option<&str>,
) -> Result<String, String> {
    // `v-once`: the host component and its slot subtree are frozen after create.
    let once = once || has_once_marker(attrs);
    // `v-memo`：v-once 优先；否则本组件成为子树最近一层 memo 门控。
    let memo_owned;
    let memo = if once {
        memo
    } else if let Some(deps_expr) = memo_marker_expr(attrs) {
        memo_owned =
            emit_memo_gate(deps_expr, fields, handler_ctx.methods, scope, aliases, stmts, next_id);
        Some(&memo_owned)
    } else {
        memo
    };
    // `<Comp #header>` / `<Comp #[expr]>`: every child belongs to that slot, and the
    // marker must never reach component props.
    let component_slot = slot_marker(attrs);
    let mut client: Option<String> = None;
    let mut prop_parts = Vec::new();
    let mut event_parts: Vec<(String, String)> = Vec::new();
    // `v-bind="obj"` / `v-on="obj"` are object spreads, never props named `vBind`
    // / `vOn`: the spread joins the create props in source order and keeps a
    // per-key binder, the event object keeps a per-call-site listener bag.
    let mut spread_binds: Vec<(String, Vec<String>)> = Vec::new();
    let mut spread_events: Vec<(String, Vec<String>)> = Vec::new();
    // Host-DOM fallthrough: create-time values ride `__hostAttrs`, while
    // interpolated values also keep a reactive patch on the host element.
    let mut host_attr_parts: Vec<String> = Vec::new();
    let mut host_attr_bindings: Vec<(String, Option<BindingId>, String)> = Vec::new();
    // `<component :is>`: `is` selects the target, it is never a prop.
    let mut is_attr: Option<&ViewAttr> = None;
    for a in attrs {
        if a.name == "style:tw" || is_once_marker(&a.name) || is_memo_marker(&a.name) {
            continue;
        }
        if a.name.starts_with('#') {
            continue;
        }
        if tag == "component" && a.name == "is" {
            is_attr = Some(a);
            continue;
        }
        if let Some(strategy) = a.name.strip_prefix("client:") {
            client = Some(if strategy.is_empty() { "load".into() } else { strategy.to_string() });
            continue;
        }
        if a.name == "v-bind" || a.name == "v-on" {
            let ViewAttrValue::Interp { expr: e } = &a.value else {
                continue;
            };
            let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
            let deps = collect_template_deps(e, fields, scope);
            if a.name == "v-bind" {
                prop_parts.push(format!("...api.spreadProps({body})"));
                spread_binds.push((body, deps));
            } else {
                spread_events.push((body, deps));
            }
            continue;
        }
        if is_component_event_attr(&a.name) {
            let ViewAttrValue::Interp { expr: e } = &a.value else {
                continue;
            };
            let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
            let handler = wrap_handler(&body, handler_ctx, scope)?;
            event_parts.push((component_event_name(&a.name), handler));
            continue;
        }
        if is_component_host_attr(&a.name) {
            let value_js = match &a.value {
                ViewAttrValue::Static { value: s } => q(s),
                ViewAttrValue::Bare => "true".to_string(),
                ViewAttrValue::Interp { expr: e } => {
                    bind_template_expr(e, fields, handler_ctx.methods, scope, aliases)
                }
            };
            host_attr_parts.push(format!("{}:{}", q(&a.name), value_js));
            if let ViewAttrValue::Interp { expr: e } = &a.value {
                host_attr_bindings.push((a.name.clone(), a.binding, e.clone()));
            }
            continue;
        }
        let val = match &a.value {
            ViewAttrValue::Static { value: s } => q(s),
            ViewAttrValue::Bare => "true".to_string(),
            ViewAttrValue::Interp { expr: e } => {
                let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
                let wire = component_prop_wire_name(&a.name);
                if wire.starts_with("on")
                    && wire.len() > 2
                    && wire.as_bytes()[2].is_ascii_uppercase()
                {
                    wrap_handler(&body, handler_ctx, scope)?
                } else {
                    body
                }
            }
        };
        let wire = component_prop_wire_name(&a.name);
        prop_parts.push(format!("{}:{}", q(&wire), val));
    }
    if !host_attr_parts.is_empty() {
        prop_parts.push(format!("{}:{{{}}}", q("__hostAttrs"), host_attr_parts.join(",")));
    }
    let props = format!("{{{}}}", prop_parts.join(","));
    let client_arg = match &client {
        Some(c) => q(c),
        None => "null".into(),
    };
    let v = fresh("c", next_id);
    if tag == "component" {
        // `<component :is="expr">`: resolve the target at runtime and swap the
        // mounted child when the evaluated value changes. Islands need a stable
        // hydration contract, so `client:` stays rejected for dynamic targets.
        if let Some(strategy) = &client {
            return Err(format!(
                "`<component :is>` 不支持 `client:{strategy}`：动态目标无法稳定水合，改用具体组件标签"
            ));
        }
        let (is_body, is_deps, is_binding) = match is_attr {
            Some(a) => match &a.value {
                ViewAttrValue::Interp { expr: e } => {
                    let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
                    let (bid, deps, _cf) =
                        bind_payload(e, a.binding, fields, handler_ctx.methods, scope, aliases, ir);
                    (body, with_memo_deps(deps, memo), bid)
                }
                ViewAttrValue::Static { value: s } => (q(s), Vec::new(), None),
                ViewAttrValue::Bare => ("true".to_string(), Vec::new(), None),
            },
            None => ("null".to_string(), Vec::new(), None),
        };
        let deps = deps_js(&is_deps);
        let id_arg = is_binding.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
        let key_arg = row_key.map(|k| format!(", {k}")).unwrap_or_default();
        stmts.push(format!(
            "var {v} = api.dynamicComponent(this, {id_arg}, [{deps}], function() {{ return {is_body}; }}, function() {{ return {props}; }}{key_arg});"
        ));
    } else {
        let ctor_arg = if child_ctors.contains_key(tag) {
            tag.to_string()
        } else {
            // Registry lookup: self-reference, lazy edges, or unit fixtures without a graph.
            q(tag)
        };
        let key_arg = row_key.map(|k| format!(", {k}")).unwrap_or_default();
        stmts.push(format!(
            "var {v} = api.component(this, {ctor_arg}, {props}, {client_arg}{key_arg});"
        ));
    }
    // Interpolated fallthrough attrs patch the host element after it exists.
    for (name, binding, expr) in &host_attr_bindings {
        emit_bind_attr(
            expr,
            *binding,
            name,
            &v,
            fields,
            handler_ctx.methods,
            scope,
            aliases,
            ir,
            stmts,
            once,
            memo,
            next_id,
        );
    }
    for (ev, handler) in &event_parts {
        stmts.push(format!("api.onComponentEvent({v}, {}, {handler});", q(ev)));
    }
    // `v-on="obj"`: attach now (empty deps under `v-once` so the bag is frozen)
    // and let the call-site patch detach keys that leave the object.
    for (i, (body, deps)) in spread_events.iter().enumerate() {
        let deps = if once { String::new() } else { deps_js(&with_memo_deps(deps.clone(), memo)) };
        stmts.push(format!(
            "api.bindComponentEvents(this, {v}, {}, [{deps}], function() {{ return {body}; }});",
            q(&format!("pcev{i}"))
        ));
    }
    // Inside `v-for` the aliases are non-empty: item-scoped props still need a
    // binding, because the item patch list is replayed on every list apply and
    // host-field deps keep theme-like external state reaching the child rows.
    let in_each = !aliases.is_empty();
    if !once && client.is_none() {
        for (i, (body, deps)) in spread_binds.iter().enumerate() {
            let deps = with_memo_deps(deps.clone(), memo);
            // Outside a row nothing can invalidate a dep-free spread, and create
            // already delivered the same keys through `api.spreadProps`.
            if deps.is_empty() && !in_each {
                continue;
            }
            let deps = deps_js(&deps);
            let slot = q(&format!("pcobj{i}"));
            match memo {
                Some(_) => {
                    let last = fresh("memoSpread", next_id);
                    stmts.push(format!("var {last} = null;"));
                    let gate = memo_gate_prelude(memo, stmts, next_id, &format!("return {last};"));
                    stmts.push(format!(
                        "api.bindComponentProps(this, {v}, {slot}, [{deps}], function() {{ {gate}var __o; try {{ __o = {body}; }} catch {{ __o = null; }} {last} = __o; return {last}; }});"
                    ));
                }
                None => {
                    stmts.push(format!(
                        "api.bindComponentProps(this, {v}, {slot}, [{deps}], function() {{ return {body}; }});"
                    ));
                }
            }
        }
        for a in attrs {
            if a.name == "style:tw"
                || a.name.starts_with("client:")
                || a.name.starts_with('#')
                || a.name == "v-bind"
                || a.name == "v-on"
                || (tag == "component" && a.name == "is")
                || is_component_event_attr(&a.name)
                || is_component_host_attr(&a.name)
                || is_once_marker(&a.name)
                || is_memo_marker(&a.name)
            {
                continue;
            }
            let ViewAttrValue::Interp { expr: e } = &a.value else {
                continue;
            };
            let deps = with_memo_deps(collect_template_deps(e, fields, scope), memo);
            // Outside a row nothing can invalidate a dep-free prop, so the patch
            // would never run.
            if deps.is_empty() && !in_each {
                continue;
            }
            let deps = deps_js(&deps);
            let body = bind_template_expr(e, fields, handler_ctx.methods, scope, aliases);
            let wire = component_prop_wire_name(&a.name);
            match memo {
                Some(_) => {
                    // 每个 prop 补丁持有自己的快照；被跳过的轮次写回上一次已应用的值，
                    // 保持子组件 prop 不变。
                    let last = fresh("memoProp", next_id);
                    stmts.push(format!("var {last} = 0;"));
                    let gate = memo_gate_prelude(memo, stmts, next_id, &format!("return {last};"));
                    stmts.push(format!(
                        "api.bindComponentProp(this, {v}, {}, [{deps}], function() {{ {gate}{last} = {body}; return {last}; }});",
                        q(&wire)
                    ));
                }
                None => {
                    stmts.push(format!(
                        "api.bindComponentProp(this, {v}, {}, [{deps}], function() {{ return {body}; }});",
                        q(&wire)
                    ));
                }
            }
        }
    }
    if !children.is_empty() {
        stmts.push(format!("api.adoptEnter({v});"));
        for child in children {
            // `<template #name>` is a transparent wrapper: it must not become a DOM
            // element, and its children project into the named slot.
            //
            // Limits (name-only projection): scope-slot values (`#header="props"`) are
            // ignored instead of dropped, and a dynamic name is evaluated once at create
            // time — a name change later does not move already projected nodes.
            if let Some((slot_name, body)) = slot_template(child) {
                // Named projections live under their own `<slot name="…">` outlet,
                // which resume reaches through a different parked pool than the
                // default outlet. Scope the subset to that outlet so the SSR nodes
                // are reclaimed instead of rebuilt.
                let named_scope = !matches!(slot_name, SlotName::Default);
                if named_scope {
                    stmts.push(adopt_slot_stmt(
                        &v,
                        &slot_name,
                        fields,
                        handler_ctx.methods,
                        scope,
                        aliases,
                    ));
                }
                // `<template v-for #name>`: the loop lives on the wrapper, so the
                // slot receives the whole keyed list fragment instead of one static
                // copy of the body (which left the item alias unbound and dropped
                // every iteration).
                if let ViewNode::Element { attrs, children: loop_body, each: Some(each), .. } =
                    child
                {
                    let frag = emit_each_block(
                        "template",
                        attrs,
                        loop_body,
                        each,
                        fields,
                        scope,
                        aliases,
                        each_depth,
                        handler_ctx,
                        ir,
                        stmts,
                        next_id,
                        child_ctors,
                        once,
                        memo,
                        RowEmit::Template,
                    )?;
                    stmts.push(project_slot_stmt(
                        &v,
                        &slot_name,
                        &frag,
                        fields,
                        handler_ctx.methods,
                        scope,
                        aliases,
                    ));
                    if named_scope {
                        stmts.push("api.adoptLeave();".to_string());
                    }
                    continue;
                }
                let kids = emit_nodes(
                    body,
                    fields,
                    scope,
                    aliases,
                    each_depth,
                    handler_ctx,
                    ir,
                    stmts,
                    next_id,
                    child_ctors,
                    once,
                    memo,
                )?;
                for kid in kids {
                    stmts.push(project_slot_stmt(
                        &v,
                        &slot_name,
                        &kid,
                        fields,
                        handler_ctx.methods,
                        scope,
                        aliases,
                    ));
                }
                if named_scope {
                    stmts.push("api.adoptLeave();".to_string());
                }
                continue;
            }
            let kid = emit_node(
                child,
                fields,
                scope,
                aliases,
                each_depth,
                handler_ctx,
                ir,
                stmts,
                next_id,
                child_ctors,
                once,
                memo,
            )?;
            let slot_name = component_slot.clone().unwrap_or(SlotName::Default);
            stmts.push(project_slot_stmt(
                &v,
                &slot_name,
                &kid,
                fields,
                handler_ctx.methods,
                scope,
                aliases,
            ));
        }
        stmts.push(format!("api.adoptLeave();"));
    }
    Ok(v)
}

/// Slot target of a `<template #name>` child (transparent wrapper, never a DOM element).
fn slot_template(node: &ViewNode) -> Option<(SlotName, &[ViewNode])> {
    let ViewNode::Element { tag, attrs, children, .. } = node else {
        return None;
    };
    if tag != "template" {
        return None;
    }
    Some((slot_marker(attrs)?, children.as_slice()))
}

/// Slot name carried by a `#name` / `#[expr]` attr (`v-slot` on a component or `<template>`).
#[derive(Clone)]
enum SlotName {
    /// `#default` / `v-slot` with no argument.
    Default,
    /// `#header` — literal name.
    Static(String),
    /// `#[expr]` — template expression evaluated where the child is projected.
    Dynamic(String),
}

fn slot_marker(attrs: &[ViewAttr]) -> Option<SlotName> {
    for a in attrs {
        let Some(rest) = a.name.strip_prefix('#') else {
            continue;
        };
        return Some(
            if let Some(inner) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                let inner = inner.trim();
                if inner.is_empty() {
                    SlotName::Default
                } else {
                    SlotName::Dynamic(inner.to_string())
                }
            } else if rest.is_empty() || rest == "default" {
                SlotName::Default
            } else {
                SlotName::Static(rest.to_string())
            },
        );
    }
    None
}

fn project_slot_stmt(
    host: &str,
    slot: &SlotName,
    kid: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
) -> String {
    match slot {
        SlotName::Default => format!("api.projectDefaultSlot({host}, {kid});"),
        SlotName::Static(name) => format!("api.projectNamedSlot({host}, {}, {kid});", q(name)),
        SlotName::Dynamic(expr) => {
            let body = bind_template_expr(expr, fields, methods, scope, aliases);
            format!("api.projectNamedSlot({host}, ({body}), {kid});")
        }
    }
}

/// Resume scope for one named `<template #name>` projection group.
fn adopt_slot_stmt(
    host: &str,
    slot: &SlotName,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
) -> String {
    match slot {
        SlotName::Default => format!("api.adoptEnter({host});"),
        SlotName::Static(name) => format!("api.adoptEnterSlot({host}, {});", q(name)),
        SlotName::Dynamic(expr) => {
            let body = bind_template_expr(expr, fields, methods, scope, aliases);
            format!("api.adoptEnterSlot({host}, ({body}));")
        }
    }
}

/// `v-bind:[expr]` — Vue resolves the attribute name from the expression at patch
/// time. Keeping `[expr]` as the literal attribute name writes a bogus attribute
/// and never touches the intended one.
fn dynamic_arg_inner(name: &str) -> Option<&str> {
    let inner = name.strip_prefix('[')?.strip_suffix(']')?.trim();
    (!inner.is_empty()).then_some(inner)
}

/// `@[expr]` — Vue resolves the listener type from the expression at patch time.
fn dynamic_event_inner(name: &str) -> Option<&str> {
    name.strip_prefix('@').and_then(dynamic_arg_inner)
}

fn emit_bind_attr(
    expr: &str,
    binding: Option<BindingId>,
    attr_name: &str,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let e = sanitize_interp(expr);
    let name = if attr_name == "className" { "class" } else { attr_name };
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    if let Some(dyn_expr) = dynamic_arg_inner(name) {
        let name_body = bind_template_expr(dyn_expr, fields, methods, scope, aliases);
        if once {
            stmts.push(format!(
                "{{ var __v, __n; try {{ __v = {body}; }} catch {{ __v = null; }} try {{ __n = {name_body}; }} catch {{ __n = null; }} if (__n != null) api.attr({el}, String(__n), __v); }}"
            ));
            return;
        }
        let (binding_id, mut deps, _cf_js) =
            bind_payload(&e, binding, fields, methods, scope, aliases, ir);
        for d in collect_template_deps(dyn_expr, fields, scope) {
            if !deps.iter().any(|x| x == &d) {
                deps.push(d);
            }
        }
        let deps_js = deps_js(&with_memo_deps(deps, memo));
        let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
        let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
        let patch_name = format!(
            "__patchAttr{}",
            binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into())
        );
        stmts.push(format!(
            "(function() {{
  var __prevName = null;
  function {patch_name}() {{
    {memo_gate}var __v, __n;
    try {{ __v = {body}; }} catch {{ __v = null; }}
    try {{ __n = {name_body}; }} catch {{ __n = null; }}
    if (__n == null) {{
      if (__prevName !== null) api.attr({el}, __prevName, null);
      __prevName = null;
      return;
    }}
    __n = String(__n);
    if (__prevName !== null && __prevName !== __n) api.attr({el}, __prevName, null);
    api.attr({el}, __n, __v);
    __prevName = __n;
  }}
  api.trackPatch(this, [{deps_js}], {patch_name}, {id_arg});
}}).call(this);",
            patch_name = patch_name,
            memo_gate = memo_gate,
            body = body,
            name_body = name_body,
            el = el,
            deps_js = deps_js,
            id_arg = id_arg
        ));
        return;
    }
    // `v-once`: evaluate at create time only, never register a patch.
    if once {
        stmts.push(format!(
            "{{ var __v; try {{ __v = {body}; }} catch {{ __v = null; }} api.attr({el}, {}, __v); }}",
            q(name)
        ));
        return;
    }
    let (binding_id, deps, cf_js) = bind_payload(&e, binding, fields, methods, scope, aliases, ir);
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    if memo.is_none()
        && cf_js.is_none()
        && let Some(field) = single_field_binding_target(&e, fields, scope, aliases)
    {
        stmts.push(format!("api.specFieldAttr(this, {id_arg}, {}, {el}, {});", q(&field), q(name)));
        return;
    }
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let memo_roots = memo_roots_js(memo);
    let patch_name =
        format!("__patchAttr{}", binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into()));
    if let Some(cf) = cf_js {
        stmts.push(format!(
            "(function() {{
  var __cf = {cf};
  var __memoRoots = {memo_roots};
  var __liveDeps = [{deps_js}];
  var __activeBranch = -1;
  function {patch_name}() {{
    {memo_gate}var __raw;
    try {{ __raw = {body}; }} catch {{ __raw = null; }}
    api.attr({el}, {name_q}, __raw);
    if (!__cf || !__cf.branches) return;
    var __next = -1;
    for (var __i = 0; __i < __cf.branches.length; __i++) {{
      var __b = __cf.branches[__i];
      if (!__b.cond) {{ __next = __i; break; }}
      try {{ if (__b.cond.call(this)) {{ __next = __i; break; }} }} catch {{}}
    }}
    if (__next === __activeBranch) return;
    __activeBranch = __next;
    var __br = __cf.branches[__next];
    var __nd = [].concat(__cf.stable || []).concat((__br && __br.deps) || []).concat(__memoRoots);
    __nd = Array.from(new Set(__nd));
    var __same = __nd.length === __liveDeps.length;
    if (__same) for (var __j = 0; __j < __nd.length; __j++) if (__nd[__j] !== __liveDeps[__j]) {{ __same = false; break; }}
    if (!__same) {{
      api.untrackPatch(this, __liveDeps, {patch_name}, {id_arg});
      __liveDeps = __nd;
      api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
    }}
  }}
  api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
}}).call(this);",
            cf = cf,
            memo_roots = memo_roots,
            deps_js = deps_js,
            memo_gate = memo_gate,
            body = body,
            el = el,
            name_q = q(name),
            patch_name = patch_name,
            id_arg = id_arg
        ));
    } else {
        stmts.push(format!(
            "api.trackPatch(this, [{deps_js}], function() {{ {memo_gate}var __v; try {{ __v = {body}; }} catch {{ __v = null; }} api.attr({el}, {name_q}, __v); }}, {id_arg});",
            deps_js = deps_js,
            memo_gate = memo_gate,
            body = body,
            el = el,
            name_q = q(name),
            id_arg = id_arg
        ));
    }
}

fn emit_bind_html(
    expr: &str,
    binding: Option<BindingId>,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let e = sanitize_interp(expr);
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    // `v-once`: write raw HTML once at create, never register a patch.
    // `api.html` compares the SSR payload digest before writing, so a hydrate
    // whose SSR markup matches keeps the reclaimed subtree instead of reparsing it.
    // The raw value is passed through: `null` means "this create has no payload"
    // (a resumed host keeps its SSR payload) rather than an empty payload.
    if once {
        stmts.push(format!(
            "{{ var __v; try {{ __v = {body}; }} catch {{ __v = null; }} api.html({el}, __v); }}"
        ));
        return;
    }
    let (binding_id, deps, cf_js) = bind_payload(&e, binding, fields, methods, scope, aliases, ir);
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let memo_roots = memo_roots_js(memo);
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let patch_name =
        format!("__patchHtml{}", binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into()));
    if let Some(cf) = cf_js {
        stmts.push(format!(
            "(function() {{
  var __cf = {cf};
  var __memoRoots = {memo_roots};
  var __liveDeps = [{deps_js}];
  var __activeBranch = -1;
  function {patch_name}() {{
    {memo_gate}var __raw;
    try {{ __raw = {body}; }} catch {{ __raw = null; }}
    api.html({el}, __raw);
    if (!__cf || !__cf.branches) return;
    var __next = -1;
    for (var __i = 0; __i < __cf.branches.length; __i++) {{
      var __b = __cf.branches[__i];
      if (!__b.cond) {{ __next = __i; break; }}
      try {{ if (__b.cond.call(this)) {{ __next = __i; break; }} }} catch {{}}
    }}
    if (__next === __activeBranch) return;
    __activeBranch = __next;
    var __br = __cf.branches[__next];
    var __nd = [].concat(__cf.stable || []).concat((__br && __br.deps) || []).concat(__memoRoots);
    __nd = Array.from(new Set(__nd));
    var __same = __nd.length === __liveDeps.length;
    if (__same) for (var __j = 0; __j < __nd.length; __j++) if (__nd[__j] !== __liveDeps[__j]) {{ __same = false; break; }}
    if (!__same) {{
      api.untrackPatch(this, __liveDeps, {patch_name}, {id_arg});
      __liveDeps = __nd;
      api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
    }}
  }}
  api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
}}).call(this);",
            cf = cf,
            memo_roots = memo_roots,
            deps_js = deps_js,
            memo_gate = memo_gate,
            body = body,
            el = el,
            patch_name = patch_name,
            id_arg = id_arg
        ));
    } else {
        stmts.push(format!(
            "api.trackPatch(this, [{deps_js}], function {patch_name}() {{ {memo_gate}var __v; try {{ __v = {body}; }} catch {{ __v = null; }} api.html({el}, __v); }}, {id_arg});",
            deps_js = deps_js,
            memo_gate = memo_gate,
            body = body,
            el = el,
            patch_name = patch_name,
            id_arg = id_arg
        ));
    }
}

/// Emit reactive v-show display toggle: `el.style.display = cond ? '' : 'none'`.
fn emit_bind_show(
    expr: &str,
    binding: Option<BindingId>,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let e = sanitize_interp(expr);
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    // `v-once`: toggle display once at create, never register a patch.
    if once {
        stmts.push(format!(
            "{{ var __cond; try {{ __cond = {body}; }} catch {{ __cond = false; }} {el}.style.display = __cond ? '' : 'none'; }}"
        ));
        return;
    }
    let (binding_id, deps, _cf_js) = bind_payload(&e, binding, fields, methods, scope, aliases, ir);
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let patch_name =
        format!("__patchShow{}", binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into()));
    stmts.push(format!(
        "api.trackPatch(this, [{deps_js}], function {patch_name}() {{ {memo_gate}var __cond; try {{ __cond = {body}; }} catch {{ __cond = false; }} {el}.style.display = __cond ? '' : 'none'; }}, {id_arg});",
        deps_js = deps_js,
        memo_gate = memo_gate,
        body = body,
        el = el,
        patch_name = patch_name,
        id_arg = id_arg
    ));
}

/// Emit reactive v-text textContent binding: `el.textContent = expr`.
fn emit_bind_text_content(
    expr: &str,
    binding: Option<BindingId>,
    el: &str,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    once: bool,
    memo: Option<&MemoCtx>,
    next_id: &mut u32,
) {
    let e = sanitize_interp(expr);
    let body = bind_template_expr(&e, fields, methods, scope, aliases);
    // `v-once`: set textContent once at create, never register a patch.
    if once {
        stmts.push(format!(
            "{{ var __v; try {{ __v = {body}; }} catch {{ __v = null; }} {el}.textContent = __v == null ? '' : String(__v); }}"
        ));
        return;
    }
    let (binding_id, deps, _cf_js) = bind_payload(&e, binding, fields, methods, scope, aliases, ir);
    let deps_js = deps_js(&with_memo_deps(deps, memo));
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let patch_name =
        format!("__patchText{}", binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into()));
    stmts.push(format!(
        "api.trackPatch(this, [{deps_js}], function {patch_name}() {{ {memo_gate}var __v; try {{ __v = {body}; }} catch {{ __v = null; }} {el}.textContent = __v == null ? '' : String(__v); }}, {id_arg});",
        deps_js = deps_js,
        memo_gate = memo_gate,
        body = body,
        el = el,
        patch_name = patch_name,
        id_arg = id_arg
    ));
}

/// Row body flavor inside an `each` schedule: DOM element rows can use the
/// clone kernel, component rows always create instances through `api.component`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowEmit {
    Element,
    Component,
    /// `<template v-for>` row: the transparent wrapper never reaches the DOM,
    /// so each item renders a fragment of the template body children.
    Template,
}

impl RowEmit {
    fn is_component(self) -> bool {
        matches!(self, RowEmit::Component)
    }

    fn is_template(self) -> bool {
        matches!(self, RowEmit::Template)
    }
}

fn emit_each_block(
    tag: &str,
    attrs: &[ViewAttr],
    children: &[ViewNode],
    each: &ViewEach,
    fields: &[String],
    outer_scope: &[String],
    outer_aliases: &[(String, String)],
    each_depth: u32,
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &mut IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    child_ctors: &HashMap<String, String>,
    once: bool,
    memo: Option<&MemoCtx>,
    row: RowEmit,
) -> Result<String, String> {
    // `v-once` on the list element (or an ancestor) freezes the rendered rows.
    let once = once || has_once_marker(attrs);
    // `v-memo` on the list element belongs to every row (Vue semantics: it is documented
    // on the `v-for` row itself), so each row create builds its own snapshot in row scope.
    // A list-level gate would evaluate the row-scoped expression outside that scope and
    // freeze the whole list, so the list patch only inherits an ancestor memo here.
    let depth = each_depth + 1;
    let box_id = format!("box{depth}");
    let mut child_scope = outer_scope.to_vec();
    if !each.as_name.is_empty() && !child_scope.iter().any(|x| x == &each.as_name) {
        child_scope.push(each.as_name.clone());
    }
    if !child_scope.iter().any(|x| x == "index") {
        child_scope.push("index".into());
    }
    let mut child_aliases = outer_aliases.to_vec();
    child_aliases.retain(|(k, _)| k != &each.as_name && k != "index");
    child_aliases.push((each.as_name.clone(), format!("{box_id}.item")));
    child_aliases.push(("index".into(), format!("{box_id}.index")));
    let (binding_id, dep_list) =
        binding_deps(ir, each.list_binding, &each.list_expr, fields, outer_scope);
    let list_root = dep_list
        .first()
        .map(|d| d.split('.').next().unwrap_or(d.as_str()).to_string())
        .unwrap_or_else(|| "list".into());
    let deps = deps_js(&with_memo_deps(dep_list, memo));
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    let list_body = bind_template_expr(
        &each.list_expr,
        fields,
        handler_ctx.methods,
        outer_scope,
        outer_aliases,
    );
    let key_field = if let Some(k) = &each.key_expr {
        let kbody =
            bind_template_expr(k, fields, handler_ctx.methods, &child_scope, &child_aliases);
        format!("key: function({box_id}) {{ return ({kbody}); }}, ")
    } else {
        String::new()
    };
    let key_bound = each
        .key_expr
        .as_ref()
        .map(|k| bind_template_expr(k, fields, handler_ctx.methods, &child_scope, &child_aliases));
    // `v-once` rows never re-render, so the fast clone kernel (and its host-field
    // subscriptions) is disabled — the fat createItem evaluates each row once.
    // `v-memo` rows need the snapshot gate, which the clone kernel cannot express.
    // Component rows are instance creates, not cloneable DOM: always fat createItem.
    let row_kernel = if row.is_component()
        || row.is_template()
        || once
        || has_memo_marker(attrs)
        || children.iter().any(subtree_has_once_marker)
        || children.iter().any(subtree_has_memo_marker)
    {
        String::new()
    } else {
        super::row_kernel::try_emit_row_kernel_js(
            tag,
            attrs,
            children,
            &each.as_name,
            &box_id,
            fields,
            &child_scope,
            &child_aliases,
            key_bound.as_deref(),
        )
        .unwrap_or_default()
    };
    // Client hot path: rowKernel.create / cloneNode. With a kernel, omit fat createItem to
    // shrink bundles — but still emit IR-homologous serializeItem for SSR (same schedule as
    // today's fat createItem). Do not treat rowKernel.html as SSR truth source.
    // Non-kernel rows (component, `v-once`, `v-memo`, `<template v-for>`) have no clone
    // template, so their key must travel on the row root: SSR writes `data-vmz-key` and
    // resume reclaims by identity instead of tag order.
    let row_key = if row_kernel.is_empty() { Some(format!("{box_id}.__vmzKey")) } else { None };
    let item_fn = |ir: &mut IrDepCursor<'_>, next_id: &mut u32| -> Result<String, String> {
        let mut item_stmts = Vec::new();
        let item_root = match row {
            RowEmit::Element => emit_plain_element(
                tag,
                attrs,
                children,
                fields,
                &child_scope,
                &child_aliases,
                depth,
                handler_ctx,
                ir,
                &mut item_stmts,
                next_id,
                child_ctors,
                once,
                memo,
                row_key.as_deref(),
            )?,
            RowEmit::Component => emit_component(
                tag,
                attrs,
                children,
                fields,
                &child_scope,
                &child_aliases,
                depth,
                handler_ctx,
                ir,
                &mut item_stmts,
                next_id,
                child_ctors,
                once,
                memo,
                row_key.as_deref(),
            )?,
            RowEmit::Template => {
                // The transparent wrapper contributes no DOM node: the row root is a
                // fragment holding the template body, so a multi-root body stays one
                // keyed row (Vue `<template v-for>`). The fragment carries the row key
                // so SSR can write an identity marker pair around the row nodes and
                // resume can start the row in its own adoption scope.
                let frag = fresh("f", next_id);
                item_stmts.push(format!("var {frag} = api.fragRow({box_id}.__vmzKey);"));
                for kid in emit_nodes(
                    children,
                    fields,
                    &child_scope,
                    &child_aliases,
                    depth,
                    handler_ctx,
                    ir,
                    &mut item_stmts,
                    next_id,
                    child_ctors,
                    once,
                    memo,
                )? {
                    item_stmts.push(format!("{frag}.appendChild({kid});"));
                }
                item_stmts.push("api.rowEnd();".to_string());
                frag
            }
        };
        Ok(format!(
            "function(api, {box_id}) {{\n{}  return {item_root};\n}}",
            indent_block(&item_stmts.join("\n"))
        ))
    };
    let (create_item, serialize_item_field) = if row_kernel.is_empty() {
        (item_fn(ir, next_id)?, String::new())
    } else {
        let serialize_fn = item_fn(ir, next_id)?;
        ("null".to_string(), format!("serializeItem: {serialize_fn}, "))
    };
    let row_tpl_helper = if row_kernel.is_empty() {
        String::new()
    } else {
        "  var rowTpl = null;\n  function rowTplNode() {\n    if (rowTpl) return rowTpl;\n    var wrap = document.createElement('template');\n    wrap.innerHTML = spec.rowKernel.html;\n    rowTpl = wrap.content.firstElementChild;\n    if (!rowTpl) throw new Error('vmz:rowKernel html produced no element');\n    return rowTpl;\n  }\n".to_string()
    };
    let apply_body = if row_kernel.is_empty() {
        r#"    var nextKeys = new Set();
    var i;
    for (i = 0; i < list.length; i++) nextKeys.add(keyOf(list[i], i));
    for (var k of keyed.keys()) {
      if (!nextKeys.has(k)) {
        var old = keyed.get(k);
        if (old) {
          var oldPatches = old.patches || [];
          for (var op = 0; op < oldPatches.length; op++) {
            var pfn = oldPatches[op];
            api.untrackPatch(inst, pfn.__vmzItemDeps || [], pfn, null);
          }
          if (old.dom) {
            if (Array.isArray(old.dom)) {
              for (var od = 0; od < old.dom.length; od++) if (old.dom[od].parentNode) api.removeNode(old.dom[od]);
            } else if (old.dom.parentNode) api.removeNode(old.dom);
          }
        }
        keyed.delete(k);
      }
    }
    for (i = 0; i < list.length; i++) {
      var item = list[i];
      var key = keyOf(item, i);
      var entry = keyed.get(key);
      if (!entry) {
        var box = { item: item, index: i, __vmzKey: key };
        var prevEach = api._eachCtx;
        var prevInst = api._inst;
        var itemPatches = [];
        api._eachCtx = {
          noteItemBind: function(bId, d, fn) { fn.__vmzItemDeps = d; },
          needDelegate: function() {}
        };
        api._inst = inst;
        api._itemPatches = itemPatches;
        var dom = spec.createItem.call(inst, api, box);
        api._eachCtx = prevEach;
        api._inst = prevInst;
        api._itemPatches = null;
        // `<template v-for>` rows are multi-root: a DocumentFragment is emptied by
        // insertion, so keep the row as its node list and move/remove every node.
        if (dom && dom.nodeType === 11) {
          var rowNodes = [];
          while (dom.firstChild) rowNodes.push(dom.removeChild(dom.firstChild));
          dom = rowNodes;
        }
        entry = { box: box, dom: dom, patches: itemPatches };
        keyed.set(key, entry);
        var host = end.parentNode;
        if (host && Array.isArray(dom)) {
          for (var dn = 0; dn < dom.length; dn++) host.insertBefore(dom[dn], end);
        } else if (host && dom) {
          host.insertBefore(dom, end);
        }
        for (var p = 0; p < itemPatches.length; p++) {
          try { itemPatches[p].call(inst); } catch {}
        }
      } else {
        entry.box.item = item;
        entry.box.index = i;
        var patches = entry.patches || [];
        for (var p = 0; p < patches.length; p++) {
          try { patches[p].call(inst); } catch {}
        }
      }
    }
    // Keyed identity survives a pure reorder (sort by score/owner): move nodes so DOM
    // order matches list order. Unchanged order skips all moves.
    var anchor = end;
    var hostParent = anchor.parentNode;
    if (hostParent) {
      for (i = list.length - 1; i >= 0; i--) {
        var ke = keyed.get(keyOf(list[i], i));
        var knode = ke && (ke.dom || ke);
        if (!knode) continue;
        if (Array.isArray(knode)) {
          if (!knode.length || knode[0].parentNode !== hostParent) continue;
          var klast = knode[knode.length - 1];
          if (klast.nextSibling !== anchor) {
            for (var m = 0; m < knode.length; m++) hostParent.insertBefore(knode[m], anchor);
          }
          anchor = knode[0];
          continue;
        }
        if (knode.nodeType !== 1 || knode.parentNode !== hostParent) continue;
        if (knode.nextSibling !== anchor) hostParent.insertBefore(knode, anchor);
        anchor = knode;
      }
    }"#
        .to_string()
    } else {
        r#"    var rk = spec.rowKernel;
    var ssrEach = spec.serializeItem && api.text && api.text('').__kind === 'text';
    var nextKeys = new Set();
    var i;
    for (i = 0; i < list.length; i++) nextKeys.add(keyOf(list[i], i));
    for (var k of keyed.keys()) {
      if (!nextKeys.has(k)) {
        var old = keyed.get(k);
        if (old) {
          var oldDom = ssrEach && old.dom ? old.dom : old;
          if (oldDom && oldDom.parentNode) api.removeNode(oldDom);
        }
        keyed.delete(k);
      }
    }
    if (ssrEach) {
      for (i = 0; i < list.length; i++) {
        var item = list[i];
        var key = keyOf(item, i);
        var entry = keyed.get(key);
        if (!entry) {
          var box = { item: item, index: i };
          var dom = spec.serializeItem.call(inst, api, box);
          if (dom && dom.__kind === 'el') {
            dom.__vmzKey = key;
            if (!dom.attrs) dom.attrs = Object.create(null);
            dom.attrs['data-vmz-key'] = String(key);
          }
          entry = { box: box, dom: dom, patches: [] };
          keyed.set(key, entry);
          if (dom && end.parentNode) end.parentNode.insertBefore(dom, end);
        } else {
          entry.box.item = item;
          entry.box.index = i;
        }
      }
      return;
    }
    var parent = end.parentNode;
    if (!parent) return;
    // Apply existing rows in place and note the first missing key; `create`
    // skips keys already present, so a mid-list insert reuses trailing rows
    // instead of duplicating them.
    var firstNew = -1;
    for (i = 0; i < list.length; i++) {
      var item = list[i];
      var key = keyOf(item, i);
      var root = keyed.get(key);
      if (root) {
        root.__vmzBox = item;
        rk.apply.call(inst, root, item);
      } else if (firstNew < 0) {
        firstNew = i;
      }
    }
    if (firstNew >= 0) {
      rk.create.call(inst, list, firstNew, rowTplNode(), keyed, parent, end, keyOf, null);
    }
    // Keyed identity survives a pure reorder (sort by score/owner): move nodes so DOM
    // order matches list order. Unchanged order skips all moves.
    var anchor = end;
    for (i = list.length - 1; i >= 0; i--) {
      var ke = keyed.get(keyOf(list[i], i));
      var knode = ke && (ke.dom || ke);
      if (!knode || knode.nodeType !== 1 || knode.parentNode !== parent) continue;
      if (knode.nextSibling !== anchor) parent.insertBefore(knode, anchor);
      anchor = knode;
    }"#
        .to_string()
    };
    let row_kernel_hooks = if row_kernel.is_empty() {
        String::new()
    } else {
        format!(
            "  if (spec.rowKernel && spec.rowKernel.applyByField) {{\n    if (!inst.__vmzEachApplyLeaf) inst.__vmzEachApplyLeaf = Object.create(null);\n    inst.__vmzEachApplyLeaf[{list_root_q}] = function(idx, leaf, item) {{\n      var k = keyOf(item, idx);\n      var root = keyed.get(k);\n      if (!root) return false;\n      var fn = spec.rowKernel.applyByField[leaf];\n      if (typeof fn !== 'function') return false;\n      fn.call(inst, root, item);\n      return true;\n    }};\n    inst.__vmzDrainLeafDirty = function __vmzDrainLeafDirty() {{\n      var ld = inst.__vmzLeafDirty;\n      if (!ld || ld.root !== {list_root_q}) return;\n      var field = ld.field;\n      var fn = spec.rowKernel.applyByField[field];\n      if (typeof fn !== 'function') return;\n      var arr = inst[{list_root_q}];\n      for (var j = 0; j < ld.idxs.length; j++) {{\n        var ix = ld.idxs[j];\n        var it = arr && arr[ix];\n        if (!it) continue;\n        var k = keyOf(it, ix);\n        var root = keyed.get(k);\n        if (root) fn.call(inst, root, it);\n      }}\n      inst.__vmzLeafDirty = null;\n    }};\n  }}\n  if (spec.rowKernel && Array.isArray(spec.rowKernel.hostFields)) {{\n    for (var __hf = 0; __hf < spec.rowKernel.hostFields.length; __hf++) {{\n      (function(hostField) {{\n        api.trackPatch(inst, [hostField], function() {{\n          if (inst.__vmzDestroyed) return;\n          var list = readList();\n          var applyHost = spec.rowKernel.applyByField && spec.rowKernel.applyByField[hostField];\n          for (var i = 0; i < list.length; i++) {{\n            var item = list[i];\n            var key = keyOf(item, i);\n            var root = keyed.get(key);\n            if (!root) continue;\n            if (typeof applyHost === 'function') applyHost.call(inst, root, item);\n            else if (typeof spec.rowKernel.apply === 'function') spec.rowKernel.apply.call(inst, root, item);\n          }}\n        }}, null);\n      }})(spec.rowKernel.hostFields[__hf]);\n    }}\n  }}\n",
            list_root_q = q(&list_root),
        )
    };
    let v = fresh("k", next_id);
    let region_arg = each.region.map(|r| r.0.to_string()).unwrap_or_else(|| "null".into());
    // `v-once`: render the list once at create, never subscribe the list binding.
    let track_line = if once {
        String::new()
    } else {
        format!("  api.trackPatch(inst, [{deps}], apply, {id_arg});\n")
    };
    // `v-memo`: 列表重建同样被最近一层 memo 门控。
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    stmts.push(format!(
        "var {v} = (function() {{
  var inst = this;
  var spec = {{ list: function() {{ return ({list_body}); }}, {key_field}{row_kernel}{serialize_item_field}createItem: {create_item} }};
  var start = api.comment(\"vmz-each:\" + (spec.as || \"\"));
  var end = api.comment(\"/vmz-each\");
  if ({region_arg} != null) start.__vmzRegion = {region_arg};
  var frag = api.frag();
  frag.appendChild(start);
  frag.appendChild(end);
  var keyed = new Map();
{row_kernel_hooks}  var keyScratch = {{ item: null, index: 0 }};
  function itemKey(box) {{
    if (typeof spec.key === 'function') {{
      try {{ return spec.key.call(inst, box); }} catch {{ return box.index; }}
    }}
    return box.index;
  }}
  function keyOf(item, index) {{
    keyScratch.item = item;
    keyScratch.index = index;
    return itemKey(keyScratch);
  }}
  function readList() {{
    var list = [];
    try {{ list = spec.list.call(inst) || []; }} catch {{ list = []; }}
    if (!Array.isArray(list)) list = Array.from(list);
    return list;
  }}
{row_tpl_helper}  function apply() {{
    if (inst.__vmzDestroyed) return;
    {memo_gate}var list = readList();
{apply_body}
  }}
{track_line}  apply();
  return frag;
}}).call(this);",
        row_tpl_helper = row_tpl_helper,
        apply_body = apply_body,
        row_kernel_hooks = row_kernel_hooks,
        v = v,
        list_body = list_body,
        key_field = key_field,
        row_kernel = row_kernel,
        serialize_item_field = serialize_item_field,
        create_item = create_item,
        region_arg = region_arg,
        track_line = track_line,
        memo_gate = memo_gate
    ));
    Ok(v)
}

fn emit_bind_text(
    expr: &str,
    binding: Option<BindingId>,
    fields: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    handler_ctx: ComponentHandlerCtx<'_>,
    ir: &IrDepCursor<'_>,
    stmts: &mut Vec<String>,
    next_id: &mut u32,
    once: bool,
    memo: Option<&MemoCtx>,
) -> Result<String, String> {
    let e = sanitize_interp(expr);
    let v = fresh("t", next_id);
    stmts.push(format!("var {v} = api.text(\"\");"));
    let body = bind_template_expr(&e, fields, handler_ctx.methods, scope, aliases);
    // `v-once`: write the interpolated value once at create, never register a patch.
    if once {
        stmts.push(format!(
            "{{ var __v; try {{ __v = {body}; }} catch {{ __v = null; }} {v}.textContent = String(__v != null ? __v : ''); }}"
        ));
        return Ok(v);
    }
    let (binding_id, deps, cf_js) =
        bind_payload(&e, binding, fields, handler_ctx.methods, scope, aliases, ir);
    let id_arg = binding_id.map(|id| id.to_string()).unwrap_or_else(|| "null".into());
    if memo.is_none()
        && cf_js.is_none()
        && let Some(field) = single_field_binding_target(&e, fields, scope, aliases)
    {
        stmts.push(format!("api.specFieldText(this, {id_arg}, {}, {v});", q(&field)));
        return Ok(v);
    }
    let deps = deps_js(&with_memo_deps(deps, memo));
    let memo_gate = memo_gate_prelude(memo, stmts, next_id, "return;");
    let memo_roots = memo_roots_js(memo);
    let patch_name =
        format!("__patchText{}", binding_id.map(|id| id.to_string()).unwrap_or_else(|| "X".into()));
    if let Some(cf) = cf_js {
        stmts.push(format!(
            "(function() {{
  var __cf = {cf};
  var __memoRoots = {memo_roots};
  var __liveDeps = [{deps}];
  var __activeBranch = -1;
  function {patch_name}() {{
    {memo_gate}var __raw;
    try {{ __raw = {body}; }} catch {{ __raw = null; }}
    {v}.textContent = String(__raw != null ? __raw : '');
    if (!__cf || !__cf.branches) return;
    var __next = -1;
    for (var __i = 0; __i < __cf.branches.length; __i++) {{
      var __b = __cf.branches[__i];
      if (!__b.cond) {{ __next = __i; break; }}
      try {{ if (__b.cond.call(this)) {{ __next = __i; break; }} }} catch {{}}
    }}
    if (__next === __activeBranch) return;
    __activeBranch = __next;
    var __br = __cf.branches[__next];
    var __nd = [].concat(__cf.stable || []).concat((__br && __br.deps) || []).concat(__memoRoots);
    __nd = Array.from(new Set(__nd));
    var __same = __nd.length === __liveDeps.length;
    if (__same) for (var __j = 0; __j < __nd.length; __j++) if (__nd[__j] !== __liveDeps[__j]) {{ __same = false; break; }}
    if (!__same) {{
      api.untrackPatch(this, __liveDeps, {patch_name}, {id_arg});
      __liveDeps = __nd;
      api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
    }}
  }}
  api.trackPatch(this, __liveDeps, {patch_name}, {id_arg});
}}).call(this);",
            cf = cf,
            memo_roots = memo_roots,
            deps = deps,
            memo_gate = memo_gate,
            body = body,
            v = v,
            patch_name = patch_name,
            id_arg = id_arg
        ));
    } else {
        stmts.push(format!(
            "api.trackPatch(this, [{deps}], function {patch_name}() {{ {memo_gate}var __v; try {{ __v = {body}; }} catch {{ __v = null; }} {text}.textContent = String(__v != null ? __v : ''); }}, {id_arg});",
            deps = deps,
            memo_gate = memo_gate,
            body = body,
            text = v,
            patch_name = patch_name,
            id_arg = id_arg
        ));
    }
    Ok(v)
}

/// (bindingId, unionDeps, optional cf object JS)
fn bind_payload(
    expr: &str,
    binding: Option<BindingId>,
    fields: &[String],
    methods: &[String],
    scope: &[String],
    aliases: &[(String, String)],
    ir: &IrDepCursor<'_>,
) -> (Option<u32>, Vec<String>, Option<String>) {
    if looks_like_ternary(expr)
        && let Some(bid) = binding
        && let Some(cf) = ir.control_flow_for_binding(bid.0)
        && let Some((test_src, _, _)) = split_ternary_parts(expr)
    {
        let stable =
            cf.branches.first().map(|b| b.cond_deps.clone()).unwrap_or_else(|| cf.stable.clone());
        let cons_deps = cf.branches.first().map(|b| b.body_deps.clone()).unwrap_or_default();
        let alt_deps = cf.branches.get(1).map(|b| b.body_deps.clone()).unwrap_or_default();
        let mut deps_all = cf.stable.clone();
        for d in stable.iter().chain(cons_deps.iter()).chain(alt_deps.iter()) {
            if !deps_all.iter().any(|x| x == d) {
                deps_all.push(d.clone());
            }
        }
        let stable_js = deps_js(&stable);
        let cons_js = deps_js(&cons_deps);
        let alt_js = deps_js(&alt_deps);
        let test_body = bind_template_expr(&test_src, fields, methods, scope, aliases);
        let cf_js = format!(
            "{{ stable: [{stable_js}], branches: [{{ cond: function() {{ return ({test_body}); }}, deps: [{cons_js}] }},{{ deps: [{alt_js}] }}] }}"
        );
        return (Some(bid.0), deps_all, Some(cf_js));
    }
    let (id, deps) = binding_deps(ir, binding, expr, fields, scope);
    (id, deps, None)
}
