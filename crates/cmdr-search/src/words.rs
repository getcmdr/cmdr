//! A query's words: what plain text in the dialog's Filename mode asks for
//! ([`PatternType::Words`](super::types::PatternType::Words)).
//!
//! Every word has to match, in any order: at least one in the entry's own name, the
//! others there or in a folder above it. Without the first half, one word would answer
//! with every file inside a folder named like it. "The folders above" are the ones the
//! result row shows, so home is `~` and neither `Users` nor the account's name answers.
//!
//! Judging a folder is the evaluator's: the arena climbs parent ids (`row_matcher.rs`),
//! a walk reads the entry's own path ([`Words::in_shown_folder`]). Both ask this one
//! type which words a NAME holds, so they can't disagree about a word.

use regex::{Regex, RegexBuilder};

use super::name_rules::NameRules;
use super::query::home_relative;

/// The most words one query is split into: one bit each in a [`WordSet`]. Longer text is
/// one phrase, as it was before words: a pasted paragraph names no file either way.
const MAX_WORDS: usize = 64;

/// Plain text, split.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ParsedWords {
    /// Each word or quoted phrase once, in the order typed.
    pub(crate) words: Vec<String>,
    /// The whole text as one phrase, its quotation marks gone: what ranking compares a
    /// name with.
    pub(crate) phrase: String,
}

/// Split `text` into its words.
///
/// - Whitespace and `/` separate (and `\`, where [`NameRules::backslash_separates`]).
/// - `"…"` keeps a phrase together, and `""` inside one is a quotation mark. A phrase
///   nobody closed runs to the end, so the list holds still while it's typed. A `"`
///   further into a word is a letter like any other (`12"`).
/// - A path below `home_dir` starts with `~` instead, as the rows show it. Home alone stays as
///   typed: its own row goes by its name, in the folder above it.
/// - Text that comes to no word (`/`, a lone `"`) is one phrase as typed, ❌ never a query that
///   asks nothing: that one answers with every file there is.
pub(crate) fn parse_words(text: &str, rules: &NameRules, home_dir: Option<&str>) -> ParsedWords {
    let separates = |c: char| c.is_whitespace() || c == '/' || (c == '\\' && rules.backslash_separates);
    let mut words: Vec<String> = Vec::new();
    let mut phrase = String::new();
    let mut add = |word: String| {
        if !word.is_empty() && !words.contains(&word) {
            words.push(word);
        }
    };

    // Spaces alone are text too.
    let typed = Some(text.trim()).filter(|trimmed| !trimmed.is_empty()).unwrap_or(text);
    let mut rest = typed;
    let mut starts_a_path = true;
    while let Some(first) = rest.chars().next() {
        if starts_a_path
            && let Some(below) = below_home(rest, rules, home_dir)
            && !(phrase.is_empty() && below.chars().all(separates))
        {
            add("~".to_string());
            phrase.push('~');
            rest = below;
            starts_a_path = false;
        } else if separates(first) {
            phrase.push(first);
            rest = &rest[first.len_utf8()..];
            starts_a_path = first.is_whitespace();
        } else if first == '"' {
            let (quoted, after) = take_phrase(&rest[1..]);
            phrase.push_str(&quoted);
            add(quoted);
            rest = after;
            starts_a_path = false;
        } else {
            let end = rest.find(separates).unwrap_or(rest.len());
            phrase.push_str(&rest[..end]);
            add(rest[..end].to_string());
            rest = &rest[end..];
            starts_a_path = false;
        }
    }

    if words.is_empty() {
        words.push(typed.to_string());
    }
    // `src/` is a word with a separator after it, and the folder `src` is exactly that.
    let phrase = match words.as_slice() {
        [only] => only.clone(),
        _ => phrase,
    };
    if words.len() > MAX_WORDS {
        return ParsedWords {
            words: vec![phrase.clone()],
            phrase,
        };
    }
    ParsedWords { words, phrase }
}

/// The phrase `text` opens with, and what follows its closing quotation mark.
fn take_phrase(text: &str) -> (String, &str) {
    let mut phrase = String::new();
    let mut rest = text;
    while let Some(quote) = rest.find('"') {
        phrase.push_str(&rest[..quote]);
        rest = &rest[quote + 1..];
        match rest.strip_prefix('"') {
            Some(after) => {
                phrase.push('"');
                rest = after;
            }
            None => return (phrase, rest),
        }
    }
    phrase.push_str(rest);
    (phrase, "")
}

/// What follows the home folder at the start of `text`, or `None` when it doesn't start
/// there. Only whole folder names count: `/Users/test_user` isn't in `/Users/test_userid`.
fn below_home<'a>(text: &'a str, rules: &NameRules, home_dir: Option<&str>) -> Option<&'a str> {
    let home = home_dir?.trim_end_matches('/');
    let (head, rest) = text.split_at_checked(home.len()).filter(|_| !home.is_empty())?;
    let same = |typed: char, own: char| {
        (typed == '\\' && own == '/' && rules.backslash_separates)
            || typed == own
            || (rules.case_insensitive_by_default && typed.eq_ignore_ascii_case(&own))
    };
    let is_home =
        head.chars().count() == home.chars().count() && head.chars().zip(home.chars()).all(|(a, b)| same(a, b));
    let ends_there = rest
        .chars()
        .next()
        .is_none_or(|c| c == '/' || c.is_whitespace() || (c == '\\' && rules.backslash_separates));
    (is_home && ends_there).then_some(rest)
}

/// Which of a query's words something holds, one bit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WordSet(u64);

impl WordSet {
    /// No word at all.
    pub(crate) const NONE: Self = Self(0);

    pub(crate) fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub(crate) fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// A query's words, compiled to look for in names. Cheap to clone, and cloned once per
/// scan chunk like the rest of the compiled query (`engine.rs`).
#[derive(Debug, Clone)]
pub struct Words {
    /// One pattern per word, its bit being its place.
    each: Vec<Regex>,
    /// Any of the words, so a name holding none costs one pass.
    any: Regex,
    /// Every word.
    all: WordSet,
}

impl Words {
    /// Compile `words`, or `None` when there are none.
    pub(crate) fn compile(
        words: &[String],
        case_insensitive: bool,
        rules: &NameRules,
    ) -> Result<Option<Self>, regex::Error> {
        if words.is_empty() {
            return Ok(None);
        }
        let build = |pattern: &str| RegexBuilder::new(pattern).case_insensitive(case_insensitive).build();
        // Either normal form of a word is the same word: literals, so one alternation does.
        let patterns: Vec<String> = words
            .iter()
            .map(|word| {
                let forms = rules.pattern_forms(word);
                match &forms.other {
                    Some(other) => format!("(?:{}|{})", regex::escape(&forms.primary), regex::escape(other)),
                    None => regex::escape(&forms.primary),
                }
            })
            .collect();
        Ok(Some(Self {
            any: build(&patterns.join("|"))?,
            each: patterns
                .iter()
                .map(|pattern| build(pattern))
                .collect::<Result<_, _>>()?,
            all: WordSet(u64::MAX >> (64 - words.len())),
        }))
    }

    /// Every word of the query.
    pub(crate) fn all(&self) -> WordSet {
        self.all
    }

    /// The words `name` holds.
    #[inline]
    pub(crate) fn in_name(&self, name: &str) -> WordSet {
        if !self.any.is_match(name) {
            return WordSet::NONE;
        }
        if self.each.len() == 1 {
            return self.all;
        }
        let mut found = 0;
        for (bit, word) in self.each.iter().enumerate() {
            found |= u64::from(word.is_match(name)) << bit;
        }
        WordSet(found)
    }

    /// The words the folders of `folder` hold, a path as a row shows it (`~/projects`).
    pub(crate) fn in_shown_folder(&self, folder: &str) -> WordSet {
        folder
            .split('/')
            .filter(|name| !name.is_empty())
            .fold(WordSet::NONE, |found, name| found.union(self.in_name(name)))
    }

    /// The words the folders above the entry at `path` hold: an absolute path, for an
    /// evaluator with no arena to climb.
    pub fn above_path(&self, path: &str, home_dir: Option<&str>) -> WordSet {
        match path.rsplit_once('/') {
            Some((parent, _)) => self.in_shown_folder(&home_relative(parent, home_dir)),
            None => WordSet::NONE,
        }
    }
}

#[cfg(test)]
mod tests;
