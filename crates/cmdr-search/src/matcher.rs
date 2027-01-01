//! The compiled query: one matcher, two evaluators.
//!
//! A [`CompiledQuery`] is a `SearchQuery` with its name pattern compiled and its
//! type, size, and date predicates resolved, ready to be asked about one candidate
//! at a time. Two evaluators ask it:
//!
//! - the **arena scan** ([`super::engine::search_ranked`]), over rows already in a
//!   volume's index, and
//! - a **live walk**, over the entries `Index::cover` discovers while it runs.
//!
//! (`search/execute.rs` drives the second one; `search/live.rs` feeds it.)
//!
//! They MUST NOT fork. A drive being indexed or not is allowed to be a speed
//! difference, never a behavioral one, so both go through [`CompiledQuery::matches`]
//! and neither gets to re-derive a rule. Two rules in particular are silent when
//! they break, so they live here and nowhere else:
//!
//! - **Case folding.** The volume's default from its `NameRules` (insensitive on
//!   macOS, sensitive on Linux), overridable per query. The scope filter and the ranker read it back off
//!   the compiled query rather than recomputing it.
//! - **Unicode normal forms.** APFS keeps a name in whichever form its writer used
//!   (Finder NFD, most other writers NFC), so under `NameRules::either_normal_form`
//!   the PATTERN compiles in both forms and a candidate name is matched raw against
//!   either. Normalizing a candidate instead would cost an allocation per entry
//!   (`DETAILS.md` § "Scan cost").
//!
//! It lives app-side because `cmdr-index` cannot depend on the app
//! (`index-crate-isolation`), which is why the walk hands back batches of entries
//! rather than taking a callback (`docs/specs/unindexed-search-plan.md` Decision 3).
//!
//! ## What is deliberately NOT here
//!
//! - **Directory size filters.** A directory's size lives in `dir_stats`, not in the
//!   entries table, so it arrives through the source (`seam.rs`: the passing set
//!   before the scan, the returned folders' sizes after it). The size predicate
//!   here applies to FILES only, exactly as the engine always has. One matcher does
//!   not cover directory sizes, and over live-walked ground `dir_stats` is absent or
//!   a lower bound by construction (Accepted difference 5).
//! - **The scope filter** (include roots, `excludeDirNames`, `excludeSystemDirs`).
//!   It's an ancestor walk over arena entry ids, so it has no meaning for a candidate
//!   that isn't in the arena; the live path applies the same policy against a walked
//!   entry's own path instead.

use cmdr_fs::entry::TagRef;
use cmdr_fs::finder_tags::tag_key;
use cmdr_scope::glob_to_regex;
use regex::{Regex, RegexBuilder};

use super::name_rules::NameRules;
use super::types::{PatternType, SearchQuery};
use super::words::{WordSet, Words, parse_words};

/// Arena rows above which a query with no narrowing predicate is refused. Below it
/// the scan is cheap enough that "show me everything, by recency" is a fair ask.
const ARENA_BROAD_QUERY_CEILING: usize = 100_000;

/// What a compiled query will be evaluated against. It decides exactly one thing:
/// how broad a query is allowed to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evaluator {
    /// An arena of `entries` rows, scanned in memory. The cost is known up front and
    /// bounded, so a query with no narrowing predicate is refused only once the arena
    /// is big enough for the scan to be felt (~60 s at 5M entries).
    Arena { entries: usize },
    /// A live walk over ground the index doesn't cover yet. There is no size to
    /// weigh: the scan reads a filesystem of unknown extent, over a network in the
    /// worst case, so a query with no narrowing predicate is refused outright.
    ///
    /// ❌ Don't key this on an entry count the way [`Self::Arena`] does. An unindexed
    /// volume's arena holds zero rows, so a count-based ceiling is exactly the guard
    /// that never fires on the path that needs it most.
    LiveWalk,
}

/// Why a query couldn't be compiled. Typed so callers branch on the variant rather
/// than the sentence; [`std::fmt::Display`]
/// is what reaches the user, through the bare-message IPC contract search results
/// already have.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    /// The name pattern isn't a valid regex (either as typed, or after glob
    /// conversion). Carries the regex crate's own explanation.
    #[error("Invalid pattern: {0}")]
    InvalidPattern(String),
    /// A `!` exclusion the user typed isn't a valid glob. Fails the query rather than
    /// being dropped: a dropped exclude answers with the very folders it was asked to
    /// hide.
    // `reason` stays out of the sentence: `glob_to_regex` escapes everything but
    // `*` and `?`, so the regex crate's complaint is a size limit in bytes, which
    // tells the user nothing they can act on. It rides in `Debug` for logs.
    #[error(
        "Cmdr can’t use the exclusion “{}”. Try a shorter or simpler pattern, or remove it.",
        shorten_for_message(pattern)
    )]
    InvalidExclude { pattern: String, reason: String },
    /// Nothing in the query narrows the candidate set — no name pattern, no size
    /// bound, no date bound, no type filter — and the evaluator can't afford that.
    #[error("Query too broad. Add a filename pattern, size, date, or type filter to narrow results.")]
    TooBroad,
}

/// How many characters of a user's pattern a message quotes before it trails off.
const MESSAGE_PATTERN_CHARS: usize = 40;

/// A pattern quoted in a sentence, cut to [`MESSAGE_PATTERN_CHARS`] with a trailing `…`
/// so a pathological glob can't flood the dialog.
fn shorten_for_message(pattern: &str) -> String {
    match pattern.char_indices().nth(MESSAGE_PATTERN_CHARS) {
        Some((cut, _)) => format!("{}…", &pattern[..cut]),
        None => pattern.to_string(),
    }
}

/// One entry offered to the matcher, in the shape both evaluators can produce: a
/// borrowed name plus the three fields the predicates read. The arena builds one from
/// a `SearchEntry` and its slice of the name arena; a walk builds one from a
/// `CoveredEntry`.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a> {
    /// The entry's own name, not its path.
    pub name: &'a str,
    /// Whether it's a directory.
    pub is_directory: bool,
    /// Apparent size in bytes, or `None` when it isn't known.
    pub size: Option<u64>,
    /// Last-modified time, seconds since the Unix epoch.
    pub modified_at: Option<u64>,
}

/// A `SearchQuery` compiled once, then asked about many candidates.
///
/// Cloning is cheap and deliberate: the compiled regex is shared, but each clone
/// gets a cache pool of its own. The arena scan clones one per chunk so the thread
/// scanning it owns that pool outright (`engine.rs`, `search_ranked`).
#[derive(Debug, Clone)]
pub struct CompiledQuery {
    /// What the name has to answer.
    name: NameTest,
    /// The case-folding rule this query resolved to, shared with the scope filter
    /// and the ranker so all three fold alike.
    case_insensitive: bool,
    is_directory: Option<bool>,
    min_size: Option<u64>,
    max_size: Option<u64>,
    modified_after: Option<u64>,
    modified_before: Option<u64>,
}

/// What a query asks of an entry's name.
#[derive(Debug, Clone)]
enum NameTest {
    /// Nothing: the query doesn't filter by name.
    Any,
    /// One pattern, over the entry's own name.
    Pattern {
        primary: Regex,
        /// The same pattern in its other Unicode normal form, tried only when `primary`
        /// misses: present when the volume stores either form and the two spell the
        /// pattern differently (`NameRules::pattern_forms`). Two regexes rather than one
        /// alternation, because an alternation repeats a regex's named groups, which the
        /// regex crate refuses.
        other_form: Option<Regex>,
    },
    /// Words, over the entry's own name and the folders above it (`words.rs`).
    Words(Words),
}

impl CompiledQuery {
    /// Compile `query` for `evaluator`, refusing a pattern that won't build and a
    /// query too broad for what it's about to be run against. `home_dir` is what a words
    /// query writes as `~` (`words.rs`); nothing else reads it.
    pub fn compile(
        query: &SearchQuery,
        evaluator: Evaluator,
        rules: &NameRules,
        home_dir: Option<&str>,
    ) -> Result<Self, CompileError> {
        let case_insensitive = case_insensitive_for(query, rules);
        let name = compile_name_test(query, case_insensitive, rules, home_dir)?;
        if matches!(name, NameTest::Any) && !narrows_beside_name(query) && refuses_broad_queries(evaluator) {
            return Err(CompileError::TooBroad);
        }

        Ok(Self {
            name,
            case_insensitive,
            is_directory: query.is_directory,
            min_size: query.min_size,
            max_size: query.max_size,
            modified_after: query.modified_after,
            modified_before: query.modified_before,
        })
    }

    /// The case-folding rule this query resolved to. Read it rather than deriving it
    /// again: the pattern was compiled with it, so a second derivation that disagreed
    /// would rank and exclude against a different alphabet than it matched with.
    pub fn case_insensitive(&self) -> bool {
        self.case_insensitive
    }

    /// The words this query asks for, when it asks that way.
    pub(crate) fn words(&self) -> Option<&Words> {
        match &self.name {
            NameTest::Words(words) => Some(words),
            NameTest::Any | NameTest::Pattern { .. } => None,
        }
    }

    /// [`matches`](Self::matches) for a caller whose queries are never words, so the folders
    /// above an entry can't decide anything. ❌ Not for a query a person's dialog sent.
    pub fn matches_name_alone(&self, candidate: &Candidate<'_>) -> bool {
        self.matches(candidate, |_| WordSet::NONE)
    }

    /// Whether one candidate satisfies every predicate.
    ///
    /// `above` answers which of a query's words the folders above the candidate hold, as its
    /// result row shows them: [`Words::above_path`] for a path, [`RowMatcher`] for an arena's
    /// row. Asked only of a candidate whose own name holds some of the words but not all.
    ///
    /// [`RowMatcher`]: super::row_matcher::RowMatcher
    ///
    /// Runs per entry over millions of rows, so it borrows its name and does no
    /// allocation, as long as one thread at a time asks a given clone (see the type
    /// doc). Size bounds apply to FILES only; a directory's size arrives later, from
    /// `dir_stats` (see the module doc).
    #[inline]
    pub fn matches(&self, candidate: &Candidate<'_>, above: impl FnOnce(&Words) -> WordSet) -> bool {
        // The words the name leaves to the folders, asked last: they cost a climb.
        let mut asks_folders = None;
        match &self.name {
            NameTest::Any => {}
            NameTest::Pattern { primary, other_form } => {
                if !primary.is_match(candidate.name)
                    && !other_form.as_ref().is_some_and(|other| other.is_match(candidate.name))
                {
                    return false;
                }
            }
            NameTest::Words(words) => {
                let own = words.in_name(candidate.name);
                if own.is_empty() {
                    return false;
                }
                if own != words.all() {
                    asks_folders = Some((words, own));
                }
            }
        }

        if let Some(is_dir) = self.is_directory
            && candidate.is_directory != is_dir
        {
            return false;
        }

        if !candidate.is_directory {
            if let Some(min) = self.min_size {
                match candidate.size {
                    Some(s) if s >= min => {}
                    _ => return false,
                }
            }
            if let Some(max) = self.max_size {
                match candidate.size {
                    Some(s) if s <= max => {}
                    _ => return false,
                }
            }
        }

        if let Some(after) = self.modified_after {
            match candidate.modified_at {
                Some(t) if t >= after => {}
                _ => return false,
            }
        }
        if let Some(before) = self.modified_before {
            match candidate.modified_at {
                Some(t) if t <= before => {}
                _ => return false,
            }
        }

        asks_folders.is_none_or(|(words, own)| own.union(above(words)) == words.all())
    }
}

/// Whether anything but the name pattern narrows the candidate set.
fn narrows_beside_name(query: &SearchQuery) -> bool {
    query.min_size.is_some()
        || query.max_size.is_some()
        || query.modified_after.is_some()
        || query.modified_before.is_some()
        || query.is_directory.is_some()
        || !query.tags.is_empty()
}

/// Whether `evaluator` refuses a query that narrows nothing.
fn refuses_broad_queries(evaluator: Evaluator) -> bool {
    match evaluator {
        Evaluator::Arena { entries } => entries > ARENA_BROAD_QUERY_CEILING,
        Evaluator::LiveWalk => true,
    }
}

/// The volume's case-folding default ([`NameRules::case_insensitive_by_default`]),
/// with the query's own override winning.
pub(crate) fn case_insensitive_for(query: &SearchQuery, rules: &NameRules) -> bool {
    match query.case_sensitive {
        Some(true) => false,
        Some(false) => true,
        None => rules.case_insensitive_by_default,
    }
}

/// What the query asks of a name. An empty pattern, or words that come to none (`/`, a lone
/// `"`), asks nothing, so it doesn't narrow the query either.
fn compile_name_test(
    query: &SearchQuery,
    case_insensitive: bool,
    rules: &NameRules,
    home_dir: Option<&str>,
) -> Result<NameTest, CompileError> {
    let Some(pattern) = query.name_pattern.as_deref().filter(|pattern| !pattern.is_empty()) else {
        return Ok(NameTest::Any);
    };
    if asks_words(query) {
        let words = parse_words(pattern, rules, home_dir).words;
        let words =
            Words::compile(&words, case_insensitive, rules).map_err(|e| CompileError::InvalidPattern(e.to_string()))?;
        return Ok(words.map_or(NameTest::Any, NameTest::Words));
    }
    let forms = rules.pattern_forms(pattern);
    Ok(NameTest::Pattern {
        primary: compile_pattern(&forms.primary, &query.pattern_type, case_insensitive)?,
        other_form: match &forms.other {
            Some(other) => Some(compile_pattern(other, &query.pattern_type, case_insensitive)?),
            None => None,
        },
    })
}

/// Whether the query's text is words: with a `*` or `?` in it, it's the pattern it always was.
pub(crate) fn asks_words(query: &SearchQuery) -> bool {
    query.pattern_type == PatternType::Words
        && query
            .name_pattern
            .as_ref()
            .is_some_and(|text| !text.contains(['*', '?']))
}

/// Build the name-matching regex.
///
/// A glob with no wildcard is wrapped in `*…*` so typing `tes` finds `test.rs`, the
/// UX every file-search dialog has. `pattern` is already in one normal form
/// ([`NameRules::pattern_forms`]); the caller compiles each form it needs.
///
/// The two pattern types get DIFFERENT `.` semantics, on purpose. `glob_to_regex`
/// emits its own `(?s)`, because a glob's `*` and `?` mean "any characters" and "one
/// character" and a newline in a filename is one of them. A user-supplied regex goes
/// to the builder untouched and keeps the standard rule, where `.` stops at a newline
/// and `(?s)` is how an author asks for more; overriding that would make Cmdr's regex
/// mode a dialect of its own.
fn compile_pattern(pattern: &str, pattern_type: &PatternType, case_insensitive: bool) -> Result<Regex, CompileError> {
    let regex_str = match pattern_type {
        // Words reach here only with a wildcard among them (`asks_words`).
        PatternType::Glob | PatternType::Words => {
            let glob = if !pattern.contains('*') && !pattern.contains('?') {
                format!("*{pattern}*")
            } else {
                pattern.to_string()
            };
            glob_to_regex(&glob)
        }
        PatternType::Regex => pattern.to_string(),
    };
    RegexBuilder::new(&regex_str)
        .case_insensitive(case_insensitive)
        .build()
        .map_err(|e| CompileError::InvalidPattern(e.to_string()))
}

/// The Finder tags a query asks for, ready to judge an entry's own.
///
/// Beside [`CompiledQuery`] rather than in it: reading a file's tags costs a disk or database read,
/// so a source judges them last, for what passes everything else. ❗ Every evaluator has to ask it.
/// A tag matches by its whole name the way Finder folds one, which is also a pane's `tag:` filter
/// (`cmdr-listing`'s `row_filter.rs`).
#[derive(Debug, Clone)]
pub struct AskedTags(Vec<String>);

impl AskedTags {
    /// What `query` asks for, or `None` when it names no tag and every entry passes.
    pub fn of(query: &SearchQuery) -> Option<Self> {
        (!query.tags.is_empty()).then(|| Self(query.tags.iter().map(|name| tag_key(name).into_owned()).collect()))
    }

    /// Whether an entry with `tags` passes.
    pub fn pass(&self, tags: &[TagRef]) -> bool {
        tags.iter()
            .any(|tag| self.0.iter().any(|asked| *asked == tag_key(&tag.name)))
    }
}

#[cfg(test)]
mod tests;
