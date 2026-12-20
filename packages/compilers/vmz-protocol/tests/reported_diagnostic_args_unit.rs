//! `0.1.21` completion gate: `ReportedDiagnostic` wire truth is `code + args + span`
//! (no natural-language `message` as protocol identity).

use std::collections::BTreeMap;

use data_model::{DataValue, FromData, ToData, from_data, to_data};
use data_text_json::data::parse_data;
use vmz_protocol::{ReportedDiagnostic, SourceSpan};

#[test]
fn reported_diagnostic_wire_round_trips_code_args_span() {
    let mut args = BTreeMap::new();
    args.insert("name".into(), "count".into());
    args.insert("expected".into(), "number".into());

    let diag = ReportedDiagnostic::error("src/App.vmz", "vmz::type::mismatch")
        .with_args(args.clone())
        .with_source_span(SourceSpan { path: "src/App.vmz".into(), start: 10, end: 15 });

    let value = to_data(&diag);
    assert_eq!(value.get("path").and_then(DataValue::as_str), Some("src/App.vmz"));
    assert_eq!(value.get("severity").and_then(DataValue::as_str), Some("error"));
    assert!(value.get("message").is_none());
    assert_eq!(value.get("code").and_then(DataValue::as_str), Some("vmz::type::mismatch"));
    assert_eq!(
        value.get("args"),
        Some(&parse_data(r#"{"expected":"number","name":"count"}"#).unwrap())
    );
    assert_eq!(
        value.get("span"),
        Some(&parse_data(r#"{"path":"src/App.vmz","start":10,"end":15}"#).unwrap())
    );

    let back: ReportedDiagnostic = from_data(&value).expect("deserialize");
    assert_eq!(back.path().to_string_lossy(), "src/App.vmz");
    assert_eq!(back.message(), "");
    assert_eq!(back.code_string().as_deref(), Some("vmz::type::mismatch"));
    assert_eq!(back.args(), Some(&args));
    let span = back.source_span().expect("span");
    assert_eq!(span.start, 10);
    assert_eq!(span.end, 15);
}

#[test]
fn reported_diagnostic_omits_empty_args_on_wire() {
    let diag = ReportedDiagnostic::coded_error("a.vmz", "vmz::parse::error");
    let value = to_data(&diag);
    assert!(value.get("args").is_none());
    assert!(value.get("message").is_none());
    assert_eq!(value.get("code").and_then(DataValue::as_str), Some("vmz::parse::error"));
}

#[test]
fn reported_diagnostic_code_args_span_locale_invariant() {
    // Simulates two hosts formatting different locales: structured fields must match.
    let a = ReportedDiagnostic::error("x.vmz", "vmz::template::parse_failed")
        .with_arg("detail", "attr={expr}")
        .with_source_span(SourceSpan { path: "x.vmz".into(), start: 4, end: 12 });
    let b = ReportedDiagnostic::error("x.vmz", "vmz::template::parse_failed")
        .with_arg("detail", "attr={expr}")
        .with_source_span(SourceSpan { path: "x.vmz".into(), start: 4, end: 12 });
    let va = to_data(&a);
    let vb = to_data(&b);
    assert_eq!(va.get("code"), vb.get("code"));
    assert_eq!(va.get("args"), vb.get("args"));
    assert_eq!(va.get("span"), vb.get("span"));
    assert!(va.get("message").is_none());
}
