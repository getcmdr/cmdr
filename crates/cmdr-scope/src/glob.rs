//! Wildcards: the pieces of a glob, and the regex each kind of glob compiles into.

use unicode_normalization::UnicodeNormalization;

/// One piece of a name glob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token {
    /// This character.
    Literal(char),
    /// `*`: any run of characters, none included.
    AnyRun,
    /// `?`: any one character.
    AnyOne,
}

/// One `/`-separated piece of a path glob.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Segment {
    /// `**`: any number of folders, none included.
    AnyDepth,
    /// One name.
    Name(Vec<Token>),
}

/// The Unicode form a wildcard's literal text is compiled in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    AsTyped,
    Nfd,
    Nfc,
}

/// A glob with no escapes, as search reads one: every `*` and `?` is a wildcard.
pub(crate) fn raw_tokens(glob: &str) -> impl Iterator<Item = Token> + '_ {
    glob.chars().map(|c| match c {
        '*' => Token::AnyRun,
        '?' => Token::AnyOne,
        c => Token::Literal(c),
    })
}

/// Convert a glob over ONE name to a regex.
///
/// Escapes regex metacharacters, converts `*` to `.*` and `?` to `.`,
/// wraps in `^...$` for full-match semantics.
///
/// The output is prefixed with `(?s)` so `.` matches a newline: `*` means "any
/// characters" and `?` means "one character", and a filename may legally contain a
/// newline, so both have to reach one. It lives HERE rather than as a
/// `RegexBuilder::dot_matches_new_line` at each call site because it's a property of
/// this translation, not of any one caller: two call sites disagreeing about it is
/// how filenames with newlines went unfindable in the first place. It composes with
/// `RegexBuilder::case_insensitive`: an inline `(?s)` sets that one flag and leaves
/// the builder's alone (pinned by `cmdr-search`'s
/// `matcher::tests::a_case_insensitive_accented_glob_still_crosses_a_newline`).
///
/// ❌ This does NOT apply to a user-typed REGEX pattern, which never comes through
/// here: a regex author expects `.` to stop at a newline and `(?s)` to be their own
/// call to make.
pub fn glob_to_regex(glob: &str) -> String {
    name_regex(raw_tokens(glob))
}

/// The regex a glob over one name compiles into.
pub(crate) fn name_regex(tokens: impl Iterator<Item = Token>) -> String {
    let mut regex = String::from("(?s)^");
    push_tokens(&mut regex, tokens, ".*", ".");
    regex.push('$');
    regex
}

/// The regex a path glob compiles into, over a volume-rooted path (`/a/b`, or empty for the root).
/// It matches what the glob names and everything under it. A `floating` glob may start at any depth.
pub(crate) fn path_regex(segments: &[Segment], floating: bool, form: Form) -> String {
    const ANY_DEPTH: &str = "(?:/.*)?";
    let mut regex = String::from("(?s)^");
    if floating {
        regex.push_str(ANY_DEPTH);
    }
    for segment in segments {
        match segment {
            Segment::AnyDepth => regex.push_str(ANY_DEPTH),
            Segment::Name(tokens) => {
                regex.push('/');
                push_tokens(&mut regex, in_form(tokens, form).into_iter(), "[^/]*", "[^/]");
            }
        }
    }
    regex.push_str(ANY_DEPTH);
    regex.push('$');
    regex
}

/// The regex of the folders an anchored path glob could still match something in: the ones along the
/// way to what it names, any folder past a `**` included. What the glob itself names isn't one.
pub(crate) fn above_regex(segments: &[Segment], form: Form) -> String {
    let mut regex = String::from("(?s)^");
    let mut open = 0;
    for (at, segment) in segments.iter().enumerate() {
        match segment {
            Segment::AnyDepth => {
                regex.push_str("(?:/.*)?");
                break;
            }
            Segment::Name(_) if at + 1 == segments.len() => break,
            Segment::Name(tokens) => {
                regex.push_str("(?:/");
                push_tokens(&mut regex, in_form(tokens, form).into_iter(), "[^/]*", "[^/]");
                open += 1;
            }
        }
    }
    regex.push_str(&")?".repeat(open));
    regex.push('$');
    regex
}

/// `tokens` with their literal text in `form`. The wildcards stay where they are: they're ASCII, so
/// no form composes across one.
pub(crate) fn in_form(tokens: &[Token], form: Form) -> Vec<Token> {
    if form == Form::AsTyped {
        return tokens.to_vec();
    }
    let mut formed = Vec::with_capacity(tokens.len());
    let mut run = String::new();
    for &token in tokens {
        if let Token::Literal(c) = token {
            run.push(c);
        } else {
            push_formed(&mut formed, &mut run, form);
            formed.push(token);
        }
    }
    push_formed(&mut formed, &mut run, form);
    formed
}

/// Move the literal text in `run` onto `formed`, in `form`.
fn push_formed(formed: &mut Vec<Token>, run: &mut String, form: Form) {
    match form {
        Form::AsTyped => formed.extend(run.chars().map(Token::Literal)),
        Form::Nfd => formed.extend(run.nfd().map(Token::Literal)),
        Form::Nfc => formed.extend(run.nfc().map(Token::Literal)),
    }
    run.clear();
}

fn push_tokens(regex: &mut String, tokens: impl Iterator<Item = Token>, any_run: &str, any_one: &str) {
    for token in tokens {
        match token {
            Token::AnyRun => regex.push_str(any_run),
            Token::AnyOne => regex.push_str(any_one),
            Token::Literal(c) => {
                if matches!(
                    c,
                    '.' | '+' | '(' | ')' | '{' | '}' | '[' | ']' | '^' | '$' | '|' | '\\' | '*' | '?'
                ) {
                    regex.push('\\');
                }
                regex.push(c);
            }
        }
    }
}

#[cfg(test)]
mod tests;
