//! A file's MIME type from its name, by the shared-mime-info `globs2` files, and the types it
//! inherits from (`subclasses`).

use std::collections::HashSet;
use std::path::PathBuf;

/// The largest `globs2` or `subclasses` file read. The system's are ~100 KB.
const MAX_DATABASE_BYTES: u64 = 4 * 1024 * 1024;

/// The longest chain of parent types followed, so a looped `subclasses` file ends.
const MAX_TYPE_CHAIN: usize = 16;

/// How a glob matches, in the spec's order of precedence: a literal name beats a plain
/// `*.ext`, which beats any other pattern, whatever their weights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum GlobClass {
    Complex,
    Suffix,
    Literal,
}

/// The MIME type `name` matches in the `mime` folders' `globs2` files (most important folder
/// first), or `None` when no glob does.
///
/// shared-mime-info's order: the class first ([`GlobClass`]), then the highest weight, then the
/// longest pattern (`*.tar.gz` over `*.gz`); a tie keeps the earlier line, the more important
/// folder's. Globs match case-insensitively unless flagged `cs`. A `__NOGLOBS__` line drops a
/// type's globs from every less important folder.
pub(crate) fn mime_type_for_name(mime_dirs: &[PathBuf], name: &str) -> Option<String> {
    let lower = name.to_lowercase();
    let mut best: Option<((GlobClass, u32, usize), String)> = None;
    let mut no_globs: HashSet<String> = HashSet::new();
    for dir in mime_dirs {
        let Some(text) = super::read_capped(&dir.join("globs2"), MAX_DATABASE_BYTES) else {
            continue;
        };
        let mut dropped_here = Vec::new();
        for line in text.lines() {
            if line.starts_with('#') {
                continue;
            }
            let mut fields = line.splitn(4, ':');
            let (Some(weight), Some(mime_type), Some(pattern)) = (fields.next(), fields.next(), fields.next()) else {
                continue;
            };
            if no_globs.contains(mime_type) {
                continue;
            }
            if pattern == "__NOGLOBS__" {
                dropped_here.push(mime_type.to_string());
                continue;
            }
            let case_sensitive = fields
                .next()
                .is_some_and(|flags| flags.split(',').any(|flag| flag == "cs"));
            let (subject, pattern) = if case_sensitive {
                (name, pattern.to_string())
            } else {
                (lower.as_str(), pattern.to_lowercase())
            };
            let Some(class) = glob_matches(&pattern, subject) else {
                continue;
            };
            let key = (class, weight.trim().parse().unwrap_or(50), pattern.chars().count());
            if best.as_ref().is_none_or(|(best_key, _)| key > *best_key) {
                best = Some((key, mime_type.to_string()));
            }
        }
        no_globs.extend(dropped_here);
    }
    best.map(|(_, mime_type)| mime_type)
}

/// `mime_type` and the types it inherits from, most specific first: its `subclasses` parents
/// (breadth first), with `text/plain` under every `text/*` type. `application/octet-stream`,
/// every type's implicit parent, is left out: an app for "any bytes" isn't an answer to which
/// app opens this.
pub(crate) fn type_chain(mime_dirs: &[PathBuf], mime_type: &str) -> Vec<String> {
    let parents: Vec<(String, String)> = mime_dirs
        .iter()
        .filter_map(|dir| super::read_capped(&dir.join("subclasses"), MAX_DATABASE_BYTES))
        .flat_map(|text| {
            text.lines()
                .filter_map(|line| line.split_once(' '))
                .map(|(child, parent)| (child.trim().to_string(), parent.trim().to_string()))
                .collect::<Vec<_>>()
        })
        .collect();
    let mut chain = vec![mime_type.to_string()];
    let mut next = 0;
    while next < chain.len() && chain.len() < MAX_TYPE_CHAIN {
        let current = chain[next].clone();
        next += 1;
        let mut found: Vec<String> = parents
            .iter()
            .filter(|(child, _)| *child == current)
            .map(|(_, parent)| parent.clone())
            .collect();
        if current.starts_with("text/") && current != "text/plain" {
            found.push("text/plain".to_string());
        }
        for parent in found {
            if parent != "application/octet-stream" && !chain.contains(&parent) {
                chain.push(parent);
            }
        }
    }
    chain.truncate(MAX_TYPE_CHAIN);
    chain
}

/// How `pattern` matches `name`, or `None` when it doesn't.
fn glob_matches(pattern: &str, name: &str) -> Option<GlobClass> {
    let wild = |text: &str| text.contains(['*', '?', '[']);
    if !wild(pattern) {
        return (pattern == name).then_some(GlobClass::Literal);
    }
    if let Some(suffix) = pattern.strip_prefix('*')
        && !wild(suffix)
    {
        return name.ends_with(suffix).then_some(GlobClass::Suffix);
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let name: Vec<char> = name.chars().collect();
    fnmatch(&pattern, &name).then_some(GlobClass::Complex)
}

/// `fnmatch(3)` without flags: `*`, `?`, and bracket sets with `!` or `^` negation and ranges.
fn fnmatch(pattern: &[char], name: &[char]) -> bool {
    let Some((&first, rest)) = pattern.split_first() else {
        return name.is_empty();
    };
    match first {
        '*' => (0..=name.len()).any(|skip| fnmatch(rest, &name[skip..])),
        '?' => !name.is_empty() && fnmatch(rest, &name[1..]),
        '[' => {
            let Some((&c, name_rest)) = name.split_first() else {
                return false;
            };
            match bracket(rest, c) {
                Some((true, after)) => fnmatch(after, name_rest),
                Some((false, _)) => false,
                // No closing `]`: the `[` is a plain character.
                None => c == '[' && fnmatch(rest, name_rest),
            }
        }
        _ => name.first() == Some(&first) && fnmatch(rest, &name[1..]),
    }
}

/// Whether `c` is in the bracket set `set` starts (just past the `[`), and what follows the
/// closing `]`. `None`: the set never closes.
fn bracket(set: &[char], c: char) -> Option<(bool, &[char])> {
    let (negated, mut i) = match set.first() {
        Some('!' | '^') => (true, 1),
        _ => (false, 0),
    };
    let mut matched = false;
    let mut first = true;
    while i < set.len() {
        let low = set[i];
        if low == ']' && !first {
            return Some((matched != negated, &set[i + 1..]));
        }
        first = false;
        if set.get(i + 1) == Some(&'-') && set.get(i + 2).is_some_and(|high| *high != ']') {
            matched |= (low..=set[i + 2]).contains(&c);
            i += 3;
        } else {
            matched |= low == c;
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnmatch_reads_stars_marks_and_sets() {
        let m = |pattern: &str, name: &str| glob_matches(pattern, name).is_some();
        assert!(m("*.[1-9]", "ls.1"));
        assert!(!m("*.[1-9]", "ls.0"));
        assert!(m("README*", "README.md"));
        assert!(m("*.anim[1-9j]", "a.animj"));
        assert!(m("[!a]bc", "xbc"));
        assert!(!m("[!a]bc", "abc"));
        assert!(m("a?c", "abc"));
        assert!(m("[]]x", "]x"));
        assert!(m("[x", "[x"));
    }

    #[test]
    fn a_literal_beats_a_suffix_which_beats_any_other_pattern() {
        assert_eq!(glob_matches("Makefile", "Makefile"), Some(GlobClass::Literal));
        assert_eq!(glob_matches("*.c", "a.c"), Some(GlobClass::Suffix));
        assert_eq!(glob_matches("*.[ch]", "a.c"), Some(GlobClass::Complex));
        assert!(GlobClass::Literal > GlobClass::Suffix && GlobClass::Suffix > GlobClass::Complex);
    }
}
