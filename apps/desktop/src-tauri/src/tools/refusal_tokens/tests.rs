use super::*;
use crate::tools::ToolError;
use crate::tools::agent_path::Refusal as PathRefusal;
use crate::tools::ask::{AskAnswer, refusal_for};
use crate::tools::policy::Refusal as PolicyRefusal;
use cmdr_fs::app_path::{AppPathBuf, NotAnAppPath, PathFlavor};
use cmdr_fs::typed_path::TypedPathRefusal;

fn listed(token: &str) -> bool {
    ALL.iter().any(|listed| listed.as_str() == token)
}

#[test]
fn the_list_is_sorted_and_unique() {
    for pair in ALL.windows(2) {
        assert!(
            pair[0].as_str() < pair[1].as_str(),
            "`{}` must sort strictly before `{}`",
            pair[0].as_str(),
            pair[1].as_str()
        );
    }
}

#[test]
fn the_admission_refusals_are_listed() {
    for refusal in [
        PolicyRefusal::InBackground,
        PolicyRefusal::DevOnly("a reason"),
        PolicyRefusal::DirectModeOff,
        PolicyRefusal::NeedsGrant,
        PolicyRefusal::AgentNotAllowed,
        PolicyRefusal::SocketOnly,
        PolicyRefusal::UnscopedTool,
        PolicyRefusal::PaneOutsideGrant,
        PolicyRefusal::PaneUnknown,
        PolicyRefusal::ContentsNotGranted,
        PolicyRefusal::Protected("credentials"),
        PolicyRefusal::NeedsPerson,
    ] {
        assert!(
            listed(refusal.token().as_str()),
            "`{}` isn't in the token list",
            refusal.token()
        );
    }
}

#[test]
fn the_path_doors_refusals_are_listed() {
    let resolved = AppPathBuf::parse("/x", PathFlavor::Posix).expect("a valid path");
    for refusal in [
        PathRefusal::Typed(TypedPathRefusal::Empty),
        PathRefusal::Typed(TypedPathRefusal::NoBase),
        PathRefusal::Typed(TypedPathRefusal::NotAPath(NotAnAppPath::Empty)),
        PathRefusal::Typed(TypedPathRefusal::NotAName),
        PathRefusal::Typed(TypedPathRefusal::OffRoot),
        PathRefusal::LeadsOffVolume { resolved },
        PathRefusal::AmbiguousName,
    ] {
        assert!(
            listed(refusal.token().as_str()),
            "`{}` isn't in the token list",
            refusal.token()
        );
    }
}

#[test]
fn the_ask_gates_refusals_are_listed() {
    for answer in [
        AskAnswer::Declined,
        AskAnswer::Expired,
        AskAnswer::Cancelled,
        AskAnswer::NoWindow,
    ] {
        let error = refusal_for(answer);
        let token = error
            .data
            .as_ref()
            .and_then(|data| data["refusal"].as_str())
            .expect("a token");
        assert!(listed(token), "`{token}` isn't in the token list");
    }
    for error in [
        crate::tools::ask::no_window(),
        crate::tools::ask::changed_while_asking(),
    ] {
        let token = error
            .data
            .as_ref()
            .and_then(|data| data["refusal"].as_str())
            .expect("a token");
        assert!(listed(token), "`{token}` isn't in the token list");
    }
}

/// The crate's typed job tools list their own tokens; every one of them is in the one list.
#[test]
fn the_typed_tools_refusals_are_listed() {
    for token in cmdr_agent_tools::refusal_tokens() {
        assert!(listed(&token), "`{token}` isn't in the token list");
    }
}

/// A token has one key: `refused` writes it, and nothing else may put one on `refusal` or `reason`.
#[test]
fn a_refusal_is_built_only_through_refused_and_carries_its_token_on_one_key() {
    let error = ToolError::refused(ALREADY_EDITING, "Open.").fact("path", "/x");
    let data = error.data.expect("a refusal carries data");
    assert_eq!(data, serde_json::json!({ "refusal": "alreadyEditing", "path": "/x" }));
    assert!(data.get("reason").is_none() && data.get("outcome").is_none());
}

#[test]
#[should_panic(expected = "rides `ToolError::refused`")]
fn with_data_refuses_a_token_on_refusal() {
    let _ = ToolError::invalid_params("No.").with_data(serde_json::json!({ "refusal": "declined" }));
}

#[test]
#[should_panic(expected = "rides `ToolError::refused`")]
fn with_data_refuses_a_token_on_reason() {
    let _ = ToolError::invalid_params("No.").with_data(serde_json::json!({ "reason": "declined" }));
}

#[test]
#[should_panic(expected = "is not a fact")]
fn a_fact_never_takes_the_token_keys() {
    let _ = ToolError::refused(DECLINED, "No.").fact("reason", "because");
}

/// Every refusal the window relays on a round trip (`operation-start-gate.ts`'s `refuseOpening` kinds and
/// `nothingOpened`, `programmatic-confirm.ts`'s, `set_setting`'s, `changedWhileAsking`) is a listed
/// token: an unlisted one would reach a client as `somethingElse`.
#[test]
fn every_refusal_the_window_relays_is_listed() {
    for wire in [
        "readOnly",
        "destination",
        "source",
        "homeFolder",
        "nothingOpened",
        "permanentDelete",
        "notStarted",
        "nameRefused",
        "paneMoved",
        "needsMoveDialog",
        "notSettableOverMcp",
        "onlyOffOverMcp",
        "invalidValue",
        "managedByOrganization",
        "setByTheme",
        "changedWhileAsking",
        "rowsChanged",
        "rowsUnsettled",
        "ambiguousName",
    ] {
        assert_ne!(
            RefusalToken::from_wire(wire),
            SOMETHING_ELSE,
            "`{wire}` isn't in the token list"
        );
    }
    assert_eq!(RefusalToken::from_wire("a spelling nobody listed"), SOMETHING_ELSE);
}
