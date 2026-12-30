//! Writes `crates/cmdr-cli/src/verbs.json`: each verb with the arguments and flags its tool's schema gives
//! it.

use serde_json::{Map, Value, json};

use super::rules::OWN_WORDS;
use super::{Cli, Entry, Verb};
use crate::exit_code::ExitCode;
use crate::{agent_path, refusal_tokens};

/// One thing a schema lets a caller say. A nested object is its fields, and a list of rows is its first
/// row's.
#[derive(Debug)]
pub(super) struct Field {
    /// Where it sits: `paths`, `find/query`, `renames/0/path`.
    pub(super) at: String,
    /// `string`, `integer`, `number`, or `boolean`: a list's is its items'.
    kind: String,
    pub(super) many: bool,
    pub(super) required: bool,
    pub(super) in_a_row: bool,
    pub(super) values: Option<Vec<Value>>,
    help: Option<String>,
}

/// Every field of `schema`, in its order.
pub(super) fn fields_of(schema: &Value) -> Vec<Field> {
    let mut out = Vec::new();
    collect(schema, "", true, false, &mut out);
    out
}

fn collect(object: &Value, prefix: &str, required_above: bool, in_a_row: bool, out: &mut Vec<Field>) {
    let required = |name: &str| {
        let listed = object["required"].as_array();
        required_above && listed.is_some_and(|names| names.iter().any(|n| n == name))
    };
    for (name, schema) in object["properties"].as_object().into_iter().flatten() {
        let at = format!("{prefix}{name}");
        let items = schema.get("items");
        let value = items.unwrap_or(schema);
        let kind = value["type"].as_str().expect("every schema node has one type");
        if kind == "object" {
            let row = if items.is_some() { "0/" } else { "" };
            let below = format!("{at}/{row}");
            collect(value, &below, required(name), in_a_row || items.is_some(), out);
            continue;
        }
        out.push(Field {
            kind: kind.to_string(),
            many: items.is_some(),
            required: required(name),
            in_a_row,
            values: value["enum"].as_array().cloned(),
            help: schema["description"].as_str().map(str::to_string),
            at,
        });
    }
}

/// A field's name on the command line: `destinationVolumeId` is `destination-volume-id`, and `find/query`
/// is `find-query`.
pub(super) fn flag_name(at: &str) -> String {
    let mut out = String::new();
    for c in at.chars() {
        match c {
            '/' => out.push('-'),
            _ if c.is_ascii_uppercase() => out.extend(['-', c.to_ascii_lowercase()]),
            _ => out.push(c),
        }
    }
    out
}

/// The file's whole text.
pub(super) fn write(table: &[Entry]) -> String {
    let words = Words::of(table);
    let mut reserved: Vec<&str> = OWN_WORDS.to_vec();
    let mut verbs = Vec::new();
    for entry in table {
        match entry.cli {
            Cli::Verbs(all) => verbs.extend(all.iter().map(|verb| verb_json(entry, verb, &words))),
            Cli::Reserved(word) => reserved.push(word),
            Cli::Not(_) => {}
        }
    }
    reserved.sort_unstable();
    let file = json!({
        "about": "Generated from crates/cmdr-tools/src/table.rs and refusal_tokens.rs. UPDATE_SNAPSHOT=1 over cmdr-tools' `verbs_json_is_up_to_date` writes it.",
        "reserved": reserved,
        "exitCodes": exit_codes(),
        "verbs": verbs,
    });
    let mut text = serde_json::to_string_pretty(&file).expect("it's plain JSON");
    text.push('\n');
    text
}

/// Each refusal token whose code isn't the one every other token has, with that code.
fn exit_codes() -> Map<String, Value> {
    refusal_tokens::ALL
        .iter()
        .filter(|token| token.exit_code() != ExitCode::Refused)
        .map(|token| (token.as_str().to_string(), json!(token.exit_code().code())))
        .collect()
}

fn verb_json(entry: &Entry, verb: &Verb, words: &Words) -> Value {
    let mut out = Map::new();
    out.insert("name".into(), json!(verb.name));
    out.insert("tool".into(), json!(entry.tool));
    out.insert("does".into(), json!(if entry.reads { "reads" } else { "changes" }));
    if verb.takes_away {
        out.insert("takesAway".into(), json!(true));
    }
    out.insert("brief".into(), json!(words.in_text(entry.brief)));
    if let Some(needs) = entry.needs {
        let needs = match needs {
            crate::Needs::ColorTags => "colorTags",
            crate::Needs::MemoryDiagnostics => "memoryDiagnostics",
            crate::Needs::CpuDiagnostics => "cpuDiagnostics",
        };
        out.insert("needs".into(), json!(needs));
    }
    if !verb.sets.is_empty() {
        let sets: Map<String, Value> = verb
            .sets
            .iter()
            .map(|(at, value)| ((*at).into(), json!(value)))
            .collect();
        out.insert("sets".into(), Value::Object(sets));
    }

    let fields = fields_of(&entry.schema);
    let field = |at: &str| fields.iter().find(|field| field.at == at).expect("`rules` checked it");
    let mut args = Vec::new();
    if let Some(item) = verb.new_item {
        args.push(json!({
            "name": "path",
            "field": item.folder,
            "lastPartField": item.name,
            "type": "string",
            "required": true,
            "holds": "path",
            "help": words.in_text(field(item.name).help.as_deref().unwrap_or_default()),
        }));
    }
    for at in verb.args {
        let name = flag_name(at.rsplit('/').next().unwrap_or(at));
        // A schema can't require what only one `action` takes, so a verb that fixes the action does.
        let or_here = verb.here == Some(*at);
        let required = !or_here && (field(at).required || !verb.sets.is_empty());
        let mut arg = field_json(entry, &name, field(at), required, words);
        if or_here {
            arg["orHere"] = json!(true);
        }
        args.push(arg);
    }
    out.insert("args".into(), json!(args));

    let named = |at: &str| {
        verb.args.contains(&at)
            || verb.hides.contains(&at)
            || verb.sets.iter().any(|(field, _)| *field == at)
            || verb.new_item.is_some_and(|item| item.folder == at || item.name == at)
    };
    let flags: Vec<Value> = fields
        .iter()
        .filter(|field| !named(&field.at))
        .map(|field| field_json(entry, &flag_name(&field.at), field, field.required, words))
        .collect();
    out.insert("flags".into(), json!(flags));
    Value::Object(out)
}

fn field_json(entry: &Entry, name: &str, field: &Field, required: bool, words: &Words) -> Value {
    let mut out = Map::new();
    out.insert("name".into(), json!(name));
    out.insert("field".into(), json!(field.at));
    out.insert("type".into(), json!(field.kind));
    if field.many {
        out.insert("many".into(), json!(true));
    }
    if required {
        out.insert("required".into(), json!(true));
    }
    if let Some(values) = &field.values {
        out.insert("values".into(), json!(values));
    }
    if let Some(holds) = holds(&entry.tool, field) {
        out.insert("holds".into(), json!(holds));
    }
    if let Some(help) = &field.help {
        out.insert("help".into(), json!(words.in_text(help)));
    }
    Value::Object(out)
}

/// `path`, `item` (a path whose own last name is what the tool acts on), or `scope` where the path door reads
/// the field as one, so `cmdr` completes the same ones.
pub(super) fn holds(tool: &str, field: &Field) -> Option<&'static str> {
    let list = if field.many { "/*" } else { "" };
    let pointer = format!("/{}{list}", field.at.replace("/0/", "/*/"));
    agent_path::fields(tool)
        .iter()
        .find(|declared| declared.pointer == pointer)
        .map(|declared| match declared {
            scope if scope.is_scope() => "scope",
            item if item.is_an_item() => "item",
            _ => "path",
        })
}

/// Tool names, each with the verb that runs it.
struct Words(Vec<(String, &'static str)>);

impl Words {
    fn of(table: &[Entry]) -> Self {
        let verb = |entry: &Entry| match entry.cli {
            Cli::Verbs(verbs) => verbs.first().map(|verb| verb.name),
            Cli::Reserved(word) => Some(word),
            Cli::Not(_) => None,
        };
        // A one-word name (`search`, `queue`) reads the same in a sentence that doesn't mean the tool.
        let named = table.iter().filter(|entry| entry.tool.contains('_'));
        Self(
            named
                .filter_map(|entry| Some((entry.tool.clone(), verb(entry)?)))
                .collect(),
        )
    }

    /// `text` with `cmdr <verb>` for each tool it names.
    fn in_text(&self, text: &str) -> String {
        let part_of_a_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
        let mut out = String::new();
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find(|c| !part_of_a_name(c)).unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            match self.0.iter().find(|(tool, _)| tool == word) {
                Some((_, verb)) => out.extend(["cmdr ", verb]),
                None => out.push_str(word),
            }
            let gap = after.find(part_of_a_name).unwrap_or(after.len());
            out.push_str(&after[..gap]);
            rest = &after[gap..];
        }
        out
    }
}
