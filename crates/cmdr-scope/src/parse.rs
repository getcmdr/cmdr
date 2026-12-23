//! The scope text, read into rules.

use crate::glob::{Segment, Token};
use crate::rule::{Action, Pattern, Place, Rule, Shape, Target};

/// Why a line can't be used, and which line it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidLine {
    /// The line, from 1.
    pub line: usize,
    /// What's wrong with it.
    pub problem: LineProblem,
}

/// What makes a line unusable. Typed for a caller to word: nothing here is copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineProblem {
    /// A `!` with nothing after it.
    NothingToExclude,
    /// Two `!` in a row. A name that starts with one is written `\!name`.
    RepeatedExclude,
    /// A `\` before a character that takes none, or at the end of the line. A literal one is `\\`.
    UnknownEscape,
    /// A `[` with no `]` after it.
    UnclosedVolumeName,
    /// `[]`.
    EmptyVolumeName,
    /// Something other than a `/` right after a volume's `]`.
    NoSlashAfterVolume,
    /// An `@` with no name after it, or a name with characters no set has.
    InvalidSetName,
    /// A path that starts nowhere, like `photos/2019`: it needs `/`, `~/`, `[volume]/`, or `**/`.
    RelativePath,
    /// Two slashes in a row.
    EmptyPathPart,
    /// A `/` at the end of a name or a glob (`dist/`). gitignore reads it as "folders only", which a
    /// scope can't say yet, so it's kept free. `dist` covers the folder and what's in it.
    SlashAfterPattern,
    /// A `.` or `..` in a path.
    DotPathPart,
}

/// What a `\` can stand before, besides any blank. With those, every character the grammar reads or
/// trims, so any name without a line break can be written.
const ESCAPABLE: &str = "\\!#@[]*?~";

/// Read a scope's text into its rules, or every line that can't be used.
///
/// One rule a line, in order; blank lines and `#` comments are none. All or nothing: a scope with a
/// bad line never applies, so its good lines don't come back beside the problems.
pub fn parse(text: &str) -> Result<Vec<Rule>, Vec<InvalidLine>> {
    let mut rules = Vec::new();
    let mut problems = Vec::new();
    for (at, text) in text.lines().enumerate() {
        let line = at + 1;
        match parse_line(text) {
            Ok(Some((action, target))) => rules.push(Rule { line, action, target }),
            Ok(None) => {}
            Err(problem) => problems.push(InvalidLine { line, problem }),
        }
    }
    if problems.is_empty() { Ok(rules) } else { Err(problems) }
}

/// One character of a line, once its escapes are read.
#[derive(Debug, Clone, Copy)]
struct Char {
    c: char,
    /// Written with a `\`, so it's never punctuation.
    escaped: bool,
}

impl Char {
    /// Whether this is the grammar's own `c`, not an escaped one.
    fn is(self, c: char) -> bool {
        self.c == c && !self.escaped
    }

    fn is_blank(self) -> bool {
        self.c.is_whitespace() && !self.escaped
    }
}

fn parse_line(line: &str) -> Result<Option<(Action, Target)>, LineProblem> {
    let chars = read_chars(line)?;
    let mut rest = trimmed(&chars);
    let Some(&first) = rest.first() else {
        return Ok(None);
    };
    let action = if first.is('!') {
        rest = trimmed(&rest[1..]);
        Action::Exclude
    } else {
        Action::Include
    };
    Ok(Some((action, parse_target(rest)?)))
}

/// A line's characters with the escapes read and any comment cut.
///
/// A `#` starts a comment at the start of the line or after a blank, and never inside a leading
/// `[volume name]`, where only `\` and `]` mean anything.
fn read_chars(line: &str) -> Result<Vec<Char>, LineProblem> {
    let mut read: Vec<Char> = Vec::with_capacity(line.len());
    let mut chars = line.chars();
    let mut started = false;
    let mut in_volume_name = false;
    while let Some(c) = chars.next() {
        if c == '#' && !in_volume_name && read.last().is_none_or(|last| last.is_blank()) {
            break;
        }
        let next = if c == '\\' {
            let c = chars
                .next()
                .filter(|&c| ESCAPABLE.contains(c) || c.is_whitespace())
                .ok_or(LineProblem::UnknownEscape)?;
            Char { c, escaped: true }
        } else {
            Char { c, escaped: false }
        };
        if in_volume_name {
            in_volume_name = !next.is(']');
        } else if !started && !next.is_blank() && !next.is('!') {
            started = true;
            in_volume_name = next.is('[');
        }
        read.push(next);
    }
    Ok(read)
}

fn trimmed(chars: &[Char]) -> &[Char] {
    let start = chars.iter().position(|c| !c.is_blank()).unwrap_or(chars.len());
    let end = chars.iter().rposition(|c| !c.is_blank()).map_or(start, |last| last + 1);
    &chars[start..end]
}

/// Read what follows any `!`, trimmed.
fn parse_target(chars: &[Char]) -> Result<Target, LineProblem> {
    let Some((&first, after)) = chars.split_first() else {
        return Err(LineProblem::NothingToExclude);
    };
    if first.is('!') {
        return Err(LineProblem::RepeatedExclude);
    }
    if first.is('@') {
        return parse_set(after);
    }
    let shape = if first.is('[') {
        let (label, path) = split_volume(after)?;
        anchored(Place::Volume(label), path)?
    } else if first.is('~') && after.first().is_none_or(|next| next.is('/')) {
        anchored(Place::Home, after)?
    } else if first.is('/') {
        anchored(Place::Boot, chars)?
    } else {
        floating(chars)?
    };
    // A literal path names one entry whatever kind it is, so a `/` after it adds nothing.
    if !matches!(shape, Shape::Folder { .. }) && chars.last().is_some_and(|last| last.is('/')) {
        return Err(LineProblem::SlashAfterPattern);
    }
    Ok(Target::Pattern(Pattern(shape)))
}

/// Read a set's name, after its `@`.
fn parse_set(name: &[Char]) -> Result<Target, LineProblem> {
    let valid = |c: &Char| !c.escaped && (c.c.is_ascii_alphanumeric() || matches!(c.c, '-' | '_'));
    if name.is_empty() || !name.iter().all(valid) {
        return Err(LineProblem::InvalidSetName);
    }
    Ok(Target::Set(text(name)))
}

/// Split a volume's name, after its `[`, from the path past its `]`.
fn split_volume(chars: &[Char]) -> Result<(String, &[Char]), LineProblem> {
    let end = chars
        .iter()
        .position(|c| c.is(']'))
        .ok_or(LineProblem::UnclosedVolumeName)?;
    let label = text(&chars[..end]);
    if label.trim().is_empty() {
        return Err(LineProblem::EmptyVolumeName);
    }
    let path = &chars[end + 1..];
    if path.first().is_some_and(|next| !next.is('/')) {
        return Err(LineProblem::NoSlashAfterVolume);
    }
    Ok((label, path))
}

/// A pattern that starts at `place`. `path` is empty or starts with a `/`.
fn anchored(place: Place, path: &[Char]) -> Result<Shape, LineProblem> {
    let segments = segments(path.get(1..).unwrap_or_default())?;
    Ok(match literal_path(&segments) {
        Some(path) => Shape::Folder { place, path },
        None => Shape::PathGlob {
            place: Some(place),
            segments,
        },
    })
}

/// A pattern with no place: a name, or a path behind a `**/`.
fn floating(chars: &[Char]) -> Result<Shape, LineProblem> {
    let mut segments = segments(chars)?;
    let named = segments.iter().position(|segment| *segment != Segment::AnyDepth);
    // `segments` drops a trailing `**`, so what the line itself holds is what says it's a path.
    let has_path = trim_slash(chars).iter().any(|c| c.is('/'));
    if has_path && named == Some(0) {
        return Err(LineProblem::RelativePath);
    }
    // What's left of a leading `**/` is that it floats.
    segments.drain(..named.unwrap_or(segments.len()));
    if let [Segment::Name(tokens)] = segments.as_slice() {
        return Ok(match literal(tokens) {
            Some(name) => Shape::Name(name),
            None => Shape::NameGlob {
                tokens: tokens.clone(),
                either_form: true,
            },
        });
    }
    Ok(Shape::PathGlob { place: None, segments })
}

/// A path's pieces, without a trailing `/` or `**`: a pattern covers everything under it anyway.
fn segments(chars: &[Char]) -> Result<Vec<Segment>, LineProblem> {
    let chars = trim_slash(chars);
    if chars.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = chars.split(|c| c.is('/')).map(segment).collect::<Result<Vec<_>, _>>()?;
    while segments.last() == Some(&Segment::AnyDepth) {
        segments.pop();
    }
    Ok(segments)
}

/// `chars` without one trailing `/`.
fn trim_slash(chars: &[Char]) -> &[Char] {
    match chars.split_last() {
        Some((last, rest)) if last.is('/') => rest,
        _ => chars,
    }
}

fn segment(chars: &[Char]) -> Result<Segment, LineProblem> {
    match chars {
        [] => Err(LineProblem::EmptyPathPart),
        [a, b] if a.is('*') && b.is('*') => Ok(Segment::AnyDepth),
        _ if matches!(text(chars).as_str(), "." | "..") => Err(LineProblem::DotPathPart),
        _ => Ok(Segment::Name(
            chars
                .iter()
                .map(|&c| match c {
                    _ if c.is('*') => Token::AnyRun,
                    _ if c.is('?') => Token::AnyOne,
                    Char { c, .. } => Token::Literal(c),
                })
                .collect(),
        )),
    }
}

/// The `/`-rooted path `segments` spell, if none of them has a wildcard.
fn literal_path(segments: &[Segment]) -> Option<String> {
    segments
        .iter()
        .map(|segment| match segment {
            Segment::AnyDepth => None,
            Segment::Name(tokens) => literal(tokens).map(|name| format!("/{name}")),
        })
        .collect()
}

/// The name `tokens` spell, if none is a wildcard.
fn literal(tokens: &[Token]) -> Option<String> {
    tokens
        .iter()
        .map(|token| match token {
            Token::Literal(c) => Some(*c),
            Token::AnyRun | Token::AnyOne => None,
        })
        .collect()
}

fn text(chars: &[Char]) -> String {
    chars.iter().map(|c| c.c).collect()
}

#[cfg(test)]
mod tests;
