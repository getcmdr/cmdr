//! The JSON half: where `mcpServers` and its members sit, and the splices that change one.
//!
//! `serde_json` decides what's valid. Comments and trailing commas are first turned into spaces, so
//! it reads a file that has them, and every offset stays the original's. The scan for spans then
//! runs over text that's known to be valid, with no recursion.

use std::ops::Range;

use serde_json::Value;

use super::members::{self, Braces, Layout, Member, Splice, eol_of, own_line_indent};
use super::{Config, Entry, Place};
use crate::Problem;
use crate::command::ENTRY_NAME;

pub(super) const SERVERS: &str = "mcpServers";

/// A JSON file read for one edit.
pub(super) struct Json<'a> {
    text: &'a str,
    comments: Vec<Range<usize>>,
    root: Braces,
    /// What's in `mcpServers`, if it's there.
    servers: Option<Braces>,
}

/// `text` as plain JSON of the same length, the comments, and the trailing commas.
fn plain(text: &str) -> (String, Vec<Range<usize>>, Vec<usize>) {
    let bytes = text.as_bytes();
    let mut out = bytes.to_vec();
    let (mut comments, mut trailing) = (Vec::new(), Vec::new());
    // The last byte that means something, and the last comma if it came right after a value.
    let (mut previous, mut comma) = (b'[', None);
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        match bytes[at] {
            b'"' => at = string_end(bytes, at),
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at = text[at..].find(['\r', '\n']).map_or(bytes.len(), |end| at + end);
                comments.push(start..at);
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                // One that never ends stays, and `serde_json` refuses it.
                let Some(end) = text[at + 2..].find("*/") else { break };
                at += 2 + end + 2;
                comments.push(start..at);
            }
            _ => at += 1,
        }
        if comments.last().is_some_and(|comment| comment.start == start) {
            out[start..at].fill(b' ');
            continue;
        }
        let byte = bytes[start];
        if byte.is_ascii_whitespace() {
            continue;
        }
        if let (b'}' | b']', Some(comma)) = (byte, comma) {
            out[comma] = b' ';
            trailing.push(comma);
        }
        comma = (byte == b',' && !matches!(previous, b'{' | b'[' | b',' | b':')).then_some(start);
        previous = byte;
    }
    // Whole comments and single ASCII bytes became spaces, so this is still UTF-8.
    (String::from_utf8(out).unwrap_or_default(), comments, trailing)
}

/// Right after the string that starts at `at`, or the end of a text it never closes in.
fn string_end(bytes: &[u8], at: usize) -> usize {
    let mut end = at + 1;
    while end < bytes.len() {
        match bytes[end] {
            b'"' => return end + 1,
            b'\\' => end += 2,
            _ => end += 1,
        }
    }
    bytes.len()
}

fn next_token(bytes: &[u8], mut at: usize) -> usize {
    while bytes.get(at).is_some_and(u8::is_ascii_whitespace) {
        at += 1;
    }
    at
}

/// Right after the value that starts at `at`.
fn value_end(bytes: &[u8], mut at: usize) -> usize {
    let mut depth = 0usize;
    loop {
        match bytes.get(at) {
            None => return bytes.len(),
            Some(b'"') => at = string_end(bytes, at),
            Some(b'{' | b'[') => {
                depth += 1;
                at += 1;
            }
            Some(b'}' | b']') => {
                depth = depth.saturating_sub(1);
                at += 1;
            }
            Some(_) if depth > 0 => {
                at += 1;
                continue;
            }
            // A number, `true`, `false`, or `null`.
            Some(_) => {
                return at
                    + bytes[at..]
                        .iter()
                        .take_while(|b| b.is_ascii_alphanumeric() || b"+-.".contains(b))
                        .count();
            }
        }
        if depth == 0 {
            return at;
        }
    }
}

/// The object that starts at `at` in valid `plain` JSON.
fn braces_at(plain: &str, trailing_commas: &[usize], at: usize) -> Braces {
    let bytes = plain.as_bytes();
    let open = at + 1;
    let mut members = Vec::new();
    let mut at = next_token(bytes, open);
    while bytes.get(at) == Some(&b'"') {
        let key_end = string_end(bytes, at);
        let value = next_token(bytes, next_token(bytes, key_end) + 1);
        let end = value_end(bytes, value);
        let next = next_token(bytes, end);
        let comma = match bytes.get(next) {
            Some(b',') => Some(next),
            _ => trailing_commas
                .iter()
                .copied()
                .find(|comma| (end..next).contains(comma)),
        };
        members.push(Member {
            // Valid already, so it parses; were it not, no key would match.
            key: serde_json::from_str(&plain[at..key_end]).into_iter().collect(),
            span: at..end,
            value,
            comma,
        });
        at = if bytes.get(next) == Some(&b',') {
            next_token(bytes, next + 1)
        } else {
            next
        };
    }
    Braces {
        open,
        close: at,
        members,
    }
}

/// The one member called `name`; two are a refusal.
fn only<'a>(braces: &'a Braces, name: &str) -> Result<Option<(usize, &'a Member)>, Problem> {
    let mut found = braces
        .members
        .iter()
        .enumerate()
        .filter(|(_, member)| member.key == [name]);
    match (found.next(), found.next()) {
        (_, Some(_)) => Err(Problem::DuplicateKey),
        (first, None) => Ok(first),
    }
}

/// What `text` says, comments and trailing commas read past, and whether it had any.
pub(super) fn value_of(text: &str) -> Result<(Value, bool), Problem> {
    let (plain, comments, trailing_commas) = plain(text);
    let value = serde_json::from_str(&plain).map_err(|_| Problem::NotParsed)?;
    Ok((value, !comments.is_empty() || !trailing_commas.is_empty()))
}

impl<'a> Json<'a> {
    /// Reads `text`, which [`value_of`] took.
    pub(super) fn read(text: &'a str) -> Result<Self, Problem> {
        let (plain, comments, trailing_commas) = plain(text);
        let start = next_token(plain.as_bytes(), 0);
        if plain.as_bytes().get(start) != Some(&b'{') {
            return Err(Problem::NotATable);
        }
        let root = braces_at(&plain, &trailing_commas, start);
        let servers = match only(&root, SERVERS)? {
            None => None,
            Some((_, member)) if plain.as_bytes()[member.value] == b'{' => {
                Some(braces_at(&plain, &trailing_commas, member.value))
            }
            Some(_) => return Err(Problem::NotATable),
        };
        Ok(Self {
            text,
            comments,
            root,
            servers,
        })
    }

    /// Whether the file's own members sit on lines of their own, or it's empty.
    fn is_open(&self) -> bool {
        self.root
            .members
            .first()
            .is_none_or(|first| own_line_indent(self.text, first).is_some())
    }

    fn layout(&self) -> Layout<'_> {
        let unit = self
            .root
            .members
            .first()
            .and_then(|first| own_line_indent(self.text, first));
        Layout {
            text: self.text,
            comments: &self.comments,
            eol: eol_of(self.text),
            unit: unit.filter(|unit| !unit.is_empty()).unwrap_or("  "),
            opens_up: self.is_open(),
        }
    }

    /// What stands between the braces of `mcpServers`.
    #[cfg(test)]
    pub(super) fn servers_text(&self) -> &str {
        self.servers
            .as_ref()
            .map_or("", |braces| &self.text[braces.open..braces.close])
    }

    /// Every comment, as it's written.
    #[cfg(test)]
    pub(super) fn comment_texts(&self) -> Vec<&str> {
        self.comments
            .iter()
            .map(|comment| &self.text[comment.clone()])
            .collect()
    }

    fn entry(&self) -> Result<(&Braces, usize, &Member), Problem> {
        let servers = self.servers.as_ref().ok_or(Problem::CantEditShape)?;
        let (index, member) = only(servers, ENTRY_NAME)?.ok_or(Problem::CantEditShape)?;
        Ok((servers, index, member))
    }
}

impl Config for Json<'_> {
    fn place(&self) -> Result<Option<Place>, Problem> {
        let Some(servers) = &self.servers else { return Ok(None) };
        Ok(only(servers, ENTRY_NAME)?
            .map(|(_, member)| Place::new(self.text, std::slice::from_ref(&member.span), &self.comments)))
    }

    fn insert(&self, entry: &Entry) -> Result<Vec<Splice>, Problem> {
        let layout = self.layout();
        let member = |indent: Option<&str>| format!("\"{ENTRY_NAME}\": {}", written(entry, layout, indent));
        Ok(match &self.servers {
            Some(servers) => members::insert(layout, servers, member),
            None => members::insert(layout, &self.root, |indent| {
                let Some(outer) = indent else {
                    return format!("\"{SERVERS}\": {{{}}}", member(None));
                };
                let (eol, inner) = (layout.eol, format!("{outer}{}", layout.unit));
                format!("\"{SERVERS}\": {{{eol}{inner}{}{eol}{outer}}}", member(Some(&inner)))
            }),
        })
    }

    fn replace(&self, entry: &Entry) -> Result<Vec<Splice>, Problem> {
        let (_, _, member) = self.entry()?;
        let layout = self.layout();
        let indent = own_line_indent(self.text, member);
        Ok(vec![Splice {
            range: member.value..member.span.end,
            with: written(entry, layout, indent),
        }])
    }

    fn remove(&self) -> Result<Vec<Splice>, Problem> {
        let (servers, index, _) = self.entry()?;
        Ok(members::remove(self.layout(), servers, index))
    }
}

/// The entry's object, over several lines when its key has `indent`.
fn written(entry: &Entry, layout: Layout<'_>, indent: Option<&str>) -> String {
    let fields = entry.iter().map(|(key, value)| format!("\"{key}\": {value}"));
    match indent {
        None => format!("{{{}}}", fields.collect::<Vec<_>>().join(", ")),
        Some(indent) => {
            let line = format!("{}{indent}{}", layout.eol, layout.unit);
            let fields = fields.collect::<Vec<_>>().join(&format!(",{line}"));
            format!("{{{line}{fields}{}{indent}}}", layout.eol)
        }
    }
}
