//! Tool results reach the prompt as compact rows (`agent/compact`), and nothing else sees them.

use serde_json::{Value, json};

use super::test_support::*;
use super::*;
use crate::tools::ToolId;

fn listing(rows: usize) -> Value {
    let children: Vec<Value> = (0..rows)
        .map(|i| {
            json!({ "name": format!("test file {i:04}.pdf"), "size": 348_254_267, "sizeHuman": "332.1 MiB",
                    "modified": 1_797_804_688, "modifiedHuman": "2026-12-20" })
        })
        .collect();
    json!({ "children": children, "total": rows, "returned": rows })
}

fn assemble(transcript: &[AgentMessage], budget: usize) -> AssembledPrompt {
    assemble_prompt(&prefix(None, &[]), transcript, &envelope_at(100), offset(), budget)
}

fn text_at(prompt: &AssembledPrompt, index: usize) -> &str {
    tool_result_part(&prompt.messages[index])
        .content
        .as_str()
        .expect("a compact result is text")
}

#[test]
fn a_listing_goes_out_compact_and_the_transcript_keeps_the_full_json() {
    let transcript = vec![
        user("what's here?", 1),
        assistant_tool_call("c1", ToolId::ListDir, json!({ "path": "~" }), 2),
        tool_result("c1", listing(20), 3),
    ];
    let before = transcript.clone();
    let prompt = assemble(&transcript, BUDGET);
    assert!(text_at(&prompt, 2).starts_with("{\"readRows\":"));
    assert_eq!(transcript, before);
}

#[test]
fn a_later_call_that_reuses_the_id_leaves_an_earlier_result_byte_identical() {
    let mut transcript = vec![
        user("what's here?", 1),
        assistant_tool_call("call_0", ToolId::ListDir, json!({ "path": "~" }), 2),
        tool_result("call_0", listing(20), 3),
    ];
    let first = text_at(&assemble(&transcript, BUDGET), 2).to_string();
    transcript.push(assistant_tool_call(
        "call_0",
        ToolId::ListDir,
        json!({ "path": "~", "exact": true }),
        4,
    ));
    transcript.push(tool_result("call_0", listing(20), 5));
    let prompt = assemble(&transcript, BUDGET);
    assert_eq!(text_at(&prompt, 2), first);
    assert!(
        text_at(&prompt, 4).contains("348254267"),
        "the second one asked for exact values"
    );
}

/// The budget counts what's sent, so a history that fits once compact isn't trimmed for its JSON.
#[test]
fn the_budget_measures_the_compact_size() {
    let listed = listing(200);
    let full = estimate_tokens_of_value(&listed);
    let transcript = vec![
        user("what's here?", 1),
        assistant_tool_call("c1", ToolId::ListDir, json!({}), 2),
        tool_result("c1", listed, 3),
        assistant_text("Files.", 4),
        user("and now?", 5),
    ];
    let prompt = assemble(&transcript, full);
    assert_eq!(prompt.elision.elided_results, 0);
    assert!(prompt.elision.estimated_tokens < full / 2);

    // Over even the compact size, the stub says what dropping it freed.
    let prompt = assemble(&transcript, 100);
    assert_eq!(prompt.elision.elided_results, 1);
    assert!(prompt.elision.elided_tokens < full / 2);
}
