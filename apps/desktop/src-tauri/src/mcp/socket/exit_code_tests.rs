//! What a `cmdr <verb>` reads off the socket to end with: the exit code beside each real answer. The rules
//! are `ToolId::exit_code_after`'s, tested there over answers written by hand; these come from the tools.

use cmdr_cli::answer_code::{CAPABILITY, META_KEY, WAIT_KEY};
use cmdr_operations::testing::QueuedOperationFixture;
use serde_json::{Value, json};

use super::credit_tests::{app, call_as};
use crate::operations_host::app_engine;
use crate::test_support::TestDir;

#[tokio::test(flavor = "multi_thread")]
async fn each_answer_to_a_verb_brings_its_exit_code() {
    let (app, _data) = app("exit-codes");
    let work = TestDir::new("exit-codes-work");
    let folder = work.canonicalize().expect("a real path");
    let folder = folder.to_str().expect("a Unicode path");
    let ask = async |tool: &str, params: Value| {
        let [welcome, reply] = call_as(&app, "/tmp/test_user_1/agent_a", "cmdr", tool, params).await;
        assert!(
            welcome["result"]["capabilities"]["experimental"][CAPABILITY].is_object(),
            "without it `cmdr` runs no verb: {welcome}"
        );
        reply
    };
    let new = json!({ "parent": folder, "name": "new" });

    let mut dry = new.clone();
    dry["dryRun"] = json!(true);
    let planned = ask("create_folder", dry).await;
    assert_eq!(planned["result"]["_meta"][META_KEY], 0, "{planned}");
    let made = ask("create_folder", new.clone()).await;
    assert_eq!(made["result"]["_meta"][META_KEY], 0, "{made}");
    // A refusal brings its token, and `cmdr` has the code of each.
    let taken = ask("create_folder", new).await;
    assert_eq!(taken["error"]["data"]["refusal"], "alreadyExists", "{taken}");

    let gone = format!("{folder}/not-here/deeper");
    let nowhere = ask("list_dir", json!({ "path": gone })).await;
    assert_eq!(nowhere["result"]["_meta"][META_KEY], 6, "{nowhere}");
    let unsized_ = ask("folder_sizes", json!({ "paths": [gone] })).await;
    assert_eq!(unsized_["result"]["_meta"][META_KEY], 6, "{unsized_}");
    let unknown = ask("operation_status", json!({ "operationId": "op-nobody-has" })).await;
    assert_eq!(unknown["result"]["_meta"][META_KEY], 6, "{unknown}");
    let nothing = ask(
        "queue",
        json!({ "action": "cancel", "operationIds": ["op-nobody-has"] }),
    )
    .await;
    assert_eq!(nothing["result"]["_meta"][META_KEY], 6, "{nothing}");

    // What it cancelled is still stopping, so `cmdr cancel` waits for it.
    let parked = QueuedOperationFixture::park_on(app_engine(), "exit-codes");
    let running = parked.holder_id().as_str();
    let stopping = ask("queue", json!({ "action": "cancel", "operationIds": [running] })).await;
    assert_eq!(stopping["result"]["_meta"][META_KEY], 10, "{stopping}");
    assert_eq!(
        stopping["result"]["_meta"][WAIT_KEY],
        json!({ "operationIds": [running], "exit": 0 })
    );

    // No verb runs it, so there's no code to read.
    let other = ask("read_resource", json!({ "uri": "cmdr://dialogs/available" })).await;
    assert!(
        other["result"].is_object() && other["result"].get("_meta").is_none(),
        "{other}"
    );
    let no_tool = ask("no_such_tool", json!({})).await;
    assert_eq!(no_tool["error"]["data"]["refusal"], "unknownTool", "{no_tool}");
    // A tool's old name says the new one, and one that's another tool's now does too, by the `pane` it sends.
    let gone = ask("mkdir", json!({ "pane": "left", "name": "new" })).await;
    assert_eq!(
        gone["error"]["data"],
        json!({ "refusal": "toolRenamed", "renamedTo": "create_folder_in_pane" }),
        "{gone}"
    );
    let taken = ask("copy", json!({ "pane": "left" })).await;
    assert_eq!(taken["error"]["data"]["refusal"], "invalidParams", "{taken}");
    assert_eq!(taken["error"]["data"]["renamedTo"], "initiate_copy", "{taken}");
}
