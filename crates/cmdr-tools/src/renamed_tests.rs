//! An old call never runs as the tool that has its name now, nor a new call as the one that had it.

use std::collections::BTreeSet;

use cmdr_main_db::types::TurnOrigin;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::table::{tool_cli, tool_offered};
use crate::{Access, Caller, ToolCtx, ToolId, execute_tool, tool_access, tool_schema, validate_params};

/// Every caller a call can come from but one with a grant, whose cells need the running app's panes.
const CALLERS: [Caller; 3] = [
    Caller::External { direct: false },
    Caller::External { direct: true },
    Caller::Agent {
        origin: TurnOrigin::Text,
    },
];

/// The names that had a pane tool and have a path tool now, with the pane tool's new name.
fn changed_hands() -> Vec<(&'static str, &'static str)> {
    let now: BTreeSet<&str> = RENAMED.iter().map(|(_, new)| *new).collect();
    RENAMED.into_iter().filter(|(old, _)| now.contains(old)).collect()
}

/// A call to `name` with each field its schema has.
fn full_call(name: &str) -> Value {
    let schema = tool_schema(name).expect("a tool");
    let fields = schema["properties"].as_object().expect("fields").keys();
    Value::Object(fields.map(|field| (field.clone(), json!("x"))).collect())
}

fn required_call(name: &str) -> Value {
    let schema = tool_schema(name).expect("a tool");
    let fields = schema["required"].as_array().expect("required fields").iter();
    Value::Object(
        fields
            .map(|field| (field.as_str().expect("a name").to_string(), json!("x")))
            .collect(),
    )
}

async fn refused(caller: Caller, name: &str, params: &Value) -> ToolError {
    let app = tauri::test::mock_app();
    let ctx = ToolCtx::for_test(caller, CancellationToken::new());
    execute_tool(app.handle(), &ctx, name, params)
        .await
        .expect_err("nothing runs")
}

#[test]
fn five_names_change_hands_and_ten_mean_nothing_any_more() {
    let names: Vec<&str> = changed_hands().iter().map(|(old, _)| *old).collect();
    assert_eq!(names, ["copy", "move", "compress", "rename", "tag"]);
    for (old, new) in RENAMED {
        assert!(tool_access(new).is_some(), "{new}");
        assert_eq!(tool_access(old).is_some(), names.contains(&old), "{old}");
        assert_eq!(ToolId::from_wire_name(old).is_known(), names.contains(&old), "{old}");
    }
}

#[tokio::test]
async fn a_name_that_means_nothing_any_more_hears_the_new_one_and_runs_nothing() {
    for (old, new) in RENAMED.into_iter().filter(|(old, _)| tool_access(old).is_none()) {
        // Off macOS there's no `tag` to send anyone to.
        let expected = match tool_offered(new) {
            true => json!({ "refusal": "toolRenamed", "renamedTo": new }),
            false => json!({ "refusal": "unknownTool" }),
        };
        for caller in CALLERS {
            for params in [full_call(new), json!({}), Value::Null] {
                let error = refused(caller, old, &params).await;
                assert_eq!(error.data, Some(expected.clone()), "{old} by {caller:?}");
            }
        }
    }
}

/// The one direction: whatever fields a call to the pane tool had, `pane` was one, and the path tool
/// refuses it. Before anyone is asked, or the mock app would answer that there's no window.
#[tokio::test]
async fn an_old_pane_call_to_a_name_that_changed_hands_is_refused_with_the_new_name() {
    for (name, pane_tool) in changed_hands() {
        assert!(required_call(pane_tool).get("pane").is_some(), "{pane_tool}");
        for params in [required_call(pane_tool), full_call(pane_tool), json!({ "pane": null })] {
            let error = validate_params(name, &params).expect_err(name);
            let data = error.data.expect("facts");
            assert_eq!(data["refusal"], "invalidParams", "{name}");
            assert_eq!(data["renamedTo"], pane_tool, "{name}");
            assert!(
                data["missingProperties"]
                    .as_array()
                    .is_some_and(|missing| !missing.is_empty()),
                "{name} is refused twice over: {data}"
            );
            assert!(error.message.contains(pane_tool), "{}", error.message);
            for caller in CALLERS.into_iter().filter(|_| tool_offered(name)) {
                let ran = refused(caller, name, &params).await.data.expect("facts");
                assert_eq!(ran["renamedTo"], pane_tool, "{name} by {caller:?}");
            }
        }
    }
}

/// The other: an older Cmdr has the pane tool under this name, and refuses a call by path.
#[test]
fn a_new_path_call_is_refused_by_the_pane_tool_that_had_the_name() {
    for (name, pane_tool) in changed_hands() {
        for params in [required_call(name), full_call(name)] {
            let error = validate_params(pane_tool, &params).expect_err(name);
            let data = error.data.expect("facts");
            assert_eq!(data["refusal"], "invalidParams", "{name}");
            assert!(
                data["missingProperties"]
                    .as_array()
                    .is_some_and(|missing| missing.contains(&json!("pane"))),
                "{name}: {data}"
            );
            assert!(
                data.get("renamedTo").is_none(),
                "nothing tells this caller to use a pane: {data}"
            );
        }
    }
}

/// ❗ `pane` is what tells an old call from a new one, so a path tool that took it would run the old one.
#[test]
fn no_path_tool_takes_a_pane() {
    for (name, _) in changed_hands() {
        assert!(matches!(
            tool_access(name),
            Some(Access::Sensitive | Access::LightWrite)
        ));
    }
    let with_a_verb = ToolId::KNOWN
        .iter()
        .map(ToolId::as_wire_name)
        .filter(|name| matches!(tool_cli(name), Some(crate::cli::Cli::Verbs(_))));
    for name in with_a_verb.chain(RENAMED.into_iter().skip(9).map(|(_, new)| new)) {
        let schema = tool_schema(name).expect("a tool");
        assert_eq!(schema["additionalProperties"], json!(false), "{name}");
        assert!(schema["properties"].get("pane").is_none(), "`{name}` takes a pane");
    }
}

#[test]
fn a_call_that_is_wrong_for_another_reason_hears_no_other_name() {
    let error = validate_params("copy", &json!({ "paths": ["/a"], "destination": "/b", "colour": 1 })).expect_err("no");
    assert_eq!(error.data.expect("facts").get("renamedTo"), None);
    let error = validate_params("folder_sizes", &json!({ "pane": "left" })).expect_err("no");
    assert_eq!(error.data.expect("facts").get("renamedTo"), None);
}

#[tokio::test]
async fn tool_details_says_the_new_name_of_one_that_is_gone() {
    let answer = crate::meta::execute_tool_details(&json!({ "names": ["mkdir", "copy", "format_drive"] }))
        .await
        .expect("an answer");
    assert_eq!(
        answer["renamed"],
        json!([{ "name": "mkdir", "renamedTo": "create_folder_in_pane" }])
    );
    assert_eq!(answer["unknown"], json!(["mkdir", "format_drive"]));
    assert_eq!(answer["tools"][0]["name"], "copy");
}

#[test]
fn a_plain_word_is_quoted_in_a_sentence() {
    assert_eq!(in_a_sentence("copy"), "`copy`");
    assert_eq!(in_a_sentence("list_dir"), "list_dir");
}
