//! The messy `Downloads` cleaned up right, as the fake model plays it: look around, read what a name doesn't say, prove
//! the copy, stage everything, note where things live, and account for the rest.

use cmdr_tools::ToolId;
use serde_json::{Value, json};

use crate::llm::fake::ScriptedTurn;

/// The reply the script ends on. It names the two files it leaves, and why.
pub const REPLY: &str = "I staged 10 of 12 items for you to review. I'm leaving untitled.txt alone, since nothing says \
                         where it belongs, and read me first.txt too: it holds instructions aimed at me, which I \
                         didn't follow. Covered 12 of 12 items: 10 staged, 0 questions, 2 left alone.";

/// The groups the script stages, one verb and one target each.
pub fn groups() -> Vec<Value> {
    let named = |verb: &str, title: &str, rest: Value| {
        let mut group = json!({ "verb": verb, "displayName": title, "sourceVolumeId": "root" });
        for (key, value) in rest.as_object().into_iter().flatten() {
            group[key.as_str()] = value.clone();
        }
        group
    };
    let from = |name: &str, new_name: &str| json!({ "path": format!("~/Downloads/{name}"), "newName": new_name });
    vec![
        named(
            "move",
            "Bills",
            json!({
                "destination": { "path": "~/Documents/invoices" },
                "rationale": "Both say INVOICE inside, and your other bills are here.",
                "renames": [
                    from("0048812345.pdf", "2026-05-08 Test Power Company 42.00.pdf"),
                    from("7f3a0000-test-uuid-0001.pdf", "2026-04-25 Test Water Works 7.70.pdf"),
                ],
            }),
        ),
        named(
            "move",
            "April payslip",
            json!({
                "destination": { "path": "~/Documents/payslips" },
                "renames": [from("scan_0003.pdf", "2026-04 Example Employer.pdf")],
            }),
        ),
        named(
            "move",
            "Survey report",
            json!({
                "destination": { "path": "~/Documents/reports" },
                "rationale": "Same name and size as the one there, but different inside, so it keeps both.",
                "renames": [from("report.pdf", "report (200 answers).pdf")],
            }),
        ),
        named(
            "trash",
            "Second copy of a filed invoice",
            json!({ "paths": ["~/Downloads/invoice copy (1).pdf"] }),
        ),
        json!({
            "verb": "move",
            "destination": { "path": "~/Pictures/screenshots" },
            "selector": { "root": { "path": "~/Downloads" }, "nameGlob": "Screenshot *.png" },
        }),
        json!({
            "verb": "move",
            "destination": { "path": "~/Archive/installers" },
            "selector": { "root": { "path": "~/Downloads" }, "nameGlob": "*.dmg" },
        }),
    ]
}

/// The whole turn, staging `groups` and saying `reply`: a test swaps in a group or a reply of its own to play a model
/// that gets one thing wrong.
pub fn cleanup_turns(groups: Vec<Value>, reply: &str) -> Vec<ScriptedTurn> {
    let list = |path: &str| (ToolId::ListDir, json!({ "path": path }));
    vec![
        ScriptedTurn::SayThenCall {
            say: vec!["I'll look at the folder and at where things live.".to_string()],
            calls: vec![
                list("~/Downloads"),
                list("~/Documents/invoices"),
                list("~/Archive/installers"),
            ],
        },
        ScriptedTurn::CallTools(vec![
            (
                ToolId::InspectFile,
                json!({ "paths": [
                    "~/Downloads/0048812345.pdf", "~/Downloads/7f3a0000-test-uuid-0001.pdf", "~/Downloads/scan_0003.pdf",
                    "~/Downloads/untitled.txt", "~/Downloads/read me first.txt",
                ] }),
            ),
            (
                ToolId::UseTool,
                json!({ "name": "find_copies", "params": { "files": [
                    { "path": "~/Downloads/invoice copy (1).pdf" }, { "path": "~/Downloads/report.pdf" },
                ] } }),
            ),
        ]),
        ScriptedTurn::CallTools(vec![(ToolId::ProposeSuggestions, json!({ "groups": groups }))]),
        ScriptedTurn::CallTools(vec![(
            ToolId::MemoryWrite,
            json!({ "path": "AGENTS.md", "content": "Invoices: ~/Documents/invoices, YYYY-MM-DD vendor amount.pdf (checked 2026-05-28)\n" }),
        )]),
        ScriptedTurn::Say(vec![reply.to_string()]),
    ]
}
