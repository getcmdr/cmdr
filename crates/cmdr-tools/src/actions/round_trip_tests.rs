//! A round trip's plain refusal keeps the frontend's typed token.

use super::*;

fn refusal_of(payload: &str) -> ToolError {
    match parse_mcp_ack(payload, "r-1") {
        Some(Err(refusal)) => refusal.into(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_direct_mode_set_setting_refusal_carries_its_token() {
    for token in ["invalidValue", "setByTheme", "managedByOrganization"] {
        let error = refusal_of(&format!(
            r#"{{"requestId":"r-1","ok":false,"refusal":"{token}","error":"No."}}"#
        ));
        assert_eq!(error.data, Some(json!({ "refusal": token })), "for {token}");
        assert_eq!(error.message, "No.");
    }
}

#[test]
fn a_refusal_without_a_token_stays_a_plain_internal_error() {
    let error = refusal_of(r#"{"requestId":"r-1","ok":false,"error":"boom"}"#);
    assert_eq!(error.data, None);
    assert_eq!(error.message, "boom");
}

#[test]
fn an_unknown_spelling_reads_as_something_else_and_an_ok_stays_ok() {
    let error = refusal_of(r#"{"requestId":"r-1","ok":false,"refusal":"brandNew","error":"No."}"#);
    assert_eq!(error.data, Some(json!({ "refusal": "somethingElse" })));
    assert_eq!(parse_mcp_ack(r#"{"requestId":"r-1","ok":true}"#, "r-1"), Some(Ok(())));
    assert_eq!(parse_mcp_ack(r#"{"requestId":"r-2","ok":true}"#, "r-1"), None);
}
