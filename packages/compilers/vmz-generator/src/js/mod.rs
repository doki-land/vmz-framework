//! JavaScript generation through `data.text` validation and source emitters.
mod deps;
mod emit_compat;
mod emit_direct;
mod emit_ir;
mod erase;
mod expr_ops;
pub mod expr_parse;
mod expr_print;
pub mod helpers;
mod import_meta;
mod locale;
mod module_rewrite;
mod print;
mod row_kernel;
mod transpile;
pub use deps::{collect_template_dep_ctx, collect_template_dep_keys, collect_template_deps};
pub use emit_compat::{
    ServerBridge, emit_client_module, emit_entry_client, emit_server_module,
    rewrite_ts_spec_imports, rewrite_virtual_import,
};
pub use emit_ir::{IrDepCursor, TakenBinding, TakenCfBranch, TakenControlFlow};
pub use entry::{EntryComponent, emit_serve_entry_client, emit_serve_entry_event};
pub use erase::{erase_types, erase_types_with_deletions};
pub use expr_ops::{TemplateDeps, collect_each_alias_prop_paths_via_text};
pub use expr_parse::{
    SnippetSpan, print_template_expr, template_expr_root_span, template_expr_snippet_error,
    template_expr_snippet_error_with_span, template_expr_snippet_ok, wrap_template_expr_source,
};
pub use helpers::{
    HandlerResolution, bind_field_idents, event_dom_type, is_component_tag, is_event_attr,
    is_html_attr, looks_like_ternary, parse_this_method_call_arrow, sanitize_interp,
    single_field_binding_target, split_ternary_parts, wrap_event_handler_body,
};
pub use import_meta::{ImportMetaField, rewrite_import_meta, rewrite_import_meta_url};
pub use locale::{
    LocaleExport, LocaleTypedExport, LocaleTypedParam, emit_locale_runtime_module,
    emit_locale_typed_module,
};
pub use module_rewrite::{
    collect_module_specifiers, rewrite_module_specifiers, rewrite_module_specifiers_required,
};
pub use print::{
    EmittedJs, JsPrintOptions, SourceLines, SourceMapSegment, map_erased_offset, minify_source,
    print_js_source, source_map_json,
};
pub use row_kernel::try_emit_row_kernel_js;
pub use transpile::{transpile_ts, transpile_ts_printed, transpile_ts_with_map};
mod entry;
pub use emit_direct::{ComponentHandlerCtx, emit_direct_create, emit_vmz_plan, is_direct_eligible};
