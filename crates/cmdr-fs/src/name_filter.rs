//! The house name filter: whole-name `*` and `?` patterns, one list to take and one to
//! leave out. Synchronize folders' Filter field and the copy dialog's "Only some files"
//! both speak it, so a pattern means the same thing in both.
//!
//! The field's text (`*.jpg, *.png, !*.tmp`) is split into the two lists by the frontend
//! (`apps/desktop/src/lib/utils/name-filter.ts`). Which entries a filter applies to is each
//! caller's own rule; this module only answers for one name.

use serde::{Deserialize, Serialize};

use crate::name_fold::fold_name;

/// Which names a comparison looks at, or a copy takes: whole-name patterns with `*` and `?` (the Filter
/// field's `*.jpg, !*.tmp`). An empty `include` takes every name; `exclude` wins over it.
// DEFAULT-OK: no filter at all is the state before the user types one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct NameFilter {
    /// Patterns a name must match one of; empty takes every name.
    pub include: Vec<String>,
    /// Patterns that leave a name out.
    pub exclude: Vec<String>,
}

/// [`NameFilter`]'s patterns, folded once: `*` is any run, `?` any one character,
/// case and Unicode form ignored, and `*.*` takes every name (Total Commander's
/// "all files", dot or not). Blank patterns are dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamePatterns {
    include: Vec<Vec<char>>,
    exclude: Vec<Vec<char>>,
}

impl NamePatterns {
    /// Folds `filter`'s patterns, ready to ask per name.
    pub fn of(filter: &NameFilter) -> Self {
        let compile = |patterns: &[String]| -> Vec<Vec<char>> {
            patterns
                .iter()
                .map(|p| p.trim())
                .filter(|p| !p.is_empty())
                .map(|p| if p == "*.*" { "*" } else { p })
                .map(|p| fold_name(p).chars().collect())
                .collect()
        };
        Self {
            include: compile(&filter.include),
            exclude: compile(&filter.exclude),
        }
    }

    /// No pattern at all, so every name is taken.
    pub fn is_empty(&self) -> bool {
        self.include.is_empty() && self.exclude.is_empty()
    }

    /// Whether the filter takes `name`.
    pub fn takes(&self, name: &str) -> bool {
        self.is_empty() || (self.includes(name) && !self.excludes(name))
    }

    /// Whether the taking half takes `name`: no pattern to take takes every name.
    pub(crate) fn includes(&self, name: &str) -> bool {
        self.include.is_empty() || any_matches(&self.include, name)
    }

    /// Whether a pattern leaves `name` out.
    pub(crate) fn excludes(&self, name: &str) -> bool {
        any_matches(&self.exclude, name)
    }
}

/// Whether any of the folded `patterns` matches the whole of `name`.
fn any_matches(patterns: &[Vec<char>], name: &str) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let name: Vec<char> = fold_name(name).chars().collect();
    patterns.iter().any(|pattern| wildcard_match(pattern, &name))
}

/// `*` / `?` matching, linear-ish: backtracks only to the last `*`.
fn wildcard_match(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || c == name[n] => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((star_p, star_n)) => {
                    p = star_p + 1;
                    n = star_n + 1;
                    star = Some((star_p, star_n + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[cfg(test)]
#[path = "name_filter_test.rs"]
mod tests;
