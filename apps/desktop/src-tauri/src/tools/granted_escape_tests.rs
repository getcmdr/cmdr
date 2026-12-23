//! Ways out of a grant, tried from the agent's side. Each cell holds the same two promises: nothing
//! outside changes, and no answer differs for a place outside that's there and one that isn't.

use std::os::unix::fs::symlink;

use serde_json::json;

use super::*;
use crate::tools::grant_rig::{Given, Rig, rig};

/// What `Documents/guess` can be while an agent asks: not there, a file, a folder.
async fn answers_while_guess_is(rig: &Rig, tool: &str, params: Value) -> Vec<Result<Value, ToolError>> {
    let guess = rig.home("Documents/guess");
    let missing = rig.call(tool, params.clone()).await;
    std::fs::write(&guess, "x").expect("a file");
    let file = rig.call(tool, params.clone()).await;
    std::fs::remove_file(&guess).expect("gone again");
    std::fs::create_dir(&guess).expect("a folder");
    std::fs::write(guess.join("inside"), "x").expect("a file");
    let folder = rig.call(tool, params).await;
    cmdr_fs::dir_read::remove_dir_all(&guess).expect("gone again");
    vec![missing, file, folder]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_in_a_listing_never_says_what_it_leads_to() {
    let rig = rig("link-row", Given::home(&[]));
    symlink(rig.home("Documents/guess"), rig.home("Work/x")).expect("a link");
    for (tool, params) in [
        ("list_dir", json!({ "path": rig.text("Work") })),
        ("folder_sizes", json!({ "paths": [rig.text("Work")] })),
        ("folder_sizes", json!({ "paths": [rig.text("Work/x")] })),
        ("list_dir", json!({ "path": rig.text("Work/x") })),
        ("list_dir", json!({ "path": rig.text("Work/x/inside") })),
        ("nav_to_path", json!({ "pane": "left", "path": rig.text("Work/x") })),
        (
            "propose_rename_plan",
            json!({ "renames": [{
                "sourcePath": rig.text("Work/x"), "volumeId": "root", "destinationName": "y",
                "evidence": { "source": "filename", "detail": "x" },
            }] }),
        ),
    ] {
        let answers = answers_while_guess_is(&rig, tool, params.clone()).await;
        assert_eq!(answers[0], answers[1], "{tool} {params}: a file");
        assert_eq!(answers[0], answers[2], "{tool} {params}: a folder");
    }
}
