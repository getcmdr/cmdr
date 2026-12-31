//! What a person sees of an answer without `--json`: the same JSON, as a table where the verb has rows and
//! as `field: value` otherwise. Not a format to parse; `docs/specs/cli-output-contract.md` says so.
//!
//! ❗ Names come from disks, servers, and phones, so any text may be in one. Each value stays on its own
//! line and says nothing to the terminal: everything printed here passes [`shown`].

use std::borrow::Cow;
use std::ffi::OsStr;

use serde_json::{Map, Value};

use crate::sizes::Units;
use crate::verbs::{Column, Rows};

/// Between two columns.
const GAP: &str = "  ";

/// What stands for a value that isn't there.
const NOTHING: &str = "-";

/// `answer` for a person, with no newline at its end. Empty when there's a table with no rows in it.
pub(crate) fn rendered(rows: Option<&Rows>, answer: &Value, units: Units) -> String {
    match rows.and_then(|rows| Some((rows, answer.get(&rows.at)?.as_array()?))) {
        Some((rows, list)) => table(&rows.columns, list, units),
        None => {
            let mut lines = Vec::new();
            fields("", answer, units, &mut lines);
            lines.join("\n")
        }
    }
}

/// Text for a terminal: no character in it can end the line, move the cursor, recolor anything, or turn the
/// text around, as a name with a right-to-left mark would (`exe.fdp` read as `pdf.exe`).
pub(crate) fn shown(text: impl AsRef<OsStr>) -> String {
    let mut out = String::new();
    for c in text.as_ref().to_string_lossy().chars() {
        match c.is_control() || steers_the_text(c) {
            true => out.extend(c.escape_default()),
            false => out.push(c),
        }
    }
    out
}

/// `value` as one line of JSON that says nothing to a terminal either. JSON writes the oldest control
/// characters as escapes itself, and the others mean the same to a reader that way.
pub(crate) fn json_line(value: &Value) -> String {
    let mut out = String::new();
    for c in value.to_string().chars() {
        match c.is_control() || steers_the_text(c) {
            true => out.push_str(&format!("\\u{:04x}", u32::from(c))),
            false => out.push(c),
        }
    }
    out
}

/// Line separators and direction marks, which aren't control characters to `char`.
fn steers_the_text(c: char) -> bool {
    matches!(
        c,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// `1234567` as `1,234,567`.
pub(crate) fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn table(columns: &[Column], list: &[Value], units: Units) -> String {
    if list.is_empty() {
        return String::new();
    }
    let titles = columns.iter().map(|column| column.title.clone()).collect();
    let mut lines: Vec<Vec<String>> = vec![titles];
    for row in list {
        lines.push(columns.iter().map(|column| cell(column, row, units)).collect());
    }
    let width = |at: usize| (lines.iter().map(|line| line[at].chars().count()).max()).unwrap_or_default();
    let widths: Vec<usize> = (0..columns.len()).map(width).collect();
    let lines: Vec<String> = lines
        .iter()
        .map(|line| {
            let cells: Vec<String> = (line.iter().zip(&widths))
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            cells.join(GAP).trim_end().to_string()
        })
        .collect();
    lines.join("\n")
}

/// What `row` has for `column`: a list's values with commas between them.
fn cell(column: &Column, row: &Value, units: Units) -> String {
    let value = (column.at.iter())
        .find_map(|at| {
            let (above, name) = at.rsplit_once('/').unwrap_or(("", at));
            let holder = match above.is_empty() {
                true => row,
                false => row.pointer(&format!("/{above}"))?,
            };
            let object = holder.as_object()?;
            let value = match spoken_for(object, name, units) {
                SpokenFor::Says(said) => said,
                SpokenFor::SaysAs(..) | SpokenFor::Itself(_) | SpokenFor::ByAnother => Cow::Borrowed(object.get(name)?),
            };
            (!value.is_null()).then(|| one_value(&value))
        })
        .unwrap_or_else(|| NOTHING.to_string());
    // As `ls -p` does. ❗ Not a link that leads to one: a slash after it would name what it leads to.
    let is = |key: &str| row.get(key) == Some(&Value::Bool(true));
    let is_a_folders_name = column.at.iter().any(|at| at == "name") && is("isDirectory") && !is("isSymlink");
    if is_a_folders_name { value + "/" } else { value }
}

/// A value that stands on one line. An object inside a cell stays JSON.
fn one_value(value: &Value) -> String {
    match value {
        Value::Null => NOTHING.to_string(),
        Value::String(text) => shown(text),
        Value::Array(values) if values.is_empty() => NOTHING.to_string(),
        Value::Array(values) => values.iter().map(one_value).collect::<Vec<_>>().join(", "),
        other => shown(other.to_string()),
    }
}

/// `value` as `field: value` lines, with where it sits in front: `outcome.leftOut.items.1.path`.
fn fields(at: &str, value: &Value, units: Units, lines: &mut Vec<String>) {
    let below = |name: &str| match at.is_empty() {
        true => shown(name),
        false => format!("{at}.{}", shown(name)),
    };
    match value {
        Value::Object(object) if !object.is_empty() => {
            for (name, value) in object {
                match spoken_for(object, name, units) {
                    SpokenFor::ByAnother => {}
                    SpokenFor::Itself(name) => fields(&below(name), value, units, lines),
                    SpokenFor::SaysAs(name, said) => fields(&below(name), &said, units, lines),
                    SpokenFor::Says(said) => fields(&below(name), &said, units, lines),
                }
            }
        }
        Value::Array(list) if list.iter().any(|item| item.is_object() || item.is_array()) => {
            for (index, item) in list.iter().enumerate() {
                fields(&below(&(index + 1).to_string()), item, units, lines);
            }
        }
        value if at.is_empty() => lines.push(one_value(value)),
        value => lines.push(format!("{at}: {}", one_value(value))),
    }
}

/// How a field gets shown, beside its `…Human` twin.
enum SpokenFor<'v> {
    /// Its twin shows it: `size` for `sizeHuman`, and `sizeHuman` for `sizeBytes`.
    ByAnother,
    /// Under this name.
    Itself(&'v str),
    /// Under another name, a size as the person's window writes it.
    SaysAs(&'v str, Value),
    /// Under its own name, with its twin's words, and a size as the person's window writes it.
    Says(Cow<'v, Value>),
}

fn spoken_for<'v>(object: &'v Map<String, Value>, name: &'v str, units: Units) -> SpokenFor<'v> {
    let bytes_of = |name: &str| object.get(name).and_then(Value::as_u64);
    let in_the_persons_units = |human: &str, bytes: Option<u64>| units.instead_of(human, bytes?);
    if let Some(human) = object.get(&format!("{name}Human")) {
        let size = human
            .as_str()
            .and_then(|human| in_the_persons_units(human, bytes_of(name)));
        return SpokenFor::Says(size.map_or(Cow::Borrowed(human), |size| Cow::Owned(size.into())));
    }
    if let Some(of) = name.strip_suffix("Human") {
        return match object.contains_key(of) {
            true => SpokenFor::ByAnother,
            // `sizeHuman` beside `sizeBytes`.
            false => {
                let human = object.get(name).and_then(Value::as_str);
                let size = human.and_then(|human| in_the_persons_units(human, bytes_of(&format!("{of}Bytes"))));
                match size {
                    Some(size) => return SpokenFor::SaysAs(of, size.into()),
                    None => SpokenFor::Itself(of),
                }
            }
        };
    }
    match name.strip_suffix("Bytes") {
        Some(of) if object.contains_key(&format!("{of}Human")) => SpokenFor::ByAnother,
        _ => SpokenFor::Itself(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verbs::Verbs;
    use serde_json::json;

    fn said(verb: &str, answer: &Value) -> String {
        let verbs = Verbs::read().expect("the embedded file reads");
        rendered(verbs.find(verb).expect("a verb").rows.as_ref(), answer, Units::Si)
    }

    #[test]
    fn a_list_is_a_table_of_its_columns_and_nothing_else() {
        let answer = json!({
            "location": { "volumeId": "root", "path": "/docs" },
            "children": [
                { "name": "old", "isDirectory": true },
                { "name": "link", "isDirectory": true, "isSymlink": true },
                { "name": "b.txt", "size": 1000, "sizeHuman": "1000 B", "modified": 1_700_000_000, "modifiedHuman": "2023-11-14" },
            ],
            "total": 3,
        });
        assert_eq!(
            said("list", &answer),
            "NAME   SIZE     MODIFIED\nold/   -        -\nlink   -        -\nb.txt  1.00 kB  2023-11-14"
        );
        assert_eq!(said("list", &json!({ "children": [] })), "");
    }

    /// A folder with no size says why in the size's place, ❌ never a blank that reads as nothing.
    #[test]
    fn a_column_falls_back_to_what_the_row_says_instead() {
        let answer = json!({ "rows": [
            { "location": { "path": "/a" }, "kind": "file", "size": 3, "sizeHuman": "3 B" },
            { "location": { "path": "/b" }, "kind": "folder", "sizeUnknown": { "why": "notIndexed" } },
            { "location": { "path": "/c" }, "miss": "notFound" },
        ]});
        assert_eq!(
            said("size", &answer),
            "PATH  KIND    SIZE\n/a    file    3 bytes\n/b    folder  notIndexed\n/c    -       notFound"
        );
    }

    #[test]
    fn an_answer_without_rows_is_a_line_for_each_field() {
        let answer = json!({
            "operationId": "op-1",
            "state": "settled",
            "outcome": {
                "ending": "completed",
                "bytesDone": 2048,
                "bytesDoneHuman": "2 KiB",
                "leftOut": { "total": 1, "items": [{ "path": "/x/b.txt" }] },
            },
            "names": ["a", "b"],
            "sizeBytes": 5,
            "sizeHuman": "5 B",
            "ended": null,
        });
        assert_eq!(
            said("job", &answer).lines().collect::<Vec<_>>(),
            [
                "operationId: op-1",
                "state: settled",
                "outcome.ending: completed",
                "outcome.bytesDone: 2.05 kB",
                "outcome.leftOut.total: 1",
                "outcome.leftOut.items.1.path: /x/b.txt",
                "names: a, b",
                "size: 5 bytes",
                "ended: -",
            ]
        );
        // A miss has no rows, so nothing of it is dropped.
        assert_eq!(said("list", &json!({ "miss": "notFound" })), "miss: notFound");
    }

    /// ❗ A name on a disk is anyone's text: it can't add a row, end a job as done, or drive the terminal.
    #[test]
    fn a_name_can_neither_fake_a_line_nor_drive_the_terminal() {
        let evil = "a\nstate: settled\r\u{1b}[2J\u{1b}]0;x\u{7}\u{9b}31m\u{202e}fdp.exe\u{2028}b\u{7f}\t";
        let listed = said("list", &json!({ "children": [{ "name": evil }] }));
        let field = said("job", &json!({ "path": evil, "names": [evil], evil: 1 }));
        assert_eq!(listed.lines().count(), 2, "{listed}");
        assert_eq!(field.lines().count(), 3, "{field}");
        for out in [listed, field] {
            let bad = |c: &char| (c.is_control() && *c != '\n') || steers_the_text(*c);
            assert_eq!(out.chars().find(bad), None, "{out:?}");
            assert!(out.contains(r"a\nstate: settled\r\u{1b}[2J"), "{out}");
        }
    }

    #[test]
    fn json_is_quiet_on_a_terminal_and_reads_back_the_same() {
        let answer = json!({ "name": "a\n\u{1b}[2J\u{9b}31m\u{202e}b\u{7f}é" });
        let line = json_line(&answer);
        assert!(line.chars().all(|c| !c.is_control() && !steers_the_text(c)), "{line:?}");
        assert_eq!(serde_json::from_str::<Value>(&line).expect("JSON"), answer);
    }

    #[test]
    fn letters_and_emoji_stay_as_they_are() {
        for name in ["räksmörgås.txt", "写真", "👩‍👩‍👧.png", "a b", "שלום"] {
            assert_eq!(shown(name), name);
        }
    }
}
