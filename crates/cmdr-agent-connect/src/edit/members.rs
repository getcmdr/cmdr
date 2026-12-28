//! Adding and taking out one member of a `{ … }`, as splices into the original text. JSON objects
//! and TOML inline tables differ only in how a member reads, so both come here.

use std::ops::Range;

/// One replacement in a text, by byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Splice {
    pub(super) range: Range<usize>,
    pub(super) with: String,
}

impl Splice {
    pub(super) fn insert(at: usize, with: impl Into<String>) -> Self {
        Self {
            range: at..at,
            with: with.into(),
        }
    }

    pub(super) fn delete(range: Range<usize>) -> Self {
        Self {
            range,
            with: String::new(),
        }
    }
}

/// `text` with `splices` applied, which are in order and don't overlap.
pub(super) fn apply(text: &str, splices: &[Splice]) -> String {
    let mut out = String::with_capacity(text.len() + 256);
    let mut at = 0;
    for splice in splices {
        out.push_str(&text[at..splice.range.start]);
        out.push_str(&splice.with);
        at = splice.range.end;
    }
    out.push_str(&text[at..]);
    out
}

/// One `key: value` or `key = value`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Member {
    /// The key as it reads, unescaped; a dotted TOML key has more than one part.
    pub(super) key: Vec<String>,
    /// From the key's first byte to the value's last.
    pub(super) span: Range<usize>,
    /// Where the value starts.
    pub(super) value: usize,
    /// The comma after it.
    pub(super) comma: Option<usize>,
}

/// A `{ … }` and what's directly in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Braces {
    /// Right after the opening brace.
    pub(super) open: usize,
    /// The closing brace itself.
    pub(super) close: usize,
    pub(super) members: Vec<Member>,
}

/// The text around the braces, and how the file is laid out.
#[derive(Clone, Copy)]
pub(super) struct Layout<'a> {
    pub(super) text: &'a str,
    /// Every comment, in order.
    pub(super) comments: &'a [Range<usize>],
    /// The file's line ending.
    pub(super) eol: &'a str,
    /// One level of indentation.
    pub(super) unit: &'a str,
    /// Whether `{}` opens over several lines when it gets its first member.
    pub(super) opens_up: bool,
}

/// The file's line ending: its first one, or `\n` in a file of one line.
pub(super) fn eol_of(text: &str) -> &'static str {
    match text.find('\n') {
        Some(at) if text[..at].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

/// Spaces, tabs, and line endings: what both formats allow between two tokens.
fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n')
}

/// Where the blank stretch that ends at `at` starts.
fn blank_before(text: &str, at: usize) -> usize {
    text[..at].trim_end_matches(is_blank).len()
}

/// The indentation of the line `at` is on.
fn indent_at(text: &str, at: usize) -> &str {
    let line = &text[text[..at].rfind('\n').map_or(0, |newline| newline + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The indentation of a member that starts its own line, else `None`.
pub(super) fn own_line_indent<'a>(text: &'a str, member: &Member) -> Option<&'a str> {
    let blank = &text[blank_before(text, member.span.start)..member.span.start];
    blank.rfind('\n').map(|newline| &blank[newline + 1..])
}

/// Adds a member behind the last one. `member` writes it, given the indentation of the line it
/// starts, or `None` to stay on one line.
pub(super) fn insert(layout: Layout<'_>, braces: &Braces, member: impl Fn(Option<&str>) -> String) -> Vec<Splice> {
    let Layout { text, eol, .. } = layout;
    let last = braces.members.last();
    let base = last.map_or(braces.open, |last| last.comma.map_or(last.span.end, |comma| comma + 1));
    // Behind the comments too: one beside the last member is about that member.
    let comment = layout
        .comments
        .iter()
        .rfind(|comment| comment.start >= base && comment.end <= braces.close);
    let at = comment.map_or(base, |comment| comment.end);
    let rest = &text[at..braces.close];

    let outer = indent_at(text, braces.open);
    let indent = match last {
        Some(last) => own_line_indent(text, last).map(str::to_owned),
        None => (rest.contains('\n') || layout.opens_up && braces.open == braces.close)
            .then(|| format!("{outer}{}", layout.unit)),
    };
    let (before, after) = match (&indent, last) {
        (Some(indent), Some(_)) => (format!("{eol}{indent}"), String::new()),
        (Some(indent), None) if rest.contains('\n') => (format!("{eol}{indent}"), String::new()),
        (Some(indent), None) => (format!("{eol}{indent}"), format!("{eol}{outer}")),
        // Nothing may follow a line comment on its line.
        (None, _) if comment.is_some_and(|comment| !text[comment.clone()].starts_with("/*")) => {
            (eol.to_owned(), String::new())
        }
        (None, None) if comment.is_none() => (rest.to_owned(), String::new()),
        (None, _) => (" ".to_owned(), String::new()),
    };

    let mut splices = Vec::new();
    let mut own_comma = "";
    match last {
        Some(last) if last.comma.is_none() => splices.push(Splice::insert(last.span.end, ",")),
        Some(_) => own_comma = ",",
        None => {}
    }
    let member = member(indent.as_deref());
    splices.push(Splice::insert(at, format!("{before}{member}{own_comma}{after}")));
    splices
}

/// Takes out the member at `index`, with the blank before it and one comma.
pub(super) fn remove(layout: Layout<'_>, braces: &Braces, index: usize) -> Vec<Splice> {
    let text = layout.text;
    let member = &braces.members[index];
    let mut start = blank_before(text, member.span.start);

    let mut splices = Vec::new();
    match member.comma {
        Some(comma) if text[member.span.end..comma].chars().all(is_blank) => {
            splices.push(Splice::delete(start..comma + 1));
        }
        Some(comma) => {
            splices.push(Splice::delete(start..member.span.end));
            splices.push(Splice::delete(comma..comma + 1));
        }
        None => {
            let before = index.checked_sub(1).and_then(|before| braces.members[before].comma);
            splices.extend(before.map(|comma| Splice::delete(comma..comma + 1)));
            splices.push(Splice::delete(start..member.span.end));
        }
    }
    let end = member
        .comma
        .filter(|_| splices.len() == 1)
        .map_or(member.span.end, |comma| comma + 1);

    // Braces that opened up for this one member close again.
    let alone = start == braces.open && text[end..braces.close].chars().all(is_blank);
    if alone && text[start..member.span.start].contains('\n') {
        return vec![Splice::delete(braces.open..braces.close)];
    }
    // What follows must not slide onto a line comment's line, which would swallow it.
    let after_line_comment = layout
        .comments
        .iter()
        .any(|comment| comment.end == start && !text[comment.clone()].starts_with("/*"));
    if after_line_comment && !text[end..].starts_with(['\r', '\n']) {
        start = member.span.start;
        for splice in &mut splices {
            if splice.range.contains(&start) {
                splice.range.start = start;
            }
        }
    }
    splices
}
