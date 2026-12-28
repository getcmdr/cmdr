//! The TOML half: every line that says something about `mcp_servers.cmdr`, however it's spelled,
//! and the splices that change them.
//!
//! `toml` decides what's valid, and refuses nesting too deep to follow. The spans come from the
//! events of the parser under it, folded into one [`Statement`] per header or key.

use std::ops::Range;

use serde_json::{Value, json};
use toml::de::{DeTable, DeValue};
use toml_parser::Source;
use toml_parser::parser::{Event, EventKind, parse_document};

use super::members::{self, Braces, Layout, Member, Splice, eol_of};
use super::{Config, Entry, Place};
use crate::Problem;
use crate::command::ENTRY_NAME;

pub(super) const SERVERS: &str = "mcp_servers";
const PATH: [&str; 2] = [SERVERS, ENTRY_NAME];

/// A `[header]`, or a `key = value`.
struct Statement {
    /// Everything it hangs under, from the top of the file.
    path: Vec<String>,
    /// How much of `path` is the header above it. `None` for a header itself.
    under: Option<usize>,
    /// Its whole lines, indentation, a comment behind it, and the line ending included.
    lines: Range<usize>,
    /// Its value's own members, for an inline table.
    braces: Option<Braces>,
}

impl Statement {
    fn is_ours(&self) -> bool {
        self.path.len() >= PATH.len() && self.path.iter().zip(PATH).all(|(part, ours)| part == ours)
    }
}

/// A TOML file read for one edit.
pub(super) struct Toml<'a> {
    text: &'a str,
    comments: Vec<Range<usize>>,
    statements: Vec<Statement>,
}

/// What `text` says. Numbers and dates are kept as they're written, which is enough to compare.
pub(super) fn value_of(text: &str) -> Result<Value, Problem> {
    let table = DeTable::parse(text).map_err(|_| Problem::NotParsed)?;
    Ok(table_value(table.get_ref()))
}

fn table_value(table: &DeTable<'_>) -> Value {
    let member = |(key, value): (&toml::Spanned<std::borrow::Cow<'_, str>>, &toml::Spanned<DeValue<'_>>)| {
        (key.get_ref().to_string(), value_value(value.get_ref()))
    };
    table.iter().map(member).collect()
}

fn value_value(value: &DeValue<'_>) -> Value {
    match value {
        DeValue::String(text) => json!(text),
        DeValue::Boolean(yes) => json!(yes),
        DeValue::Array(items) => items.iter().map(|item| value_value(item.get_ref())).collect(),
        DeValue::Table(table) => table_value(table),
        // Tagged, so none equals a string or a table with the same text.
        DeValue::Integer(number) => json!([["integer", number.radix(), number.as_str()]]),
        DeValue::Float(number) => json!([["float", number.as_str()]]),
        DeValue::Datetime(moment) => json!([["datetime", moment.to_string()]]),
    }
}

/// Walks the events of a file that parses.
struct Reader<'a> {
    source: Source<'a>,
    events: std::vec::IntoIter<Event>,
    comments: Vec<Range<usize>>,
}

impl Reader<'_> {
    fn key(&self, event: &Event) -> String {
        let mut key = String::new();
        if let Some(raw) = self.source.get(event) {
            raw.decode_key(&mut key, &mut ());
        }
        key
    }

    /// The next event that isn't blank or a comment, which are noted.
    fn next(&mut self) -> Option<Event> {
        loop {
            let event = self.events.next()?;
            match event.kind() {
                EventKind::Whitespace => {}
                EventKind::Comment => self.comments.push(event.span().start()..event.span().end()),
                _ => return Some(event),
            }
        }
    }

    /// The parts of a key that starts with `first`, up to and with the event that ends it.
    fn path(&mut self, first: Option<Event>) -> Vec<String> {
        let mut path: Vec<String> = first.iter().map(|event| self.key(event)).collect();
        while let Some(event) = self.next() {
            match event.kind() {
                EventKind::SimpleKey => path.push(self.key(&event)),
                EventKind::KeySep => {}
                _ => break,
            }
        }
        path
    }

    /// A value: where it starts and ends, and its members if it's an inline table.
    fn value(&mut self) -> Option<(Range<usize>, Option<Braces>)> {
        let first = self.next()?;
        let start = first.span().start();
        match first.kind() {
            EventKind::InlineTableOpen => {
                let braces = self.braces(first.span().end())?;
                Some((start..braces.close + 1, Some(braces)))
            }
            EventKind::ArrayOpen => {
                let mut depth = 1usize;
                loop {
                    let event = self.next()?;
                    match event.kind() {
                        EventKind::ArrayOpen => depth += 1,
                        EventKind::ArrayClose => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 {
                        return Some((start..event.span().end(), None));
                    }
                }
            }
            _ => Some((start..first.span().end(), None)),
        }
    }

    /// The members up to the closing brace.
    fn braces(&mut self, open: usize) -> Option<Braces> {
        let mut members: Vec<Member> = Vec::new();
        loop {
            let event = self.next()?;
            let start = event.span().start();
            match event.kind() {
                EventKind::InlineTableClose => {
                    return Some(Braces {
                        open,
                        close: start,
                        members,
                    });
                }
                EventKind::ValueSep => members.last_mut()?.comma = Some(start),
                EventKind::SimpleKey => {
                    let key = self.path(Some(event));
                    let (value, _) = self.value()?;
                    members.push(Member {
                        key,
                        span: start..value.end,
                        value: value.start,
                        comma: None,
                    });
                }
                _ => {}
            }
        }
    }

    /// The next statement, under the header `table`.
    fn statement(&mut self, table: &[String]) -> Option<Statement> {
        loop {
            let event = self.next()?;
            let start = event.span().start();
            let (path, under, braces) = match event.kind() {
                EventKind::StdTableOpen | EventKind::ArrayTableOpen => (self.path(None), None, None),
                EventKind::SimpleKey => {
                    let key = self.path(Some(event));
                    let (_, braces) = self.value()?;
                    ([table, &key].concat(), Some(table.len()), braces)
                }
                _ => continue,
            };
            // To the end of the line: one statement is all it holds.
            let end = self.next().map(|newline| newline.span().end());
            let text = self.source.input();
            let line = text[..start].rfind('\n').map_or(0, |newline| newline + 1);
            return Some(Statement {
                path,
                under,
                lines: line..end.unwrap_or(text.len()),
                braces,
            });
        }
    }
}

impl<'a> Toml<'a> {
    /// Reads `text`, which [`value_of`] took.
    pub(super) fn read(text: &'a str) -> Result<Self, Problem> {
        let source = Source::new(text);
        let mut events: Vec<Event> = Vec::new();
        parse_document(&source.lex().into_vec(), &mut events, &mut ());
        let mut reader = Reader {
            source,
            events: events.into_iter(),
            comments: Vec::new(),
        };
        let mut statements: Vec<Statement> = Vec::new();
        let mut table = Vec::new();
        while let Some(statement) = reader.statement(&table) {
            if statement.under.is_none() {
                table.clone_from(&statement.path);
            }
            statements.push(statement);
        }
        Ok(Self {
            text,
            comments: reader.comments,
            statements,
        })
    }

    /// The runs of neighboring statements that are the entry, comments between two of them
    /// included, and each run's first statement.
    fn runs(&self) -> Vec<(Range<usize>, &Statement)> {
        self.statements
            .chunk_by(|a, b| a.is_ours() == b.is_ours())
            .filter_map(|run| Some((run.first()?, run.last()?)))
            .filter(|(first, _)| first.is_ours())
            .map(|(first, last)| (first.lines.start..last.lines.end, first))
            .collect()
    }

    /// `mcp_servers = { … }`, and the entry's place in it.
    fn inline(&self) -> Result<Option<(&Braces, Option<usize>)>, Problem> {
        let inline = self
            .statements
            .iter()
            .filter(|statement| statement.path == [SERVERS])
            .find_map(|statement| statement.braces.as_ref());
        let Some(braces) = inline else { return Ok(None) };
        let ours = |member: &Member| member.key.first().is_some_and(|key| key == ENTRY_NAME);
        let index = braces.members.iter().position(ours);
        if index.is_some_and(|index| braces.members[index].key.len() > 1) {
            // `{ cmdr.command = "…", cmdr.args = […] }`
            return Err(Problem::CantEditShape);
        }
        Ok(Some((braces, index)))
    }

    fn layout(&self) -> Layout<'_> {
        Layout {
            text: self.text,
            comments: &self.comments,
            eol: eol_of(self.text),
            unit: "  ",
            opens_up: false,
        }
    }

    /// `lines` and the blank line that sets a table off from what's above it.
    fn with_blank_line(&self, lines: &Range<usize>, first: &Statement) -> Range<usize> {
        let above = &self.text[..lines.start];
        let is_blank_line = |eol: &str| {
            above
                .strip_suffix(eol)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('\n'))
        };
        let blank = ["\r\n", "\n"].into_iter().find(|eol| is_blank_line(eol));
        let mut start = lines.start - blank.filter(|_| first.under.is_none()).map_or(0, str::len);
        // The file ended without a line ending, and does again.
        if lines.end == self.text.len() && !self.text.ends_with('\n') {
            let above = &self.text[..start];
            start = above
                .strip_suffix('\n')
                .map_or(start, |rest| rest.strip_suffix('\r').unwrap_or(rest).len());
        }
        start..lines.end
    }
}

impl Config for Toml<'_> {
    fn place(&self) -> Result<Option<Place>, Problem> {
        if let Some((braces, index)) = self.inline()? {
            let part = index.map(|index| braces.members[index].span.clone());
            return Ok(part.map(|part| Place::new(self.text, &[part], &self.comments)));
        }
        let parts: Vec<_> = self.runs().into_iter().map(|(lines, _)| lines).collect();
        Ok((!parts.is_empty()).then(|| Place::new(self.text, &parts, &self.comments)))
    }

    fn insert(&self, entry: &Entry) -> Result<Vec<Splice>, Problem> {
        if let Some((braces, _)) = self.inline()? {
            return Ok(members::insert(self.layout(), braces, |_| {
                format!("{ENTRY_NAME} = {}", inline_table(entry))
            }));
        }
        // At the end, where a table takes nothing over from the one above it.
        let eol = eol_of(self.text);
        let table = table(entry, eol, "");
        let written = match self.text {
            "" => format!("{table}{eol}"),
            text if text.ends_with('\n') => format!("{eol}{table}{eol}"),
            _ => format!("{eol}{eol}{table}"),
        };
        Ok(vec![Splice::insert(self.text.len(), written)])
    }

    fn replace(&self, entry: &Entry) -> Result<Vec<Splice>, Problem> {
        if let Some((braces, index)) = self.inline()? {
            let member = &braces.members[index.ok_or(Problem::CantEditShape)?];
            return Ok(vec![Splice {
                range: member.value..member.span.end,
                with: inline_table(entry),
            }]);
        }
        let mut runs = self.runs().into_iter();
        let (lines, first) = runs.next().ok_or(Problem::CantEditShape)?;
        let old = &self.text[lines.clone()];
        let indent = &old[..old.len() - old.trim_start_matches([' ', '\t']).len()];
        let mut with = match first.under {
            None => table(entry, eol_of(self.text), indent),
            Some(under) => {
                let key = PATH.get(under..).ok_or(Problem::CantEditShape)?.join(".");
                format!("{indent}{key} = {}", inline_table(entry))
            }
        };
        with.push_str(if old.ends_with("\r\n") {
            "\r\n"
        } else if old.ends_with('\n') {
            "\n"
        } else {
            ""
        });
        let mut splices = vec![Splice { range: lines, with }];
        splices.extend(runs.map(|(lines, first)| Splice::delete(self.with_blank_line(&lines, first))));
        Ok(splices)
    }

    fn remove(&self) -> Result<Vec<Splice>, Problem> {
        if let Some((braces, index)) = self.inline()? {
            let index = index.ok_or(Problem::CantEditShape)?;
            return Ok(members::remove(self.layout(), braces, index));
        }
        let runs = self.runs().into_iter();
        Ok(runs
            .map(|(lines, first)| Splice::delete(self.with_blank_line(&lines, first)))
            .collect())
    }
}

/// The entry as `key = value` pairs. JSON's strings and arrays of strings read the same in TOML.
fn pairs(entry: &Entry) -> impl Iterator<Item = String> {
    entry.iter().map(|(key, value)| format!("{key} = {value}"))
}

/// The entry under a header of its own, with no line ending behind it.
fn table(entry: &Entry, eol: &str, indent: &str) -> String {
    let header = format!("[{}]", PATH.join("."));
    let lines = std::iter::once(header).chain(pairs(entry));
    let lines: Vec<_> = lines.map(|line| format!("{indent}{line}")).collect();
    lines.join(eol)
}

fn inline_table(entry: &Entry) -> String {
    format!("{{ {} }}", pairs(entry).collect::<Vec<_>>().join(", "))
}
