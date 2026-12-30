//! The table's `cli` column: which `cmdr <verb>` runs a tool, or why none does
//! (`docs/specs/cli-output-contract.md`, #1995).
//!
//! The column names a verb and what it takes by position. Everything else comes from the tool's schema:
//! [`verbs_file`] writes both to `crates/cmdr-cli/src/verbs.json`, and [`rules`] holds what a table must
//! keep to. Test builds alone read the column, since `cmdr` ships the written file.

mod rules;
mod verbs;
mod verbs_file;

pub(crate) use verbs::*;

#[cfg(test)]
mod tests;

/// What a tool is on the command line. Every table entry says it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Cli {
    /// One verb for each thing a script would do with the tool.
    Verbs(&'static [Verb]),
    /// The verb it gets once it can keep to a grant's folders ([`Reach::Unscoped`](crate::Reach) today), so
    /// nothing else takes the word.
    Reserved(&'static str),
    /// No verb. The string is the one-line reason.
    Not(&'static str),
}

/// One `cmdr <name>`. Whatever it doesn't mention becomes a flag, so a field added to a schema gets its
/// flag with no edit here.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Verb {
    name: &'static str,
    args: &'static [&'static str],
    new_item: Option<NewItem>,
    sets: &'static [(&'static str, &'static str)],
    hides: &'static [&'static str],
    here: Option<&'static str>,
    takes_away: bool,
    brief: Option<&'static str>,
    help: &'static [(&'static str, &'static str)],
    rows: Option<Rows>,
    waits: Option<Waits>,
}

/// Which jobs a verb waits for until they're over, and so which of `cmdr`'s flags for that it has. A read or
/// a change that's done when it answers waits for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waits {
    /// The one it starts: `--no-wait` leaves it going, and Ctrl-C cancels it.
    ForItsOwn,
    /// The ones it cancels.
    ForWhatItStops,
    /// The one it's asked about, with `--wait`.
    IfAsked,
}

impl Waits {
    /// Its word in `verbs.json`.
    fn token(self) -> &'static str {
        match self {
            Self::ForItsOwn => "forItsOwn",
            Self::ForWhatItStops => "forWhatItStops",
            Self::IfAsked => "ifAsked",
        }
    }
}

/// The list in an answer that plain output shows as a table.
#[derive(Debug, Clone, Copy)]
struct Rows {
    at: &'static str,
    columns: &'static [Column],
}

/// A column's title, and where a row has its value: the first of these that's there.
type Column = (&'static str, &'static [&'static str]);

/// Two fields one path fills: the folder it names, and its last part.
#[derive(Debug, Clone, Copy)]
struct NewItem {
    folder: &'static str,
    name: &'static str,
}

impl Verb {
    /// `args` are the schema fields taken by position, in order: `paths`, or a place inside a list's first
    /// row (`renames/0/path`). A list takes every word the others leave.
    pub(crate) const fn new(name: &'static str, args: &'static [&'static str]) -> Self {
        Self {
            name,
            args,
            new_item: None,
            sets: &[],
            hides: &[],
            here: None,
            takes_away: false,
            brief: None,
            help: &[],
            rows: None,
            waits: None,
        }
    }

    /// Reads the shell's own folder when `field`, a path, isn't given. ❌ Never on a verb that changes
    /// something: a forgotten word would change the wrong place.
    pub(crate) const fn or_here(mut self, field: &'static str) -> Self {
        self.here = Some(field);
        self
    }

    /// What it names is gone from its place afterwards. So `cmdr` refuses a folder named by its dots, as `rm`
    /// and `mv` do: `.*` finds `..` in `sh`.
    pub(crate) const fn taking_away(mut self) -> Self {
        self.takes_away = true;
        self
    }

    /// Takes the path of something to create, for a tool that asks for its `folder` and `name` apart.
    pub(crate) const fn creating(mut self, folder: &'static str, name: &'static str) -> Self {
        self.new_item = Some(NewItem { folder, name });
        self
    }

    /// Fixes `field` to `value`, one of the schema's own.
    pub(crate) const fn setting(mut self, fields: &'static [(&'static str, &'static str)]) -> Self {
        self.sets = fields;
        self
    }

    /// Words of its own for the first line of its help, where the tool's brief is about more than this verb.
    pub(crate) const fn saying(mut self, brief: &'static str) -> Self {
        self.brief = Some(brief);
        self
    }

    /// Words of its own for the help of these fields, where the schema's are for a model.
    pub(crate) const fn explaining(mut self, fields: &'static [(&'static str, &'static str)]) -> Self {
        self.help = fields;
        self
    }

    /// Waits for a job until it's over.
    pub(crate) const fn waiting(mut self, waits: Waits) -> Self {
        self.waits = Some(waits);
        self
    }

    /// Shows the answer's list at `at` as a table in plain output.
    pub(crate) const fn showing(mut self, at: &'static str, columns: &'static [Column]) -> Self {
        self.rows = Some(Rows { at, columns });
        self
    }

    /// Leaves out fields that mean nothing to this verb, or that `cmdr` fills in.
    pub(crate) const fn hiding(mut self, fields: &'static [&'static str]) -> Self {
        self.hides = fields;
        self
    }
}

/// One table entry, as much of it as the command line comes from.
#[derive(Clone)]
struct Entry {
    tool: String,
    brief: &'static str,
    schema: serde_json::Value,
    cli: Cli,
    /// Changes nothing, anywhere.
    reads: bool,
    /// Why no agent with a grant can run it, if none can.
    closed: Option<&'static str>,
    /// Can't keep to a grant's folders yet.
    unscoped: bool,
    needs: Option<crate::Needs>,
}

/// The whole table.
fn table() -> Vec<Entry> {
    use crate::{Access, Load, Reach, ToolId, table};

    ToolId::KNOWN
        .iter()
        .map(|id| {
            let tool = id.as_wire_name();
            let access = table::tool_access(tool).expect("a table entry");
            let load = table::tool_load(tool).expect("a table entry");
            Entry {
                tool: tool.to_string(),
                brief: id.brief().expect("a table entry"),
                schema: table::tool_schema(tool).expect("a table entry"),
                cli: table::tool_cli(tool).expect("a table entry"),
                reads: access.hints().read_only_hint == Some(true),
                closed: match (access, load) {
                    (Access::DevOnly(_), _) => Some("it's for direct mode"),
                    (Access::AskCmdrOnly(_), _) | (_, Load::Meta(_)) => Some("it's Ask Cmdr's alone"),
                    (Access::Memory, _) => Some("it's Ask Cmdr's notes"),
                    _ => None,
                },
                unscoped: matches!(table::tool_reach(tool), Some(Reach::Unscoped(_))),
                needs: table::tool_needs(tool),
            }
        })
        .collect()
}
