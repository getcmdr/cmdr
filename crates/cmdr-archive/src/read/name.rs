//! Entry-name sanitization: the Zip Slip guarantee.
//!
//! Zip entry names are attacker-controlled and, per the format, can be any
//! bytes: `..` traversal, absolute paths, Windows `\` separators, drive
//! letters. Left as-is they'd let a malicious archive reference a path OUTSIDE
//! the archive root (Zip Slip, <https://snyk.io/research/zip-slip-vulnerability>).
//!
//! [`sanitize_entry_name`] normalizes every raw name into a safe inner path and
//! is the single choke point every entry passes through before it enters the
//! index. Its guarantee: **no [`SanitizedName::Accepted`] path, joined under any
//! root, escapes that root.** We enforce it at the index layer (not only at
//! extraction time) so an escaping path never even becomes a browsable entry —
//! defense in depth.
//!
//! Rules:
//! - `\` is normalized to `/` (Windows-authored archives).
//! - Empty and `.` path components are dropped, so leading, trailing, and
//!   doubled slashes collapse.
//! - Absolute paths are **clamped to the root** (leading slashes stripped), not
//!   rejected: the entry stays visible and can't escape. This matches `unzip`'s
//!   behavior for `/`-prefixed names.
//! - A `..` component is **quarantined** (rejected): unlike an absolute path, it
//!   can't be safely clamped to a single in-root location, so the whole entry is
//!   dropped rather than guessed at.
//! - A name that normalizes to nothing (`/`, `.`, ``) is quarantined as empty.
//! - A name with more than [`MAX_COMPONENT_DEPTH`] path components is quarantined
//!   as a depth bomb (see the constant's docs), and so is one longer than
//!   [`MAX_ENTRY_PATH_BYTES`].

use std::borrow::Cow;
use std::ops::Range;

/// Maximum number of path components (nesting depth) an accepted entry may have.
///
/// The synthetic-tree builder materializes one node per ancestor prefix of every
/// entry, so a single entry named `a/a/a/…` with N components costs O(N) nodes
/// whose path strings sum to O(N²) bytes. Even a zip, whose name field is a `u16`,
/// fits N ≈ 32k in a 64 KB name — ~1 GB of ancestor strings from one entry, a
/// browse-time memory-amplification DoS. Capping the depth kills that quadratic
/// blowup at its source (the per-entry axis; the node and path-byte totals in
/// `raw.rs` cover the many-entries axis).
///
/// 256 is an order of magnitude beyond any real archive's nesting (real trees
/// rarely pass ~40 deep), so a deeper entry is hostile, not legitimate — it's
/// quarantined, leaving the rest of the archive browsable.
pub const MAX_COMPONENT_DEPTH: usize = 256;

/// The longest raw name, in bytes, an accepted entry may have. A zip can't hold
/// a longer one (its name field is a `u16`), but a tar's long-name records, a
/// 7z header, and a RAR 5 header can, and each folder in it holds its own path,
/// so length multiplies by depth. A longer entry is quarantined, leaving the rest
/// of the archive browsable.
///
/// 65,535 bytes is every path a zip can hold, so Compress refuses exactly what a
/// zip would, and is 16 times Linux's `PATH_MAX` (4,096) and 64 times macOS's
/// (1,024), so what it leaves out couldn't be extracted at its own path anyway.
pub(super) const MAX_ENTRY_PATH_BYTES: usize = u16::MAX as usize;

/// The result of sanitizing one raw entry name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SanitizedName {
    /// A safe inner path: `/`-separated, no leading or trailing slash, no `.`
    /// or `..` components, never empty. Safe to join under any root.
    Accepted(String),
    /// The name can't be safely placed inside the archive root and is dropped.
    Quarantined(QuarantineReason),
}

/// Why a raw entry name was quarantined.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuarantineReason {
    /// The name contains a `..` component (parent-directory traversal).
    ParentTraversal,
    /// The name normalizes to nothing (e.g. `/`, `.`, or empty).
    Empty,
    /// The name nests deeper than [`MAX_COMPONENT_DEPTH`] components (a depth
    /// bomb — see that constant).
    TooDeep,
    /// The name is longer than an archive's entry may be here (64 KiB).
    TooLong,
}

/// Normalizes a raw zip entry name into a safe inner path. See the module docs
/// for the full rule set and the safety guarantee.
pub fn sanitize_entry_name(raw: &str) -> SanitizedName {
    if raw.len() > MAX_ENTRY_PATH_BYTES {
        return SanitizedName::Quarantined(QuarantineReason::TooLong);
    }
    // One allocation: the kept components never outgrow the raw name.
    let mut inner = String::with_capacity(raw.len());
    let verdict = walk_components(raw, MAX_COMPONENT_DEPTH, |component| {
        if !inner.is_empty() {
            inner.push('/');
        }
        inner.push_str(component);
    });
    match verdict {
        Ok(()) => SanitizedName::Accepted(inner),
        Err(reason) => SanitizedName::Quarantined(reason),
    }
}

/// `raw` as a path to compare with one the tree shows: [`sanitize_entry_name`]'s
/// path for every name it accepts, and the same cleaning for one it refuses, `..`
/// kept as a component, so an edit of a folder finds what's stored beneath it
/// whichever way it's spelled. ❌ Never a path to place or extract an entry at:
/// this one can climb.
pub(crate) fn cleaned_entry_name(raw: &str) -> Cow<'_, str> {
    let trimmed = raw.trim_end_matches('/');
    let is_clean = !trimmed.contains('\\') && trimmed.split('/').all(|part| !matches!(part, "" | "."));
    if is_clean {
        return Cow::Borrowed(trimmed);
    }
    Cow::Owned(kept_parts(raw).map(|range| &raw[range]).collect::<Vec<_>>().join("/"))
}

/// Where each part of `raw` that [`cleaned_entry_name`] keeps sits in it.
fn kept_parts(raw: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = 0;
    raw.split(['/', '\\'])
        .map(move |part| {
            let range = start..start + part.len();
            start = range.end + 1;
            range
        })
        .filter(|range| !matches!(&raw[range.clone()], "" | "."))
}

/// The stored name `raw` of an entry at or under `from`, as it reads once `from`
/// is renamed to `to`. Only the parts that differ change: the separators and the
/// rest stay as stored, so two spellings of one path stay two names.
pub(crate) fn renamed_entry_name(raw: &str, from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').collect();
    let to: Vec<&str> = to.split('/').collect();
    let same = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
    let same = same.min(from.len() - 1).min(to.len() - 1);
    let mut parts = kept_parts(raw).skip(same).take(from.len() - same);
    let Some(first) = parts.next() else {
        return to.join("/");
    };
    let end = parts.last().map_or(first.end, |last| last.end);
    format!("{}{}{}", &raw[..first.start], to[same..].join("/"), &raw[end..])
}

/// The sanitizer's whole decision: calls `keep` with each component `raw`
/// keeps, in order, and says whether the name is accepted. Joined with `/`, the
/// kept components are the accepted path.
///
/// It allocates nothing and scans bytes by hand, which is what lets a Kani proof
/// cover every name up to its bound (`name/proofs.rs`): `str::split` and any
/// `Vec` or `String` put the same proof out of reach at four bytes. A `..`
/// quarantines on sight, so it wins over a depth bomb it follows. `max_depth` is
/// [`MAX_COMPONENT_DEPTH`] in the app and small in the proof, so the cap is
/// covered too.
fn walk_components<'a>(raw: &'a str, max_depth: usize, mut keep: impl FnMut(&'a str)) -> Result<(), QuarantineReason> {
    let bytes = raw.as_bytes();
    let mut depth = 0;
    let mut start = 0;
    for end in 0..=bytes.len() {
        // Windows-authored archives use `\` as the separator. Both are ASCII, which
        // never occurs inside a multi-byte UTF-8 char, so every cut is a char
        // boundary.
        if end < bytes.len() && !matches!(bytes[end], b'/' | b'\\') {
            continue;
        }
        let component = &raw[start..end];
        start = end + 1;
        match component {
            // Empty (leading/trailing/doubled slash) and `.` carry no path
            // information, so they drop. Dropping a leading empty component is
            // exactly what clamps an absolute path to the root.
            "" | "." => {}
            // Traversal can't be safely clamped to one in-root location.
            ".." => return Err(QuarantineReason::ParentTraversal),
            other => {
                depth += 1;
                keep(other);
            }
        }
    }
    if depth == 0 {
        return Err(QuarantineReason::Empty);
    }
    // Cap nesting depth to defuse the ancestor-materialization bomb (see
    // MAX_COMPONENT_DEPTH). Checked here, the single choke point, so a depth
    // bomb never reaches the tree builder.
    if depth > max_depth {
        return Err(QuarantineReason::TooDeep);
    }
    Ok(())
}

#[cfg(kani)]
mod proofs;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Component, Path};

    fn accepted(raw: &str) -> String {
        match sanitize_entry_name(raw) {
            SanitizedName::Accepted(p) => p,
            other => panic!("expected Accepted for {raw:?}, got {other:?}"),
        }
    }

    #[test]
    fn plain_relative_names_pass_through() {
        assert_eq!(accepted("readme.txt"), "readme.txt");
        assert_eq!(accepted("dir/sub/file.txt"), "dir/sub/file.txt");
    }

    #[test]
    fn trailing_and_doubled_slashes_collapse() {
        // A directory entry keeps its path; the trailing slash is dropped.
        assert_eq!(accepted("dir/"), "dir");
        assert_eq!(accepted("a//b///c"), "a/b/c");
    }

    #[test]
    fn backslashes_normalize_to_forward_slashes() {
        assert_eq!(accepted("dir\\sub\\file.txt"), "dir/sub/file.txt");
    }

    #[test]
    fn absolute_paths_are_clamped_to_root() {
        // Leading slash stripped, entry stays visible inside the archive root.
        assert_eq!(accepted("/etc/passwd"), "etc/passwd");
        assert_eq!(accepted("\\Windows\\system32"), "Windows/system32");
    }

    #[test]
    fn double_dot_components_are_quarantined() {
        // Pre-fix this would have passed a traversal name straight through.
        assert_eq!(
            sanitize_entry_name("../evil.txt"),
            SanitizedName::Quarantined(QuarantineReason::ParentTraversal)
        );
        assert_eq!(
            sanitize_entry_name("a/../../b"),
            SanitizedName::Quarantined(QuarantineReason::ParentTraversal)
        );
        assert_eq!(
            sanitize_entry_name("dir\\..\\..\\evil"),
            SanitizedName::Quarantined(QuarantineReason::ParentTraversal)
        );
    }

    #[test]
    fn name_at_the_depth_cap_is_accepted() {
        // Exactly MAX_COMPONENT_DEPTH components is still fine.
        let name = vec!["a"; MAX_COMPONENT_DEPTH].join("/");
        assert_eq!(accepted(&name), name);
    }

    #[test]
    fn name_beyond_the_depth_cap_is_quarantined() {
        // One component past the cap is a depth bomb.
        let name = vec!["a"; MAX_COMPONENT_DEPTH + 1].join("/");
        assert_eq!(
            sanitize_entry_name(&name),
            SanitizedName::Quarantined(QuarantineReason::TooDeep)
        );
    }

    #[test]
    fn name_length_is_capped_in_bytes() {
        let name = "n".repeat(MAX_ENTRY_PATH_BYTES);
        assert_eq!(accepted(&name), name);
        assert_eq!(
            sanitize_entry_name(&format!("{name}n")),
            SanitizedName::Quarantined(QuarantineReason::TooLong)
        );
    }

    #[test]
    fn traversal_wins_over_a_depth_bomb_it_follows() {
        let name = format!("{}/..", vec!["a"; MAX_COMPONENT_DEPTH + 1].join("/"));
        assert_eq!(
            sanitize_entry_name(&name),
            SanitizedName::Quarantined(QuarantineReason::ParentTraversal)
        );
    }

    #[test]
    fn non_ascii_names_split_only_on_separators() {
        assert_eq!(accepted("répertoire\\fichier.txt"), "répertoire/fichier.txt");
        assert_eq!(accepted("/日本/./語"), "日本/語");
    }

    #[test]
    fn dot_and_empty_names_are_quarantined_as_empty() {
        assert_eq!(
            sanitize_entry_name("/"),
            SanitizedName::Quarantined(QuarantineReason::Empty)
        );
        assert_eq!(
            sanitize_entry_name("."),
            SanitizedName::Quarantined(QuarantineReason::Empty)
        );
        assert_eq!(
            sanitize_entry_name(""),
            SanitizedName::Quarantined(QuarantineReason::Empty)
        );
    }

    #[test]
    fn double_dot_only_matches_whole_component() {
        // `..foo` and `foo..` are legitimate filenames, not traversal.
        assert_eq!(accepted("..foo"), "..foo");
        assert_eq!(accepted("foo..bar"), "foo..bar");
        assert_eq!(accepted("dir/..foo/x"), "dir/..foo/x");
    }

    /// The core Zip Slip invariant: every accepted path, joined under an
    /// arbitrary root, resolves to a location strictly inside that root. We
    /// assert it structurally — no `ParentDir` / `RootDir` / `Prefix`
    /// components survive — which holds regardless of the root.
    #[test]
    fn accepted_paths_never_escape_the_root() {
        let hostile = [
            "/etc/passwd",
            "\\\\server\\share\\file",
            "a/b/c",
            "dir\\sub\\file.txt",
            "..foo/bar",
            "/////deep",
        ];
        for raw in hostile {
            if let SanitizedName::Accepted(inner) = sanitize_entry_name(raw) {
                let joined = Path::new("/archive/root").join(&inner);
                for comp in joined.components() {
                    assert!(
                        matches!(comp, Component::Normal(_) | Component::RootDir),
                        "accepted path {inner:?} (from {raw:?}) produced unsafe component {comp:?}"
                    );
                }
                // And the inner path itself is relative with no traversal.
                assert!(!inner.starts_with('/'), "inner {inner:?} is absolute");
                assert!(
                    !inner.split('/').any(|c| c == ".." || c.is_empty()),
                    "inner {inner:?} has an unsafe component"
                );
            }
        }
    }

    /// An edit finds an entry by the path the tree shows, so for every name the
    /// tree takes, both cleanings answer the same path.
    #[test]
    fn a_cleaned_name_is_the_sanitized_one_and_keeps_what_climbs() {
        let symbols = ["a", ".", "/", "\\", "é"];
        let mut names = vec![String::new()];
        for _ in 0..5 {
            let longer: Vec<String> = names
                .iter()
                .flat_map(|name| symbols.iter().map(move |symbol| format!("{name}{symbol}")))
                .collect();
            names.extend(longer);
            names.sort();
            names.dedup();
        }
        for name in names {
            match sanitize_entry_name(&name) {
                SanitizedName::Accepted(path) => assert_eq!(cleaned_entry_name(&name), path, "{name:?}"),
                SanitizedName::Quarantined(QuarantineReason::Empty) => {
                    assert_eq!(cleaned_entry_name(&name), "", "{name:?}");
                }
                SanitizedName::Quarantined(_) => {
                    let cleaned = cleaned_entry_name(&name);
                    assert!(cleaned.split('/').any(|part| part == ".."), "{name:?}");
                    assert_eq!(cleaned_entry_name(&cleaned), cleaned, "{name:?}");
                }
            }
        }
    }

    #[test]
    fn a_renamed_name_keeps_the_rest_as_stored() {
        for (raw, from, to, renamed) in [
            ("a.txt", "a.txt", "b.txt", "b.txt"),
            (r"dir\a.txt", "dir/a.txt", "dir/b.txt", r"dir\b.txt"),
            (r".\dir\\a.txt", "dir/a.txt", "dir/b.txt", r".\dir\\b.txt"),
            (r"dir\sub/", "dir", "new", r"new\sub/"),
            ("dir/", "dir", "new", "new/"),
            (r"dir\..\x", "dir", "new", r"new\..\x"),
            // A move to another folder, and one up or down the same path.
            (r"a\b\c", "a/b", "x/y/z", r"x/y/z\c"),
            (r"a\b", "a/b", "a", "a"),
            (r"a\b", "a", "a/c", r"a/c\b"),
            // The same name changes nothing.
            (r"dir\a.txt", "dir/a.txt", "dir/a.txt", r"dir\a.txt"),
        ] {
            assert_eq!(renamed_entry_name(raw, from, to), renamed, "{raw}: {from} to {to}");
        }
    }
}
