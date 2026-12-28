//! What a config file becomes, from its bytes alone: no disk here.
//!
//! An edit is a list of splices into the original text, never a value printed back, so what isn't
//! spliced can't change. Then the new text is read again, and unless the two say the same but for
//! Cmdr's entry, nothing is written ([`Problem::CantEditShape`]).

mod json;
mod members;
mod toml;

use std::fmt;
use std::ops::Range;

use serde_json::{Map, Value};

use self::members::Splice;
use crate::Problem;
use crate::apps::Format;
use crate::command::ENTRY_NAME;

/// The fields of Cmdr's entry for one app, in the order they're written.
pub(crate) type Entry = Vec<(&'static str, Value)>;

/// A `cmdr` entry that isn't the one Cmdr writes, exactly as it stands in the file. It answers
/// what's there, and handed back it's the yes to replace or remove it: a yes to THIS text, so an
/// entry that changed since is asked about again.
///
/// ❗ [`text`](Self::text) can hold a token. `Debug` leaves it out.
#[derive(Clone, PartialEq, Eq)]
pub struct SeenEntry(String);

impl SeenEntry {
    /// The entry's own text in the file, key included, for the person to look at.
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SeenEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SeenEntry(..)")
    }
}

/// What to do about a file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Plan {
    /// It already says what it should.
    Nothing,
    /// There's another `cmdr` entry, and no yes for it.
    Ask(SeenEntry),
    /// Write these bytes.
    Write(Vec<u8>),
}

/// Where the entry stands in a file.
struct Place {
    seen: SeenEntry,
    /// Whether a person's comment sits inside it, which a removal would take along.
    has_comment: bool,
}

impl Place {
    fn new(text: &str, parts: &[Range<usize>], comments: &[Range<usize>]) -> Self {
        let holds = |comment: &Range<usize>| parts.iter().any(|part| part.contains(&comment.start));
        Self {
            seen: SeenEntry(parts.iter().map(|part| &text[part.clone()]).collect()),
            has_comment: comments.iter().any(holds),
        }
    }
}

/// A parsed file that can say where to splice.
trait Config {
    /// Where the entry is, `None` when there's none.
    fn place(&self) -> Result<Option<Place>, Problem>;
    /// Adds the entry to a file that has none.
    fn insert(&self, entry: &Entry) -> Result<Vec<Splice>, Problem>;
    /// Puts the entry where the present one is.
    fn replace(&self, entry: &Entry) -> Result<Vec<Splice>, Problem>;
    /// Takes the present entry out.
    fn remove(&self) -> Result<Vec<Splice>, Problem>;
}

/// The bytes of a file that isn't there yet.
pub(crate) fn new_file(format: Format, entry: &Entry) -> Result<Vec<u8>, Problem> {
    match connect(format, b"", entry, None)? {
        Plan::Write(bytes) => Ok(bytes),
        Plan::Nothing | Plan::Ask(_) => Err(Problem::CantEditShape),
    }
}

/// What makes `bytes` hold `entry`. `replace` is the yes to replace another one.
pub(crate) fn connect(
    format: Format,
    bytes: &[u8],
    entry: &Entry,
    replace: Option<&SeenEntry>,
) -> Result<Plan, Problem> {
    let (bom, text) = decode(bytes)?;
    // An empty file is no config to an app, and nothing in it can be lost.
    let started;
    let text = if format != Format::Toml && text.trim().is_empty() {
        started = format!("{text}{{}}{}", members::eol_of(text));
        &started
    } else {
        text
    };
    let before = value_of(format, text)?;
    let config = open(format, text, &before)?;
    let ours = value_of_entry(entry);
    let splices = match config.place()? {
        None => config.insert(entry)?,
        Some(_) if entry_in(format, &before) == Some(&ours) => return Ok(Plan::Nothing),
        Some(place) if replace == Some(&place.seen) => config.replace(entry)?,
        Some(place) => return Ok(Plan::Ask(place.seen)),
    };
    finish(format, bom, text, &splices, before, Some(ours))
}

/// What takes the `cmdr` entry out of `bytes`. `remove` is the yes to remove one that isn't
/// `entry`, or that a person commented.
pub(crate) fn disconnect(
    format: Format,
    bytes: &[u8],
    entry: &Entry,
    remove: Option<&SeenEntry>,
) -> Result<Plan, Problem> {
    let (bom, text) = decode(bytes)?;
    if text.trim().is_empty() {
        return Ok(Plan::Nothing);
    }
    let before = value_of(format, text)?;
    let config = open(format, text, &before)?;
    let Some(place) = config.place()? else {
        return Ok(Plan::Nothing);
    };
    let ours = entry_in(format, &before) == Some(&value_of_entry(entry)) && !place.has_comment;
    if !ours && remove != Some(&place.seen) {
        return Ok(Plan::Ask(place.seen));
    }
    finish(format, bom, text, &config.remove()?, before, None)
}

/// The byte order mark, if there's one, and the text behind it.
fn decode(bytes: &[u8]) -> Result<(&'static str, &str), Problem> {
    const BOM: &str = "\u{feff}";
    let text = std::str::from_utf8(bytes).map_err(|_| Problem::NotUtf8)?;
    Ok(text.strip_prefix(BOM).map_or(("", text), |rest| (BOM, rest)))
}

/// Reads `text`, which says `value`.
fn open<'a>(format: Format, text: &'a str, value: &Value) -> Result<Box<dyn Config + 'a>, Problem> {
    if value
        .get(servers_key(format))
        .is_some_and(|servers| !servers.is_object())
    {
        return Err(Problem::NotATable);
    }
    Ok(match format {
        Format::PlainJson | Format::JsonWithComments => Box::new(json::Json::read(text)?),
        Format::Toml => Box::new(toml::Toml::read(text)?),
    })
}

/// What `text` says, in one shape for both formats.
fn value_of(format: Format, text: &str) -> Result<Value, Problem> {
    match format {
        Format::Toml => toml::value_of(text),
        Format::PlainJson | Format::JsonWithComments => {
            let (value, beyond_plain) = json::value_of(text)?;
            if beyond_plain && format == Format::PlainJson {
                return Err(Problem::NotPlainJson);
            }
            Ok(value)
        }
    }
}

fn servers_key(format: Format) -> &'static str {
    match format {
        Format::PlainJson | Format::JsonWithComments => json::SERVERS,
        Format::Toml => toml::SERVERS,
    }
}

fn value_of_entry(entry: &Entry) -> Value {
    entry
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

fn entry_in(format: Format, file: &Value) -> Option<&Value> {
    file.get(servers_key(format))?.get(ENTRY_NAME)
}

/// Splices, then reads the result back: it must say what `before` says, with the entry as `ours`.
fn finish(
    format: Format,
    bom: &str,
    text: &str,
    splices: &[Splice],
    before: Value,
    ours: Option<Value>,
) -> Result<Plan, Problem> {
    let new = members::apply(text, splices);
    let after = value_of(format, &new).map_err(|_| Problem::CantEditShape)?;
    let with_ours = with_entry(format, before, ours).ok_or(Problem::NotATable)?;
    let after = with_entry(format, after.clone(), entry_in(format, &after).cloned());
    if after != Some(with_ours) {
        return Err(Problem::CantEditShape);
    }
    Ok(Plan::Write(format!("{bom}{new}").into_bytes()))
}

/// `file` with its `cmdr` entry set to `entry` or taken out, and no empty list of servers: in TOML
/// the list is only there while a server is.
fn with_entry(format: Format, mut file: Value, entry: Option<Value>) -> Option<Value> {
    let root = file.as_object_mut()?;
    let servers = root
        .entry(servers_key(format))
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()?;
    match entry {
        Some(entry) => servers.insert(ENTRY_NAME.to_owned(), entry),
        None => servers.remove(ENTRY_NAME),
    };
    if servers.is_empty() {
        root.remove(servers_key(format));
    }
    Some(file)
}

#[cfg(test)]
mod json_tests;
#[cfg(test)]
mod toml_tests;
