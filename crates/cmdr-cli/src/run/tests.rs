use serde_json::{Value, json};

use super::*;

fn end(verb: &str, reply: Reply, as_json: bool) -> End {
    let verbs = Verbs::read().expect("the embedded file reads");
    let verb = verbs.find(verb).expect("a verb");
    end_of(&verbs, verb, &json!({}), reply, as_json)
}

fn answer(text: &str, exit: Option<u8>) -> Reply {
    Reply::Answer {
        text: text.to_string(),
        exit,
    }
}

fn refusal(code: i64, data: Value) -> Reply {
    Reply::Refusal {
        code,
        message: "No.".to_string(),
        data,
    }
}

#[test]
fn an_answer_ends_with_the_code_cmdr_sent() {
    for code in [0, 6, 9, 10] {
        assert_eq!(end("list", answer("{}", Some(code)), true).code, code);
    }
}

/// ❗ Whatever Cmdr leaves out, a 0 never comes of it.
#[test]
fn an_answer_with_no_code_is_never_done() {
    for exit in [None, Some(64), Some(130)] {
        assert_eq!(end("trash", answer(r#"{"started":"trash"}"#, exit), true).code, 11);
    }
}

#[test]
fn a_change_that_only_started_says_so_and_isnt_a_zero() {
    let started = end(
        "copy",
        answer(r#"{"started":"copy","operationId":"op-1"}"#, Some(10)),
        false,
    );
    assert_eq!(started.code, 10);
    assert!(started.err.iter().any(|err| err.contains("not done yet")));
    assert!(started.out.is_some_and(|out| out.contains("op-1")));
}

#[test]
fn a_refusal_ends_with_its_tokens_code() {
    for (token, code) in [
        ("pathRelative", 2),
        ("alreadyExists", 3),
        ("a token from a newer Cmdr", 3),
        ("needsGrant", 4),
        ("declined", 5),
        ("sourceUnavailable", 6),
        ("unknownTool", 7),
    ] {
        assert_eq!(
            end("copy", refusal(-32602, json!({ "refusal": token })), true).code,
            code,
            "{token}"
        );
    }
    assert_eq!(end("copy", refusal(-32602, Value::Null), true).code, 2);
    assert_eq!(end("copy", refusal(-32603, Value::Null), true).code, 1);
    assert_eq!(
        end("copy", refusal(-32603, json!({ "outcome": "unknown" })), true).code,
        11
    );
}

#[test]
fn json_is_one_object_on_one_line_whatever_happened() {
    let object = |end: End| -> Value {
        let out = end.out.expect("an object");
        assert!(!out.contains('\n'), "{out}");
        serde_json::from_str(&out).expect("JSON")
    };
    assert_eq!(
        object(end("list", answer("{\n  \"a\": 1\n}", Some(0)), true)),
        json!({ "a": 1 })
    );
    assert_eq!(
        object(end(
            "trash",
            refusal(-32602, json!({ "refusal": "protected", "path": "/x" })),
            true
        )),
        json!({ "refusal": "protected", "message": "No.", "path": "/x" })
    );
    assert_eq!(
        object(end("trash", refusal(-32603, Value::Null), true)),
        json!({ "refusal": null, "message": "No." })
    );
}

#[test]
fn without_json_a_refusal_is_a_sentence_on_stderr_and_nothing_on_stdout() {
    assert_eq!(
        end("trash", refusal(-32602, json!({ "refusal": "protected" })), false),
        End {
            out: None,
            err: vec!["No.".to_string()],
            code: 3
        }
    );
}

/// ❗ A refusal names what was typed, in the sentence of `--json` too, and a name in it stays one line.
#[test]
fn a_refusal_names_the_verb_and_the_flag_that_were_typed() {
    let refused = || Reply::Refusal {
        code: -32602,
        message: "'onConflict' takes 'skip'; got \"a\nb\u{1b}[2J\". Try copy_items again, or trash_items.".to_string(),
        data: json!({ "refusal": "invalidParams", "field": "onConflict" }),
    };
    let sentence = "`--on-conflict` takes 'skip'; got \"a\nb\u{1b}[2J\". Try cmdr copy again, or cmdr trash.";
    let as_json = end("copy", refused(), true).out.expect("an object");
    let said: Value = serde_json::from_str(&as_json).expect("JSON");
    assert_eq!(said["message"], sentence);
    assert_eq!(
        said["field"], "onConflict",
        "a script reads the facts as Cmdr sent them"
    );
    assert_eq!(
        end("copy", refused(), false).err,
        [r#"`--on-conflict` takes 'skip'; got "a\nb\u{1b}[2J". Try cmdr copy again, or cmdr trash."#]
    );
}

#[test]
fn plain_output_is_a_table_and_an_empty_one_says_so_on_stderr() {
    let listed = end(
        "list",
        answer(r#"{"children":[{"name":"a"}],"total":1,"returned":1}"#, Some(0)),
        false,
    );
    assert_eq!(listed.out.as_deref(), Some("NAME  SIZE  MODIFIED\na     -     -"));
    assert_eq!(listed.err, Vec::<String>::new());
    let empty = end(
        "list",
        answer(r#"{"children":[],"total":0,"returned":0}"#, Some(0)),
        false,
    );
    assert_eq!((empty.out, empty.code), (None, 0));
    assert_eq!(empty.err, ["Nothing to show."]);
}

#[test]
fn the_wait_is_mentioned_only_while_no_answer_is_in() {
    let (answered, waiting) = mpsc::channel::<()>();
    assert!(still_quiet_after(Duration::ZERO, &waiting));
    drop(answered);
    assert!(!still_quiet_after(Duration::from_secs(60), &waiting));
}
