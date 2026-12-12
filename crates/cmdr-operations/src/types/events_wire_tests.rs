//! `WriteConflictEvent` on the wire: camelCase fields, and a source size that
//! is exact, a lower bound, or unknown, as `bindings.ts` reads them.

use crate::types::{ConflictId, KnownSize, WriteConflictEvent};

fn sample_event(source_size: Option<u64>) -> WriteConflictEvent {
    let source_size = source_size.map(|bytes| KnownSize::Exact { bytes });
    WriteConflictEvent {
        operation_id: "op-1".to_string(),
        conflict_id: ConflictId(3),
        source_path: "/src/photos".to_string(),
        destination_path: "/dst/photos".to_string(),
        source_size,
        destination_size: Some(KnownSize::Exact { bytes: 4_096 }),
        source_modified: Some(1_700_000_000),
        destination_modified: Some(1_700_000_001),
        destination_is_newer: true,
        size_difference: source_size.and_then(KnownSize::exact).map(|s| 4_096_i64 - s as i64),
        source_is_directory: true,
        destination_is_directory: true,
        destination_is_look_alike: false,
        refused_name: None,
        source_volume_id: None,
        destination_volume_id: None,
        comparable: false,
    }
}

#[test]
fn write_conflict_event_round_trips_with_known_source_size() {
    let event = sample_event(Some(1_024));
    let json = serde_json::to_string(&event).unwrap();
    // camelCase on the wire (matches the FE binding).
    assert!(
        json.contains("\"sourceSize\":{\"kind\":\"exact\",\"bytes\":1024}"),
        "json was: {json}"
    );
    let back: WriteConflictEvent = serde_json::from_str(&json).unwrap();
    assert_eq!(back.source_size, Some(KnownSize::Exact { bytes: 1_024 }));
    assert_eq!(back.size_difference, Some(4_096 - 1_024));
    assert!(back.source_is_directory);
    assert!(back.destination_is_directory);
}

#[test]
fn write_conflict_event_round_trips_with_unknown_source_size() {
    let event = sample_event(None);
    let json = serde_json::to_string(&event).unwrap();
    // `None` serializes as JSON null — the FE renders `(unknown)`.
    assert!(json.contains("\"sourceSize\":null"), "json was: {json}");
    let back: WriteConflictEvent = serde_json::from_str(&json).unwrap();
    assert_eq!(back.source_size, None);
    assert_eq!(back.size_difference, None);
}

/// The `≥` the FE renders hangs off this spelling.
#[test]
fn a_lower_bound_size_names_itself_on_the_wire() {
    let json = serde_json::to_string(&KnownSize::AtLeast { bytes: 12_288 }).unwrap();
    assert_eq!(json, "{\"kind\":\"atLeast\",\"bytes\":12288}");
}
