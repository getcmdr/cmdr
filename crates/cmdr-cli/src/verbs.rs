//! `verbs.json`, embedded: every `cmdr <verb>` with what it takes, and the exit code of each refusal.
//! `cmdr-tools`' tests write the file from the tool table (`crates/cmdr-tools/src/cli.rs`), so the
//! command line reads the same with Cmdr closed.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

const FILE: &str = include_str!("verbs.json");

/// The file. A key this doesn't know fails the tests, so nothing the table says is dropped in silence.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Verbs {
    #[serde(rename = "about")]
    _about: String,
    /// Words that have no verb yet. Until they do, they're paths like any other word.
    #[serde(rename = "reserved")]
    _reserved: Vec<String>,
    /// The exit code of each refusal token that has one of its own.
    pub(crate) exit_codes: BTreeMap<String, u8>,
    /// What a sentence says to a person in place of a name only MCP has (`said`).
    pub(crate) words: BTreeMap<String, String>,
    pub(crate) verbs: Vec<Verb>,
}

/// One `cmdr <name>`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Verb {
    pub(crate) name: String,
    /// The MCP tool it runs.
    pub(crate) tool: String,
    pub(crate) does: Does,
    /// What it names leaves its place, so a folder named by its dots is refused.
    #[serde(default)]
    pub(crate) takes_away: bool,
    /// What it does, in a sentence.
    pub(crate) brief: String,
    #[serde(rename = "needs")]
    _needs: Option<String>,
    /// Which jobs it waits for. `None`: it's done when Cmdr answers.
    pub(crate) waits: Option<Waits>,
    /// Fields it fixes: `pause` is `queue` with `action: "pause"`.
    #[serde(default)]
    pub(crate) sets: BTreeMap<String, Value>,
    /// What it takes by position, in order. At most one of them is a list.
    pub(crate) args: Vec<Field>,
    pub(crate) flags: Vec<Field>,
    /// The list in its answer that plain output shows as a table.
    pub(crate) rows: Option<Rows>,
}

/// A list in an answer, and its columns.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Rows {
    pub(crate) at: String,
    pub(crate) columns: Vec<Column>,
}

/// A column: the first of the places in `at` that a row has something at.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Column {
    pub(crate) title: String,
    pub(crate) at: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Does {
    Reads,
    Changes,
}

/// Which jobs a verb waits for until they're over.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Waits {
    /// The one it starts, unless `--no-wait` says not to. Ctrl-C cancels it.
    ForItsOwn,
    /// The ones it cancels.
    ForWhatItStops,
    /// The one it's asked about, with `--wait`.
    IfAsked,
}

/// An argument or a flag, and the tool's field it fills.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Field {
    pub(crate) name: String,
    /// Where it sits in the params: `paths`, `find/query`, `renames/0/path`.
    pub(crate) field: String,
    /// The field its last part fills, for the path of something to create.
    pub(crate) last_part_field: Option<String>,
    #[serde(rename = "type")]
    pub(crate) kind: Kind,
    #[serde(default)]
    pub(crate) many: bool,
    #[serde(default)]
    pub(crate) required: bool,
    /// Left out, it's the shell's folder.
    #[serde(default)]
    pub(crate) or_here: bool,
    /// The only values it takes.
    pub(crate) values: Option<Vec<String>>,
    pub(crate) holds: Option<Holds>,
    pub(crate) help: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    String,
    Integer,
    Number,
    Boolean,
}

/// What a field's text names, when `cmdr` completes it with the shell's folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Holds {
    Path,
    /// A path whose own last name is what the tool acts on, a link included.
    Item,
    /// `search`'s comma-separated folders, with `!` before what to leave out.
    Scope,
}

impl Verbs {
    pub(crate) fn read() -> serde_json::Result<Self> {
        serde_json::from_str(FILE)
    }

    pub(crate) fn find(&self, name: &str) -> Option<&Verb> {
        self.verbs.iter().find(|verb| verb.name == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Everything the file says is something the parser knows how to do.
    #[test]
    fn the_embedded_file_reads_whole() {
        let verbs = Verbs::read().expect("the embedded file reads");
        assert!(verbs.find("copy").is_some_and(|copy| copy.does == Does::Changes));
        assert!(verbs.find("list").is_some_and(|list| list.does == Does::Reads));
        let take_away: Vec<&str> = (verbs.verbs.iter().filter(|verb| verb.takes_away))
            .map(|verb| verb.name.as_str())
            .collect();
        assert_eq!(take_away, ["rename", "move", "trash"]);
        for verb in &verbs.verbs {
            let lists = verb.args.iter().filter(|arg| arg.many).count();
            assert!(
                !verb.takes_away || verb.args.iter().any(|arg| arg.holds == Some(Holds::Item)),
                "`{}` takes something away and names no item",
                verb.name
            );
            assert!(lists <= 1, "`{}` takes two lists by position", verb.name);
            assert!(
                verb.args.iter().skip_while(|arg| arg.required).all(|arg| !arg.required),
                "`{}` takes something required after something that isn't",
                verb.name
            );
        }
    }

    /// The help is the script's, and somebody who can't find a verb there has no other list.
    #[test]
    fn the_scripts_help_lists_every_verb() {
        let verbs = Verbs::read().expect("the embedded file reads");
        // Read here, not embedded: a lane that only looks at this crate's shape needn't watch the script.
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../apps/desktop/src-tauri/resources/bin/cmdr"
        );
        let script = std::fs::read_to_string(script)
            .expect("the script")
            .replace("\r\n", "\n");

        let help = script.split_once("cat <<'VERBS'").expect("the list of verbs").1;
        let help = help.split_once("\nVERBS\n").expect("its end").0;
        let words: Vec<&str> = help.split([' ', ',', '.', '\n']).collect();
        for verb in &verbs.verbs {
            assert!(
                words.contains(&verb.name.as_str()),
                "`cmdr --help` doesn't list `{}`",
                verb.name
            );
        }
    }
}
