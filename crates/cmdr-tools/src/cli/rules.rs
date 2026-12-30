//! What the `cli` column must keep to, as a list of what's wrong with a table.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::verbs_file::{fields_of, flag_name};
use super::{Cli, Entry, Verb};

/// The words `cmdr` answers itself, with no table entry behind them. `request-access` leaves once its tool
/// is in the table (#1994's G6a).
pub(super) const OWN_WORDS: [&str; 6] = ["completions", "help", "mcp", "request-access", "setup", "status"];

/// The flags that mean the same on every verb that has them.
const OWN_FLAGS: [&str; 7] = ["help", "json", "jsonl", "no-wait", "params", "timeout", "wait"];

/// Values no verb fixes, though a sibling verb fixes the same field: `(tool, field, value)`.
const VALUES_WITHOUT_A_VERB: [(&str, &str, &str); 1] = [
    // A script says what it wants. Flipping what's there gives another answer each time it runs.
    ("tag_items", "action", "toggle"),
];

/// What a sentence for a person says in place of a tool no verb runs. Any other such tool is `Cmdr`.
pub(super) const WORDS_FOR_TOOLS_WITHOUT_A_VERB: [(&str, &str); 2] = [
    ("about_item", "Cmdr's window"),
    ("operations_rollback", "Cmdr's operation log"),
];

/// What a sentence says in place of a view only MCP has.
pub(super) const WORDS_FOR_VIEWS: [(&str, &str); 2] = [
    ("cmdr://state operations", "cmdr jobs"),
    ("cmdr://state volumes", "cmdr volumes"),
];

/// Everything wrong with `table`, a sentence each.
pub(super) fn problems(table: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    let mut taken: BTreeMap<&str, &str> = OWN_WORDS.iter().map(|word| (*word, "cmdr itself")).collect();
    for entry in table {
        let tool = entry.tool.as_str();
        let words: Vec<&str> = match entry.cli {
            Cli::Verbs(verbs) => verbs.iter().map(|verb| verb.name).collect(),
            Cli::Reserved(word) => vec![word],
            Cli::Not(_) => vec![],
        };
        for word in words {
            if let Some(other) = taken.insert(word, tool) {
                out.push(format!("`{word}` is both `{other}`'s and `{tool}`'s"));
            }
            if !is_kebab(word) {
                out.push(format!("`{word}` ({tool}) isn't lowercase words joined by `-`"));
            }
        }
        match entry.cli {
            Cli::Verbs(verbs) => out.extend(verbs_problems(entry, verbs)),
            Cli::Reserved(word) if !entry.unscoped => {
                out.push(format!(
                    "`{tool}` can keep to a grant now, so give it its verb, `{word}`"
                ));
            }
            Cli::Reserved(_) => {}
            Cli::Not(why) if why.trim().is_empty() || why.contains('\n') => {
                out.push(format!("`{tool}` has no verb and doesn't say why in one line"));
            }
            Cli::Not(_) => {}
        }
    }
    out
}

fn is_kebab(word: &str) -> bool {
    word.split('-')
        .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase()))
}

fn verbs_problems(entry: &Entry, verbs: &[Verb]) -> Vec<String> {
    let tool = &entry.tool;
    let mut out = Vec::new();
    if verbs.is_empty() {
        out.push(format!("`{tool}` has neither a verb nor a reason for having none"));
    }
    if let Some(why) = entry.closed {
        out.push(format!("`{tool}` has a verb no agent may run: {why}"));
    }
    if entry.unscoped {
        out.push(format!(
            "`{tool}` can't keep to a grant yet, so reserve its verb with `Cli::Reserved`"
        ));
    }
    for verb in verbs {
        out.extend(verb_problems(entry, verb));
    }
    out.extend(unfixed_values(entry, verbs));
    out
}

fn verb_problems(entry: &Entry, verb: &Verb) -> Vec<String> {
    let name = verb.name;
    let mut out = Vec::new();
    let fields = fields_of(&entry.schema);
    let known: BTreeSet<&str> = fields.iter().map(|field| field.at.as_str()).collect();
    let new_item = verb.new_item.iter().flat_map(|item| [item.folder, item.name]);
    let by_position: Vec<&str> = verb.args.iter().copied().chain(new_item).collect();
    let fixed = verb.sets.iter().map(|(field, _)| *field);

    let mut named: BTreeSet<&str> = BTreeSet::new();
    for field in by_position
        .iter()
        .copied()
        .chain(fixed)
        .chain(verb.hides.iter().copied())
    {
        if !known.contains(field) {
            out.push(format!(
                "`{name}` names `{field}`, which `{}`'s schema doesn't have",
                entry.tool
            ));
        }
        if !named.insert(field) {
            out.push(format!("`{name}` names `{field}` twice"));
        }
    }
    for (field, _) in verb.help.iter().filter(|(field, _)| !known.contains(field)) {
        out.push(format!(
            "`{name}` explains `{field}`, which `{}`'s schema doesn't have",
            entry.tool
        ));
    }
    let lists = fields.iter().filter(|f| f.many && by_position.contains(&f.at.as_str()));
    if lists.count() > 1 {
        out.push(format!(
            "`{name}` takes two lists by position, so nobody can tell where one ends"
        ));
    }
    if let Some(field) = verb.here {
        if !verb.args.contains(&field) {
            out.push(format!(
                "`{name}` falls back to this folder for `{field}`, which it doesn't take"
            ));
        }
        if !entry.reads {
            out.push(format!(
                "`{name}` changes things, so a path left out has to be refused, not read as this folder"
            ));
        }
    }
    for (field, value) in verb.sets {
        let offered = fields.iter().find(|f| f.at == *field).and_then(|f| f.values.as_ref());
        if !offered.is_some_and(|values| values.contains(&Value::from(*value))) {
            out.push(format!(
                "`{name}` sets `{field}` to `{value}`, which isn't one of its values"
            ));
        }
    }
    for field in fields.iter().filter(|field| !named.contains(field.at.as_str())) {
        let flag = flag_name(&field.at);
        if field.required {
            out.push(format!(
                "`{name}` leaves `{}` to a flag, and the tool requires it",
                field.at
            ));
        }
        if field.in_a_row {
            out.push(format!("`{name}` can't say `{}`: a flag has no rows", field.at));
        }
        if OWN_FLAGS.contains(&flag.as_str()) {
            out.push(format!(
                "`{name}` has a field for `--{flag}`, which `cmdr` answers itself"
            ));
        }
    }
    out
}

/// The values of a field that verbs fix which none of them fixes: something the tool does and no script
/// can ask for.
fn unfixed_values(entry: &Entry, verbs: &[Verb]) -> Vec<String> {
    let fixed: BTreeSet<(&str, &str)> = verbs.iter().flat_map(|verb| verb.sets.iter().copied()).collect();
    let fields: BTreeSet<&str> = fixed.iter().map(|(field, _)| *field).collect();
    let mut out = Vec::new();
    for field in fields_of(&entry.schema) {
        let Some(at) = fields.get(field.at.as_str()) else {
            continue;
        };
        for value in field.values.iter().flatten().filter_map(Value::as_str) {
            let excused = VALUES_WITHOUT_A_VERB.contains(&(entry.tool.as_str(), at, value));
            if !fixed.contains(&(at, value)) && !excused {
                out.push(format!("`{}` has no verb for `{at}: {value}`", entry.tool));
            }
        }
    }
    out
}
