//! Which directories a search refuses to look inside, however it's reading them.
//!
//! The sibling of [`matcher.rs`](super::matcher): that one owns the per-entry
//! predicates, this one owns the SCOPE exclusions (`excludeDirNames` and the
//! `excludeSystemDirs` tier), and both exist for the same reason — two evaluators
//! ask the same question and must not answer it differently.
//!
//! - the **arena scan** ([`super::engine`]) walks an entry's ancestor ids through
//!   the in-memory index and asks about each ancestor's name, and
//! - a **live walk** has no ids at all, so it asks about the components of the
//!   entry's own path.
//!
//! The rules themselves — what counts as an exact name, what's a glob, what's a
//! path prefix, and how case folding applies to each — are read here once, into a
//! [`Scope`] that does the matching (`crates/cmdr-scope/`). A fork there is silent:
//! the same query would exclude a folder on an indexed drive and search it on an
//! unindexed one.
//!
//! ❌ Case folding isn't derived here either. It arrives from the compiled query
//! (`CompiledQuery::case_insensitive`), so the pattern, the ranker, and these
//! exclusions all fold under one alphabet.

use cmdr_scope::{Action, CompileError as ScopeError, NameComparison, NameFold};
use cmdr_scope::{NamedSet, Pattern, Rule, Scope, ScopeContext, Target};

use super::matcher::CompileError;
use super::query::SYSTEM_DIR_EXCLUDES;
use super::types::SearchQuery;

/// The set the system/build/cache tier is, as a scope names it.
const BORING: &str = "boring";

/// The directory names and path prefixes a query excludes, compiled once.
///
/// Every rule is an exclude, so any match hides. Cheap to clone, and cloned once per
/// scan chunk (`engine.rs`), as [`Scope`] is made for.
#[derive(Debug, Clone)]
pub struct ExcludeRules {
    /// The user's `!` excludes in their order, then `!@boring` when the tier is on.
    rules: Scope,
    /// The query's own rules alone, without the system tier, when the tier is on:
    /// what tells a match only the tier hides (one turning the tier off reveals)
    /// from one the user's `!` excludes hide too. `None` when the tier is off,
    /// since then every hidden match is the user's.
    user_only: Option<Box<ExcludeRules>>,
}

/// Why an exclusion hid a match, as far as turning the system tier off is concerned.
/// Crate-private: the host only ever sees the counts ([`HiddenMatches`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HiddenBy {
    /// A user's `!` exclude hides it, with or without the tier, or the tier is off.
    UserRule,
    /// Only the system/build/cache tier hides it: turning the tier off shows it.
    SystemTierOnly,
}

/// How many matches the exclusions hid, and how many of those only the system tier did.
///
/// The second number is what the dialog's "N matches hidden in boring folders" says: the
/// matches its "Show them" (turning the tier off) would bring back. ❌ Never show
/// `by_excludes` there: a match a `!` exclude hides stays hidden after the flip.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HiddenMatches {
    /// Every match an exclusion rule hid: the system tier plus the user's `!` excludes.
    pub by_excludes: u32,
    /// The matches only the system tier hid, a subset of `by_excludes`.
    pub in_system_dirs: u32,
}

impl HiddenMatches {
    /// One hidden match, counted.
    pub(crate) fn one(by: HiddenBy) -> Self {
        Self {
            by_excludes: 1,
            in_system_dirs: u32::from(by == HiddenBy::SystemTierOnly),
        }
    }

    /// Add another count to this one (the other half of a live run).
    pub fn merge(&mut self, other: Self) {
        self.by_excludes = self.by_excludes.saturating_add(other.by_excludes);
        self.in_system_dirs = self.in_system_dirs.saturating_add(other.in_system_dirs);
    }
}

impl ExcludeRules {
    /// Compile a query's exclusions. `case_insensitive` comes from the compiled
    /// query; ❌ don't derive it again here.
    ///
    /// A glob that won't compile is an error, ❌ never skipped: skipping it answers with
    /// the folders the user asked to hide.
    pub fn from_query(query: &SearchQuery, case_insensitive: bool, name_fold: NameFold) -> Result<Self, CompileError> {
        let patterns = query.exclude_dir_names.as_deref().unwrap_or_default();
        let mut rules: Vec<Rule> = patterns
            .iter()
            .enumerate()
            .map(|(at, pattern)| exclude(at + 1, Target::Pattern(user_pattern(pattern))))
            .collect();
        let sets = [NamedSet {
            name: BORING,
            members: SYSTEM_DIR_EXCLUDES.iter().copied().map(Pattern::name).collect(),
        }];
        let context = ScopeContext {
            names: NameComparison {
                case_insensitive,
                fold: name_fold,
            },
            // Search's rules name no volume and no home: the query arrives with `~` expanded.
            volume: "",
            boot_volume: "",
            home: None,
            volumes: &[],
            sets: &sets,
        };
        let compile = |rules: &[Rule]| Scope::compile(rules, &context).map_err(|e| invalid_exclude(e, patterns));

        let user = Self {
            rules: compile(&rules)?,
            user_only: None,
        };
        // The system/build/cache tier, on unless the query turns it off. With it on,
        // the user's rules are also kept alone, to tell which hidden matches only the
        // tier hid.
        if query.exclude_system_dirs == Some(false) {
            return Ok(user);
        }
        rules.push(exclude(rules.len() + 1, Target::Set(BORING.to_string())));
        Ok(Self {
            rules: compile(&rules)?,
            user_only: Some(Box::new(user)),
        })
    }

    /// The user's rules alone, when the system tier is on (see [`Self::user_only`]).
    pub(crate) fn user_only(&self) -> Option<&ExcludeRules> {
        self.user_only.as_deref()
    }

    /// A walked entry an exclusion hides, as a one-match count (whether only the system
    /// tier hid it rides in `in_system_dirs`), or `None` when nothing does. The live
    /// evaluator's verdict; same judgment as [`excludes_walked`](Self::excludes_walked).
    pub fn hidden_walked(&self, path: &str, volume_root: Option<&str>) -> Option<HiddenMatches> {
        if !self.excludes_walked(path, volume_root) {
            return None;
        }
        Some(HiddenMatches::one(match self.user_only() {
            Some(user) if !user.excludes_walked(path, volume_root) => HiddenBy::SystemTierOnly,
            _ => HiddenBy::UserRule,
        }))
    }

    /// Whether anything is excluded at all, so a caller can skip the walk.
    pub fn is_empty(&self) -> bool {
        !self.has_name_rules() && !self.has_path_prefixes()
    }

    /// Whether any path prefix is set, so a caller can skip materializing a path
    /// it would only compare.
    pub(crate) fn has_path_prefixes(&self) -> bool {
        self.rules.has_path_text_rules()
    }

    /// Whether any name rule is set (exact or glob).
    pub(crate) fn has_name_rules(&self) -> bool {
        self.rules.has_name_rules()
    }

    /// Whether one ANCESTOR directory's name is excluded.
    ///
    /// Runs per ancestor per match on the arena's hot path (a one-letter query
    /// asks it ~15 M times), so it doesn't allocate for any real-world name
    /// ([`Scope::name_rule`]).
    pub(crate) fn excludes_dir_name(&self, name: &str) -> bool {
        self.rules.name_rule(name).is_some()
    }

    /// Whether an absolute path sits under an excluded path prefix.
    pub(crate) fn excludes_path(&self, path: &str) -> bool {
        self.rules.path_text_rule(path).is_some()
    }

    /// Whether a walked entry is excluded, judged by its own path.
    ///
    /// The live evaluator. `path` is absolute in the space the walk reports (so
    /// mount-absolute on a share), and every component ABOVE the entry itself is
    /// checked as an ancestor directory name — the same set the arena's ancestor
    /// walk sees, which stops at the volume root. `volume_root` is where that
    /// walk would stop: the mount root for a mount-rooted volume, `None` for the
    /// boot volume, whose paths are already index-rooted.
    ///
    /// ❌ The entry's OWN name is never checked here. Excluding `node_modules`
    /// hides what's inside it, and the arena walk starts at `entry.parent_id` for
    /// exactly that reason; checking the leaf too would drop the folder itself
    /// from the results of a search that named it.
    pub fn excludes_walked(&self, path: &str, volume_root: Option<&str>) -> bool {
        if self.has_path_prefixes() && self.excludes_path(path) {
            return true;
        }
        if !self.has_name_rules() {
            return false;
        }
        let relative = match volume_root {
            Some(root) => path.strip_prefix(root).unwrap_or(path),
            None => path,
        };
        // Cut the leaf off first (it's the candidate, not an ancestor), then walk
        // what's left. Borrowed throughout: this runs per walked entry.
        let Some((ancestors, _leaf)) = relative.rsplit_once('/') else {
            return false;
        };
        ancestors
            .split('/')
            .filter(|component| !component.is_empty())
            .any(|component| self.excludes_dir_name(component))
    }
}

/// What a `!` exclude matches: with a `/` it's a path prefix, with a wildcard a glob
/// over a directory name, and anything else is a plain directory name.
fn user_pattern(pattern: &str) -> Pattern {
    if pattern.contains('/') {
        Pattern::path_text(pattern)
    } else if pattern.contains(['*', '?']) {
        Pattern::name_glob(pattern)
    } else {
        Pattern::name(pattern)
    }
}

fn exclude(line: usize, target: Target) -> Rule {
    Rule {
        line,
        action: Action::Exclude,
        target,
    }
}

/// The query error a rule that won't compile is, naming the exclude it came from.
fn invalid_exclude(error: ScopeError, patterns: &[String]) -> CompileError {
    let reason = error.to_string();
    let (line, reason) = match error {
        ScopeError::GlobTooComplex { line, reason } => (line, reason),
        // A `!` exclude is a raw name or path, so it names no set and no home folder.
        ScopeError::UnknownSet { line, .. } | ScopeError::NoHomeFolder { line } => (line, reason),
    };
    CompileError::InvalidExclude {
        pattern: patterns.get(line - 1).cloned().unwrap_or_default(),
        reason,
    }
}

#[cfg(test)]
mod bench;
#[cfg(test)]
mod equivalence;
#[cfg(test)]
mod old_rules;
#[cfg(test)]
mod tests;
