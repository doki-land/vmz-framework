//! Bridge to Boost `compiler.style::tailwind`: Canonical Style Module + reference CSS.

use serde::{Deserialize, Serialize};
use compiler_style::tailwind::{
    CandidateInput, CompileRequest, CompileResponse, Engine, EngineOptions, SourceRef, ThemeInput,
};
use crate::css_serialize::serialize_module;
use vmz_compiler::ReportedDiagnostic;
use vmz_compiler::Severity;

use crate::TwCollection;
use std::ops::Range;

/// Result of lowering a collection through the neutral TW engine.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EngineLowering {
    /// Raw engine compile response (candidates → module).
    pub response: CompileResponse,
    /// Reference CSS only — not a VMZ deployment artifact.
    pub reference_css: String,
}

/// Compile registered tokens via `tailwind::Engine` with optional theme overrides.
pub fn compile_registrations(
    registrations: &[vmz_compiler::TwRegistration],
    theme: ThemeInput,
) -> EngineLowering {
    let mut seen = std::collections::BTreeSet::new();
    let mut candidates = Vec::new();
    for r in registrations {
        if r.token.is_empty() || !seen.insert(r.token.clone()) {
            continue;
        }
        candidates.push(CandidateInput::new(
            r.token.clone(),
            SourceRef::new(r.path.to_string_lossy().into_owned()),
        ));
    }
    let response = Engine::new().compile(CompileRequest {
        candidates,
        theme,
        options: EngineOptions { collect_stats: true },
        ..Default::default()
    });
    let reference_css = serialize_module(&response.module);
    EngineLowering { response, reference_css }
}

/// Compile static tokens via `tailwind::Engine` with optional theme overrides.
///
/// Prefer [`compile_registrations`] for production (provenance per path).
pub fn compile_collection(collection: &TwCollection, theme: ThemeInput) -> EngineLowering {
    let regs: Vec<_> = collection
        .static_tokens
        .iter()
        .map(|t| vmz_compiler::TwRegistration {
            token: t.clone(),
            path: collection.path.clone(),
            kind: vmz_compiler::TwRegKind::StyleTw,
        })
        .collect();
    compile_registrations(&regs, theme)
}

/// Map engine diagnostics onto VMZ diagnostics, attaching token spans when known.
pub fn map_engine_diagnostics(
    collection: &TwCollection,
    lowering: &EngineLowering,
) -> Vec<ReportedDiagnostic> {
    let mut out = Vec::new();
    for d in &lowering.response.diagnostics {
        let span = d.candidate_key.as_ref().and_then(|key| span_for_token(collection, key));
        let severity = match d.severity {
            compiler_style::tailwind::Severity::Error => Severity::Error,
            compiler_style::tailwind::Severity::Warning => Severity::Warning,
            compiler_style::tailwind::Severity::Info => Severity::Advice,
        };
        let mut diag = ReportedDiagnostic::with_severity(
            collection.path.clone(),
            severity,
            format!("vmz::tw::{}", d.code.as_str()),
        )
        .with_arg("detail", d.message.clone());
        if let Some(key) = &d.candidate_key {
            diag = diag.with_arg("token", key.clone());
        }
        if let Some(span) = span {
            diag.diagnostic.span = Some((span.start, span.end));
        }
        out.push(diag);
    }
    out
}

fn span_for_token(collection: &TwCollection, candidate_key: &str) -> Option<Range<u32>> {
    for site in &collection.sites {
        for hit in &site.tokens {
            if hit.token == candidate_key {
                return Some(hit.span.clone());
            }
        }
    }
    // Candidate key may equal the full token string from Engine (stable_key default = token).
    None
}
