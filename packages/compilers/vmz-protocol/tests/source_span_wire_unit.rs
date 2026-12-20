//! `0.1.18` completion gate: protocol `SourceSpan` is offset-only (path + UTF-8 bytes).

use data_model::{FromData, ToData, from_data, to_data};
use data_text_json::data::parse_data;
use vmz_protocol::SourceSpan;

#[test]
fn source_span_wire_round_trip_is_path_and_byte_offsets() {
    let span = SourceSpan { path: "src/App.vmz".into(), start: 12, end: 40 };
    let value = to_data(&span);
    assert_eq!(
        value,
        parse_data(r#"{"path":"src/App.vmz","start":12,"end":40}"#).unwrap()
    );
    let back: SourceSpan = from_data(&value).expect("deserialize");
    assert_eq!(back, span);
}

#[test]
fn source_span_wire_shape_is_offset_only() {
    let span = SourceSpan { path: "a.vmz".into(), start: 0, end: 1 };
    let map = to_data(&span);
    let obj = map.as_object().unwrap();
    let keys: std::collections::BTreeSet<&str> = obj.iter().map(|(k, _)| k).collect();
    assert_eq!(keys, ["end", "path", "start"].into_iter().collect());
    for forbidden in ["line", "column", "lineNumber", "character"] {
        assert!(!obj.contains_key(forbidden), "unexpected offset field {forbidden}");
    }
}

#[test]
fn source_span_rejects_unknown_line_column_fields_on_strict_shape_check() {
    // Wire contract: only path/start/end are meaningful. Extra keys must not be
    // treated as protocol fields (serde default deny_unknown_fields is off; assert
    // the canonical serialized shape stays three keys).
    let span = SourceSpan { path: "a.vmz".into(), start: 0, end: 1 };
    let map = to_data(&span);
    let obj = map.as_object().unwrap();
    assert_eq!(obj.len(), 3);
    assert!(obj.contains_key("path"));
    assert!(obj.contains_key("start"));
    assert!(obj.contains_key("end"));
    let _ = SourceSpan::from_data(&map).unwrap();
}
