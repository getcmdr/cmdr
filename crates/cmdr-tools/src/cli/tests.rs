use serde_json::{Value, json};

use super::rules::problems;
use super::verbs_file::{fields_of, holds, write};
use super::{Cli, Entry, Verb, Waits, table};
use crate::agent_path;

const VERBS_JSON: &str = include_str!("../../../cmdr-cli/src/verbs.json");

#[test]
fn the_table_keeps_every_rule() {
    assert_eq!(problems(&table()), Vec::<String>::new());
}

/// Run it with `UPDATE_SNAPSHOT=1` after a change to a verb, a schema, or a description, read the diff, and
/// commit it.
#[test]
fn verbs_json_is_up_to_date() {
    let now = write(&table());
    if std::env::var_os("UPDATE_SNAPSHOT").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../cmdr-cli/src/verbs.json");
        std::fs::write(path, &now).unwrap();
        return;
    }
    // Not `assert_eq!`: both texts are thousands of lines.
    let differs = now.lines().zip(VERBS_JSON.lines()).find(|(now, was)| now != was);
    assert!(
        now == VERBS_JSON,
        "crates/cmdr-cli/src/verbs.json is out of date. Run this test with UPDATE_SNAPSHOT=1 and read the diff. \
         First line that differs (now, in the file): {differs:?}"
    );
}

/// A path `cmdr` doesn't know is one would reach the tool relative, and be refused.
#[test]
fn every_path_a_verbs_tool_takes_is_marked_in_the_file() {
    for entry in table().iter().filter(|entry| matches!(entry.cli, Cli::Verbs(_))) {
        let marked = fields_of(&entry.schema)
            .iter()
            .filter(|field| holds(&entry.tool, field).is_some())
            .count();
        assert_eq!(marked, agent_path::fields(&entry.tool).len(), "`{}`", entry.tool);
    }
}

/// `cmdr help` names verbs. A tool's name there would send someone to a command that isn't one.
#[test]
fn no_help_names_a_tool_that_has_a_verb() {
    let file: Value = serde_json::from_str(&write(&table())).unwrap();
    let mut texts = Vec::new();
    for verb in file["verbs"].as_array().unwrap() {
        texts.push(verb["brief"].as_str().unwrap());
        let said = ["args", "flags"]
            .into_iter()
            .flat_map(|key| verb[key].as_array().unwrap());
        texts.extend(said.filter_map(|one| one["help"].as_str()));
    }
    assert_eq!(texts.iter().find(|text| text.contains("cmdr://")), None);
    for entry in table().iter().filter(|entry| entry.tool.contains('_')) {
        let named = texts.iter().find(|text| text.contains(entry.tool.as_str()));
        assert_eq!(named, None, "`{}`", entry.tool);
    }
}

// ── The rules, each over a made-up table that breaks it ──────────────────────

fn entry(tool: &str, cli: Cli) -> Entry {
    Entry {
        tool: tool.to_string(),
        brief: "Does something.",
        schema: json!({
            "type": "object",
            "properties": {
                "paths": { "type": "array", "items": { "type": "string" } },
                "action": { "type": "string", "enum": ["on", "off"] },
                "maxWait": { "type": "integer" },
            },
            "required": ["paths"],
        }),
        cli,
        reads: false,
        closed: None,
        unscoped: false,
        needs: None,
    }
}

const FINE: Cli = Cli::Verbs(&[Verb::new("frob", &["paths"])]);

#[track_caller]
fn assert_one_problem(table: &[Entry], says: &str) {
    assert_eq!(problems(table), [says.to_string()]);
}

#[test]
fn a_table_that_keeps_every_rule_has_no_problems() {
    let table = [entry("frob_items", FINE), entry("sort_pane", Cli::Not("sorts a pane"))];
    assert_eq!(problems(&table), Vec::<String>::new());
}

#[test]
fn a_tool_with_neither_a_verb_nor_a_reason_is_a_problem() {
    assert_one_problem(
        &[entry("new_tool", Cli::Verbs(&[]))],
        "`new_tool` has neither a verb nor a reason for having none",
    );
    assert_one_problem(
        &[entry("new_tool", Cli::Not(" "))],
        "`new_tool` has no verb and doesn't say why in one line",
    );
}

#[test]
fn two_tools_with_one_verb_are_a_problem() {
    assert_one_problem(
        &[entry("frob_items", FINE), entry("frob_more", FINE)],
        "`frob` is both `frob_items`'s and `frob_more`'s",
    );
}

#[test]
fn a_verb_can_take_neither_a_reserved_word_nor_one_of_cmdrs_own() {
    let mut later = entry("frob_later", Cli::Reserved("frob"));
    later.unscoped = true;
    assert_one_problem(
        &[later, entry("frob_items", FINE)],
        "`frob` is both `frob_later`'s and `frob_items`'s",
    );
    const STATUS: Cli = Cli::Verbs(&[Verb::new("status", &["paths"])]);
    assert_one_problem(
        &[entry("app_status", STATUS)],
        "`status` is both `cmdr itself`'s and `app_status`'s",
    );
}

#[test]
fn a_verb_for_a_tool_no_agent_may_run_is_a_problem() {
    let mut unscoped = entry("frob_items", FINE);
    unscoped.unscoped = true;
    assert_one_problem(
        &[unscoped],
        "`frob_items` can't keep to a grant yet, so reserve its verb with `Cli::Reserved`",
    );
    let mut closed = entry("frob_items", FINE);
    closed.closed = Some("it's for direct mode");
    assert_one_problem(
        &[closed],
        "`frob_items` has a verb no agent may run: it's for direct mode",
    );
}

#[test]
fn a_reserved_verb_is_due_once_its_tool_keeps_to_a_grant() {
    assert_one_problem(
        &[entry("frob_items", Cli::Reserved("frob"))],
        "`frob_items` can keep to a grant now, so give it its verb, `frob`",
    );
}

#[test]
fn a_verb_that_disagrees_with_its_schema_is_a_problem() {
    const UNKNOWN: Cli = Cli::Verbs(&[Verb::new("frob", &["paths", "gone"])]);
    const MISSING: Cli = Cli::Verbs(&[Verb::new("frob", &[])]);
    assert_one_problem(
        &[entry("frob_items", UNKNOWN)],
        "`frob` names `gone`, which `frob_items`'s schema doesn't have",
    );
    assert_one_problem(
        &[entry("frob_items", MISSING)],
        "`frob` leaves `paths` to a flag, and the tool requires it",
    );
}

/// `cmdr trash` with its path forgotten must never mean "this folder".
#[test]
fn a_verb_that_changes_things_and_falls_back_to_this_folder_is_a_problem() {
    const HERE: Cli = Cli::Verbs(&[Verb::new("frob", &["paths"]).or_here("paths")]);
    let mut reads = entry("frob_items", HERE);
    reads.reads = true;
    assert_eq!(problems(&[reads]), Vec::<String>::new());
    assert_one_problem(
        &[entry("frob_items", HERE)],
        "`frob` changes things, so a path left out has to be refused, not read as this folder",
    );
}

/// ❗ A change that can start a job and has no wait would end before its work does, with a code that says so
/// and nothing that follows it. The answers are what the tools give (`exit_code.rs`).
#[test]
fn exactly_the_verbs_whose_tool_can_leave_a_job_going_wait_for_it() {
    for entry in table() {
        let Cli::Verbs(verbs) = entry.cli else { continue };
        let started = crate::ToolId::from_wire_name(&entry.tool)
            .exit_code_after(&json!({ "started": "x", "operationId": "op-1" }))
            .and_then(|(_, jobs)| jobs);
        for verb in verbs {
            let expected = match verb.name {
                "cancel" => Some(Waits::ForWhatItStops),
                "job" => Some(Waits::IfAsked),
                // It says what it did, and nothing of a tag is a job.
                "tag" | "untag" => None,
                _ => started.is_some().then_some(Waits::ForItsOwn),
            };
            assert_eq!(verb.waits, expected, "`{}`", verb.name);
        }
    }
}

/// `cmdr` needs a code for every answer, and a tool no verb runs has none to send.
#[test]
fn exactly_the_tools_with_a_verb_have_an_exit_code_for_their_answers() {
    for entry in table() {
        let has_a_verb = matches!(entry.cli, Cli::Verbs(_));
        let code = crate::exit_code::of_answer(&entry.tool, &json!({}));
        assert_eq!(code.is_some(), has_a_verb, "`{}`", entry.tool);
    }
}

/// A new tool that changes things has to say what "done" looks like before a script reads 0.
#[test]
fn an_answer_nobody_listed_is_never_a_done_change() {
    for entry in table().iter().filter(|entry| !entry.reads) {
        for answer in [
            json!({}),
            json!("OK: done."),
            json!({ "state": "queued", "proposalId": 12 }),
        ] {
            // An eject has one kind of answer, and refuses every other way.
            if entry.tool == "eject" {
                continue;
            }
            let code = crate::exit_code::of_answer(&entry.tool, &answer);
            assert_ne!(
                code,
                Some(crate::exit_code::ExitCode::Done),
                "`{}`: {answer}",
                entry.tool
            );
        }
    }
}

#[test]
fn a_value_no_verb_fixes_is_a_problem() {
    const ON: Cli = Cli::Verbs(&[Verb::new("frob", &["paths"]).setting(&[("action", "on")])]);
    assert_one_problem(&[entry("frob_items", ON)], "`frob_items` has no verb for `action: off`");
}

#[test]
fn a_field_that_would_shadow_one_of_cmdrs_own_flags_is_a_problem() {
    let mut taken = entry("frob_items", FINE);
    taken.schema["properties"]["noWait"] = json!({ "type": "boolean" });
    assert_one_problem(
        &[taken],
        "`frob` has a field for `--no-wait`, which `cmdr` answers itself",
    );
}

#[test]
fn a_new_field_becomes_a_flag_with_no_edit_to_the_verb() {
    let mut grown = entry("frob_items", FINE);
    grown.schema["properties"]["find"] = json!({
        "type": "object",
        "properties": { "caseSensitive": { "type": "boolean", "description": "As frob_items does." } },
    });
    let file: Value = serde_json::from_str(&write(&[grown])).unwrap();
    assert_eq!(
        file["verbs"][0]["flags"],
        json!([
            { "name": "action", "field": "action", "type": "string", "values": ["on", "off"] },
            { "name": "max-wait", "field": "maxWait", "type": "integer" },
            { "name": "find-case-sensitive", "field": "find/caseSensitive", "type": "boolean", "help": "As cmdr frob does." },
        ])
    );
}

/// Eight verbs run `queue`, and its own brief is about all of them.
#[test]
fn verbs_that_share_a_tool_each_say_what_they_do() {
    let file: Value = serde_json::from_str(&write(&table())).unwrap();
    let mut said: Vec<(&str, &str)> = (file["verbs"].as_array().unwrap().iter())
        .map(|verb| (verb["brief"].as_str().unwrap(), verb["name"].as_str().unwrap()))
        .collect();
    said.sort_unstable();
    let twice = said.windows(2).find(|pair| pair[0].0 == pair[1].0);
    assert_eq!(twice, None);
}

/// `cmdr` says these to a person in place of the names in Cmdr's sentences.
#[test]
fn the_file_has_a_persons_word_for_each_name_only_mcp_knows() {
    let file: Value = serde_json::from_str(&write(&table())).unwrap();
    let words = &file["words"];
    for (from, to) in [
        ("`copy`", "`cmdr copy`"),
        ("list_dir", "cmdr list"),
        ("queue cancel", "cmdr cancel"),
        ("queue continue_without_gone", "cmdr skip-missing"),
        ("cmdr://state operations", "cmdr jobs"),
        ("operations_rollback", "Cmdr's operation log"),
        ("resolve_conflict", "Cmdr"),
    ] {
        assert_eq!(words[from], json!(to), "{from}");
    }
    for entry in table().iter().filter(|entry| entry.tool.contains('_')) {
        assert!(words[&entry.tool].is_string(), "{}", entry.tool);
    }
    // Plain words mean no tool: "a copy" stays one.
    for plain in ["copy", "tag", "tag set", "search"] {
        assert!(words[plain].is_null(), "{plain}");
    }
}

#[test]
fn a_verb_shows_its_rows_and_its_own_words() {
    const ROWS: Cli = Cli::Verbs(&[Verb::new("frob", &["paths"])
        .saying("Frobs, as frob_items does.")
        .explaining(&[("maxWait", "How long.")])
        .showing("frobbed", &[("SIZE", &["size", "why"])])]);
    let file: Value = serde_json::from_str(&write(&[entry("frob_items", ROWS)])).unwrap();
    let verb = &file["verbs"][0];
    assert_eq!(verb["brief"], json!("Frobs, as cmdr frob does."));
    assert_eq!(verb["flags"][1]["help"], json!("How long."));
    assert_eq!(
        verb["rows"],
        json!({ "at": "frobbed", "columns": [{ "title": "SIZE", "at": ["size", "why"] }] })
    );
    const GONE: Cli = Cli::Verbs(&[Verb::new("frob", &["paths"]).explaining(&[("gone", "Nothing.")])]);
    assert_one_problem(
        &[entry("frob_items", GONE)],
        "`frob` explains `gone`, which `frob_items`'s schema doesn't have",
    );
}

#[test]
fn a_verb_that_fixes_the_action_requires_what_it_takes_by_position() {
    const BY_ID: Cli = Cli::Verbs(&[Verb::new("frob", &["maxWait"])
        .setting(&[("action", "on")])
        .hiding(&["paths"])]);
    let file: Value = serde_json::from_str(&write(&[entry("frob_items", BY_ID)])).unwrap();
    assert_eq!(file["verbs"][0]["args"][0]["required"], json!(true));
}

/// `mkdir` takes a path, and the tool's own words for the name it splits off ask for no path.
#[test]
fn a_verb_that_splits_a_path_asks_for_one() {
    let file: Value = serde_json::from_str(&write(&table())).unwrap();
    let verbs = file["verbs"].as_array().unwrap();
    let split: Vec<&Value> = verbs
        .iter()
        .map(|verb| &verb["args"][0])
        .filter(|arg| arg["lastPartField"].is_string())
        .collect();
    assert_eq!(split.len(), 2);
    for arg in split {
        assert!(
            arg["help"].as_str().unwrap().contains("Its last part is the name"),
            "{arg}"
        );
    }
}
