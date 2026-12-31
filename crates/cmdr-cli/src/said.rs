//! Cmdr's sentences for someone at a shell. They're written for MCP, so they name tools (`list_dir`) and
//! fields (`onConflict`), which nobody typed. This says the verb and the flag instead, whatever way the
//! words come. ❗ Wording alone: nothing here decides an exit code.

use serde_json::Value;

use crate::verbs::{Field, Verb, Verbs};

/// `sentence` with this verb for its own tool, another verb for another tool's, and each field of the verb
/// as it's typed: `--on-conflict`, `<paths>`. ❗ `names` are somebody's (files, folders, volumes): where the
/// sentence has one of them, it stays to the letter.
pub(crate) fn said(verbs: &Verbs, verb: &Verb, sentence: &str, names: &[&str]) -> String {
    let mut out = String::new();
    let mut rest = sentence;
    while let Some(first) = rest.chars().next() {
        let starts_a_word = !out.ends_with(joins_a_word);
        let name = starts_a_word.then(|| name_at(names, rest)).flatten();
        let swap = (starts_a_word && name.is_none())
            .then(|| swap_at(verbs, verb, rest))
            .flatten();
        let taken = match &swap {
            _ if let Some(length) = name => {
                out.push_str(&rest[..length]);
                length
            }
            Some((from, to)) => {
                out.push_str(to);
                *from
            }
            None => {
                out.push(first);
                first.len_utf8()
            }
        };
        rest = &rest[taken..];
    }
    out
}

/// Every text in `value`, for [`said`] to leave alone.
pub(crate) fn names_in<'v>(value: &'v Value, names: &mut Vec<&'v str>) {
    match value {
        Value::String(name) => names.push(name),
        Value::Array(list) => list.iter().for_each(|value| names_in(value, names)),
        Value::Object(object) => object.values().for_each(|value| names_in(value, names)),
        _ => {}
    }
}

/// How much of `rest` is one of `names`, the longest that fits, in the quotes Cmdr puts around one or without.
fn name_at(names: &[&str], rest: &str) -> Option<usize> {
    let quoted = rest.strip_prefix('\'');
    let is_here = |name: &&&str| {
        let in_quotes =
            quoted.is_some_and(|rest| rest.strip_prefix(**name).is_some_and(|after| after.starts_with('\'')));
        in_quotes || rest.strip_prefix(**name).is_some_and(ends_a_word)
    };
    let longest = names
        .iter()
        .filter(|name| !name.is_empty())
        .filter(is_here)
        .map(|name| name.len())
        .max()?;
    Some(longest + if quoted.is_some() { 2 } else { 0 })
}

/// How much of `rest` a person's word replaces, and that word.
fn swap_at(verbs: &Verbs, verb: &Verb, rest: &str) -> Option<(usize, String)> {
    let starts_with = |name: &str| rest.strip_prefix(name).is_some_and(ends_a_word);
    // The longest first, so `queue cancel` comes before a shorter name it starts with.
    if let Some((name, word)) = verbs.words.iter().rev().find(|(name, _)| starts_with(name)) {
        // A name that's a plain word too (`copy`) comes in backticks, and only then means the tool.
        let bare = name.trim_matches('`');
        let own = format!("cmdr {}", verb.name);
        let word = match bare == verb.tool {
            true if bare == name => own,
            true => format!("`{own}`"),
            false => word.clone(),
        };
        return Some((name.len(), word));
    }
    let typed = verb
        .args
        .iter()
        .map(|field| (field, format!("<{}>", field.name)))
        .chain(verb.flags.iter().map(|field| (field, format!("--{}", field.name))));
    for (field, typed) in typed {
        for name in names_of(field) {
            // Cmdr puts a field's name in quotes. Out of them, only one with a hump can't be a plain word.
            let quoted = format!("'{name}'");
            if starts_with(&quoted) {
                return Some((quoted.len(), format!("`{typed}`")));
            }
            if name.contains(|c: char| c.is_ascii_uppercase()) && starts_with(name) {
                return Some((name.len(), typed));
            }
        }
    }
    None
}

/// What Cmdr calls `field`: `renames/0/path` is `path` there.
fn names_of(field: &Field) -> impl Iterator<Item = &str> {
    let last = |at: &'_ str| at.rsplit('/').next().map(str::len).unwrap_or_default();
    let of = |at| {
        let at: &str = at;
        &at[at.len() - last(at)..]
    };
    std::iter::once(of(&field.field)).chain(field.last_part_field.as_deref())
}

/// Whether a name goes on after `c`, a path's included: `/notes/list_dir` is somebody's file.
fn joins_a_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '/' | '\\' | '-' | '.')
}

/// Whether what comes before `after` ends there. A period can end the sentence.
fn ends_a_word(after: &str) -> bool {
    let mut after = after.chars();
    match after.next() {
        Some('.') => !after.next().is_some_and(char::is_alphanumeric),
        Some(c) => !joins_a_word(c),
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[track_caller]
    fn assert_said(verb: &str, sentence: &str, expected: &str) {
        let verbs = Verbs::read().expect("the embedded file reads");
        let verb = verbs.find(verb).expect("a verb");
        assert_eq!(said(&verbs, verb, sentence, &[]), expected);
    }

    #[test]
    fn a_tool_is_the_verb_that_was_typed_or_the_one_that_runs_it() {
        assert_said("trash", "`trash` can't run.", "`cmdr trash` can't run.");
        // Two verbs run it, and only one was typed.
        assert_said("untag", "`tag` needs paths.", "`cmdr untag` needs paths.");
        assert_said(
            "extract",
            "To copy plain files, use `copy`.",
            "To copy plain files, use `cmdr copy`.",
        );
        assert_said(
            "job",
            "queue cancel stops it. See cmdr://state operations.",
            "cmdr cancel stops it. See cmdr jobs.",
        );
        assert_said("copy", "`about_item` has more.", "`Cmdr's window` has more.");
    }

    #[test]
    fn a_field_is_said_as_it_is_typed() {
        assert_said(
            "list",
            "'sortBy' takes one of 'name' or 'size'; got \"color\".",
            "`--sort-by` takes one of 'name' or 'size'; got \"color\".",
        );
        assert_said(
            "size",
            "'paths' takes 1 to 200 paths.",
            "`<paths>` takes 1 to 200 paths.",
        );
        assert_said("mkdir", "'name' is empty.", "`<path>` is empty.");
        assert_said(
            "copy",
            "Send volumeId, or the path alone.",
            "Send --volume-id, or the path alone.",
        );
    }

    #[test]
    fn a_name_of_somebodys_file_stays_as_it_is() {
        for sentence in [
            "/notes/list_dir isn't a folder.",
            "/list_dir/a.txt is gone.",
            "list_dir.txt is gone.",
            "A copy or a move, and what the tag says.",
            "my-list_dir is gone.",
            "/a/volumeId is gone.",
        ] {
            assert_said("copy", sentence, sentence);
        }
    }

    /// Whatever Cmdr names, nobody reads the name of an MCP tool.
    #[test]
    fn no_tools_name_is_left_in_a_sentence() {
        let verbs = Verbs::read().expect("the embedded file reads");
        for verb in &verbs.verbs {
            for name in verbs.words.keys().chain([&verb.tool]).filter(|name| name.contains('_')) {
                let out = said(&verbs, verb, &format!("Call {name}, or `{name}`."), &[]);
                assert!(!out.contains(name.as_str()), "`{}`: {out}", verb.name);
            }
        }
    }
}
