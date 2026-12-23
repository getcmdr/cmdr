//! Search excludes exactly what it did before its matching moved to `cmdr-scope`.
//!
//! Every question the two evaluators ask, put to [`ExcludeRules`] and to the rules as they were
//! (`old_rules.rs`), over names and excludes picked to sit on the edges: case, Unicode forms,
//! wildcards, newlines, over-long names, empty text, and prefixes that end mid-name.

use proptest::prelude::*;

use super::old_rules::OldExcludeRules;
use super::tests::query;
use super::*;
use crate::arena::{ARENA_ROOT_ID, ArenaBuilder, SearchIndex, reconstruct_path_from_index};
use crate::context::SearchContext;
use crate::engine::{ResolvedScope, search_ranked};
use crate::name_rules::NameRules;
use crate::ranking::ImportanceWeights;

const PLATFORMS: [NameRules; 3] = [NameRules::MACOS, NameRules::LINUX, NameRules::WINDOWS];

/// Names that meet the excludes below, or only just miss them.
const NAMES: &[&str] = &[
    "node_modules",
    "Node_Modules",
    "node_modules2",
    "Caches",
    "caches",
    "Saved Application State",
    "caf\u{e9}",
    "cafe\u{301}",
    "CAF\u{c9}",
    "Stra\u{df}e",
    "STRASSE",
    "\u{39f}\u{394}\u{39f}\u{3a3}",
    "\u{3bf}\u{3b4}\u{3bf}\u{3c2}",
    "\u{3bf}\u{3b4}\u{3bf}\u{3c3}",
    "\u{212a}elvin",
    "kelvin",
    "\u{130}zmir",
    "Thing.bundle",
    "thing.BUNDLE",
    "line\nbreak.bundle",
    "a[b]",
    "!a",
    "#a",
    "@boring",
    "a\\b",
    "~",
    "a",
    "ab",
    " a ",
];

/// Excludes as a query carries them: `parse_scope` has cut the `!` and expanded `~`.
const EXCLUDES: &[&str] = &[
    "",
    "/",
    "*",
    "?",
    "**",
    "a?",
    "*.bundle",
    "*.BUNDLE",
    "caf*",
    "caf\u{e9}*",
    "cafe\u{301}?",
    "\u{3bf}\u{3b4}\u{3bf}\u{3c3}",
    "\u{3bf}\u{3b4}\u{3bf}\u{3c3}*",
    "k*",
    "/a",
    "/A",
    "/a/",
    "/Volumes/a",
    "/a/*",
    "/caf\u{e9}",
    "a/b",
    "**/a",
    "[a]",
];

fn a_name() -> impl Strategy<Value = String> {
    prop_oneof![
        6 => prop::sample::select(NAMES).prop_map(str::to_string),
        2 => "[aAbB.é*?\\[\\]\n]{0,4}",
        1 => (250_usize..260).prop_map(|len| "X".repeat(len)),
    ]
}

fn an_exclude() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => prop::sample::select(EXCLUDES).prop_map(str::to_string),
        3 => a_name(),
        1 => "[aAb.é*?/\\[\\]\\\\!#@~ \n]{0,5}",
        1 => a_path(),
    ]
}

fn a_path() -> impl Strategy<Value = String> {
    prop::collection::vec(a_name(), 0..5).prop_map(|names| format!("/{}", names.join("/")))
}

/// A query's own excludes, and the tier in each of the three ways a query says it.
fn a_query() -> impl Strategy<Value = SearchQuery> {
    (
        prop::option::of(prop::collection::vec(an_exclude(), 0..5)),
        prop::option::of(any::<bool>()),
    )
        .prop_map(|(exclude_dir_names, exclude_system_dirs)| SearchQuery {
            exclude_dir_names,
            exclude_system_dirs,
            ..query()
        })
}

/// Both rule sets, for one query.
fn both(query: &SearchQuery, case_insensitive: bool, fold: NameFold) -> (ExcludeRules, OldExcludeRules) {
    (
        ExcludeRules::from_query(query, case_insensitive, fold).expect("the excludes compile"),
        OldExcludeRules::from_query(query, case_insensitive, fold).expect("the excludes compiled"),
    )
}

/// Every question the evaluators ask, on one name and one path.
fn assert_same(new: &ExcludeRules, old: &OldExcludeRules, name: &str, path: &str, what: &str) {
    assert_eq!(new.is_empty(), old.is_empty(), "is_empty, {what}");
    assert_eq!(new.has_name_rules(), old.has_name_rules(), "has_name_rules, {what}");
    assert_eq!(
        new.has_path_prefixes(),
        old.has_path_prefixes(),
        "has_path_prefixes, {what}"
    );
    assert_eq!(
        new.excludes_dir_name(name),
        old.excludes_dir_name(name),
        "{name:?}, {what}"
    );
    assert_eq!(new.excludes_path(path), old.excludes_path(path), "{path:?}, {what}");
    for root in [None, Some("/Volumes/a"), Some("/a"), Some("/")] {
        assert_eq!(
            new.excludes_walked(path, root),
            old.excludes_walked(path, root),
            "{path:?} under {root:?}, {what}"
        );
        assert_eq!(
            new.hidden_walked(path, root),
            old.hidden_walked(path, root),
            "why {path:?} is hidden under {root:?}, {what}"
        );
    }
}

#[test]
fn every_exclude_judges_every_name_as_before() {
    for platform in PLATFORMS {
        for case_insensitive in [true, false] {
            for tier in [None, Some(false)] {
                for exclude in EXCLUDES.iter().chain(NAMES).chain(SYSTEM_DIR_EXCLUDES) {
                    let query = SearchQuery {
                        exclude_dir_names: Some(vec![exclude.to_string()]),
                        exclude_system_dirs: tier,
                        ..query()
                    };
                    let (new, old) = both(&query, case_insensitive, platform.fold);
                    let what = format!("!{exclude:?}, tier {tier:?}, {platform:?}, folding case: {case_insensitive}");
                    for name in NAMES.iter().chain(SYSTEM_DIR_EXCLUDES) {
                        assert_same(&new, &old, name, &format!("/a/{name}/leaf"), &what);
                    }
                }
            }
        }
    }
}

#[test]
fn an_exclude_too_big_to_compile_is_refused_with_the_same_words() {
    let query = SearchQuery {
        exclude_dir_names: Some(vec!["fine".to_string(), format!("{}*", "x".repeat(500_000))]),
        ..query()
    };
    let fold = NameRules::MACOS.fold;
    let new = ExcludeRules::from_query(&query, true, fold).expect_err("too big");
    let old = OldExcludeRules::from_query(&query, true, fold).expect_err("too big");
    assert_eq!(format!("{new:?}"), format!("{old:?}"));
}

/// An arena holding one folder per name in `tree`, nested as the numbers say, each with a file of
/// its own name: a search returns one row per path, so two alike would merge.
fn arena_of_names(tree: &[(String, usize)]) -> SearchIndex {
    let mut arena = ArenaBuilder::with_capacity(tree.len() * 2 + 1, 1_024);
    arena.push(ARENA_ROOT_ID, 0, "", true, None, None);
    let mut folders = vec![ARENA_ROOT_ID];
    for (at, (name, parent)) in tree.iter().enumerate() {
        let id = ARENA_ROOT_ID + 1 + 2 * at as i64;
        let parent = folders[parent % folders.len()];
        arena.push(id, parent, name, true, None, Some(1));
        arena.push(id + 1, id, &format!("leaf-{at}"), false, Some(1), Some(1));
        folders.push(id);
    }
    arena.finish(1)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(3_000))]

    #[test]
    fn any_query_excludes_what_it_did(
        query in a_query(),
        name in a_name(),
        path in a_path(),
        platform in prop::sample::select(&PLATFORMS[..]),
        case_insensitive in any::<bool>(),
    ) {
        let (new, old) = both(&query, case_insensitive, platform.fold);
        assert_same(&new, &old, &name, &path, &format!("{query:?}"));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// The arena scan too: the rows a whole search returns, and both of its hidden counts, are what
    /// the old rules say of each row's own path.
    #[test]
    fn a_search_returns_the_rows_it_did(
        excludes in a_query(),
        tree in prop::collection::vec((a_name().prop_filter("a file has a name", |n| !n.is_empty()), any::<usize>()), 1..12),
        platform in prop::sample::select(&PLATFORMS[..]),
        case_insensitive in any::<bool>(),
        mount in prop::sample::select(&["", "/Volumes/a"][..]),
    ) {
        let index = arena_of_names(&tree);
        let query = SearchQuery {
            name_pattern: None,
            is_directory: Some(false),
            case_sensitive: Some(!case_insensitive),
            limit: 1_000,
            ..excludes
        };
        let weights = ImportanceWeights::empty();
        let context = SearchContext { rules: platform, home_dir: None, weights: &weights };
        let found = search_ranked(&index, &query, &ResolvedScope::Whole, &context, mount, None).expect("the search runs");

        let old = OldExcludeRules::from_query(&query, case_insensitive, platform.fold).expect("the excludes compiled");
        let mut kept = Vec::new();
        let mut hidden = HiddenMatches::default();
        for row in (0..index.len()).filter(|&row| !index.is_directory(row)) {
            let path = format!("{mount}{}", reconstruct_path_from_index(&index, index.id(row)));
            match old.hidden_walked(&path, (!mount.is_empty()).then_some(mount)) {
                Some(one) => hidden.merge(one),
                None => kept.push(path),
            }
        }
        let mut paths: Vec<String> = found.entries.into_iter().map(|entry| entry.path).collect();
        paths.sort();
        kept.sort();
        prop_assert_eq!(paths, kept);
        prop_assert_eq!(found.hidden, hidden);
    }
}
