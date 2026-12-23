//! What a glob compiles into.

use super::*;

// ── glob_to_regex ────────────────────────────────────────────────
//
// The `(?s)` prefix is part of the contract, not decoration: `*` and `?` have to
// reach a filename containing a newline. See `glob_to_regex`'s own docs.

#[test]
fn glob_to_regex_star() {
    assert_eq!(glob_to_regex("*.pdf"), r"(?s)^.*\.pdf$");
}

#[test]
fn glob_to_regex_question() {
    assert_eq!(glob_to_regex("file?.txt"), r"(?s)^file.\.txt$");
}

#[test]
fn glob_to_regex_escapes_metacharacters() {
    assert_eq!(glob_to_regex("a+b(c)"), r"(?s)^a\+b\(c\)$");
}

#[test]
fn glob_to_regex_literal() {
    assert_eq!(glob_to_regex("readme"), "(?s)^readme$");
}

// ── glob_to_regex (property-based) ───────────────────────────────
//
// The output of `glob_to_regex` is fed directly into `regex::Regex::new`
// by the search engine. A glob that escapes incorrectly would either
// panic the regex parser or silently match more than the user intended.
// These properties pin (a) the output is always a syntactically valid
// regex and (b) it matches the user's literal intent when no glob
// metacharacters are present.

mod glob_proptests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        /// For any glob string, the produced regex compiles successfully
        /// and is anchored end-to-end, behind the dot-matches-newline flag.
        #[test]
        fn output_is_valid_anchored_regex(glob in ".*") {
            let pattern = glob_to_regex(&glob);
            prop_assert!(pattern.starts_with("(?s)^"), "regex must start with (?s)^: {}", pattern);
            prop_assert!(pattern.ends_with('$'), "regex must end with $: {}", pattern);
            let compiled = regex::Regex::new(&pattern);
            prop_assert!(
                compiled.is_ok(),
                "regex must compile, got error for glob {:?}: {:?}",
                glob,
                compiled.err()
            );
        }

        /// For globs with no `*` or `?` (after the regex metachar set is
        /// taken into account), the compiled regex matches the original
        /// string literally and nothing else of different content.
        #[test]
        fn literal_globs_match_themselves(
            glob in "[A-Za-z0-9 ._+(){}\\[\\]^$|\\\\]{0,30}"
                .prop_filter("no glob metacharacters", |s: &String| {
                    !s.contains('*') && !s.contains('?')
                })
        ) {
            let pattern = glob_to_regex(&glob);
            let compiled = regex::Regex::new(&pattern).expect("must compile");
            prop_assert!(
                compiled.is_match(&glob),
                "regex {:?} must match its own literal glob {:?}",
                pattern, glob
            );
            // It must not match a string with a different last character.
            // Skip strings ending in `]` or other edge codepoints because
            // appending arbitrary content might collide with grapheme
            // clusters in surprising ways, so prepend instead.
            let modified = format!("X{glob}Y");
            prop_assert!(
                !compiled.is_match(&modified) || modified == glob,
                "regex for literal glob {:?} must not match longer {:?}",
                glob, modified
            );
        }

        /// For globs containing only `*` wildcards interleaved with
        /// literal segments, the compiled regex matches any string
        /// produced by replacing each `*` with the empty string OR an
        /// arbitrary literal segment — a newline included, since filenames
        /// may contain one and `*` means "any characters".
        #[test]
        fn star_matches_arbitrary_content(
            prefix in "[A-Za-z0-9_]{0,5}",
            middle in "[A-Za-z0-9_\n]{0,10}",
            suffix in "[A-Za-z0-9_]{0,5}"
        ) {
            let glob = format!("{prefix}*{suffix}");
            let pattern = glob_to_regex(&glob);
            let compiled = regex::Regex::new(&pattern).expect("must compile");
            let candidate = format!("{prefix}{middle}{suffix}");
            prop_assert!(
                compiled.is_match(&candidate),
                "regex {:?} for glob {:?} must match {:?}",
                pattern, glob, candidate
            );
        }
    }
}
