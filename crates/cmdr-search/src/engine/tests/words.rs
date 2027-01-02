//! A words query over the arena: what it finds, in what order, and that it's the same
//! answer an entry's own path gives, which is what a walk judges by.

use proptest::prelude::*;

use super::*;
use crate::NameRules;
use crate::arena::{FixtureRow, arena_of};
use crate::matcher::{Candidate, CompiledQuery, Evaluator};
use crate::types::PatternType;

const HOME: &str = "/Users/test_user";

fn asking(text: &str, pattern_type: PatternType) -> SearchQuery {
    SearchQuery {
        name_pattern: Some(text.to_string()),
        pattern_type,
        min_size: None,
        max_size: None,
        modified_after: None,
        modified_before: None,
        is_directory: None,
        include_paths: None,
        exclude_dir_names: None,
        include_path_ids: None,
        tags: Vec::new(),
        count_only: false,
        skip_index: false,
        limit: 1_000,
        case_sensitive: None,
        exclude_system_dirs: Some(false),
        sort_by: None,
    }
}

/// An arena holding `paths` and every folder above them. A path ending in `/` is a folder;
/// each row is a second newer than the one before.
fn arena_with(paths: &[&str]) -> SearchIndex {
    let mut rows: Vec<(i64, i64, String, bool)> = vec![(1, 0, String::new(), true)];
    let mut ids: HashMap<String, i64> = HashMap::from([(String::new(), 1)]);
    for path in paths {
        let (path, is_folder) = path.strip_suffix('/').map_or((*path, false), |path| (path, true));
        let names: Vec<&str> = path.split('/').skip(1).collect();
        for depth in 1..=names.len() {
            let full = format!("/{}", names[..depth].join("/"));
            if ids.contains_key(&full) {
                continue;
            }
            let parent = match depth {
                1 => 1,
                _ => ids[&format!("/{}", names[..depth - 1].join("/"))],
            };
            let id = rows.len() as i64 + 1;
            rows.push((
                id,
                parent,
                names[depth - 1].to_string(),
                depth < names.len() || is_folder,
            ));
            ids.insert(full, id);
        }
    }
    let rows: Vec<FixtureRow<'_>> = rows
        .iter()
        .map(|(id, parent, name, is_folder)| (*id, *parent, name.as_str(), *is_folder, None, Some(*id as u64)))
        .collect();
    arena_of(&rows, 1)
}

fn found_under(index: &SearchIndex, query: &SearchQuery, root: &str, rules: NameRules) -> Vec<String> {
    let weights = ImportanceWeights::empty();
    let ctx = SearchContext {
        rules,
        home_dir: Some(HOME),
        weights: &weights,
    };
    let ranked = search_ranked(index, query, &ResolvedScope::Whole, &ctx, root, None).unwrap();
    assert_eq!(ranked.total_count as usize, ranked.entries.len());
    ranked.entries.into_iter().map(|entry| entry.path).collect()
}

/// The paths a words query finds on a Mac's own disk, best first.
fn found(paths: &[&str], text: &str) -> Vec<String> {
    found_under(
        &arena_with(paths),
        &asking(text, PatternType::Words),
        "",
        NameRules::MACOS,
    )
}

#[test]
fn words_match_in_any_order_over_the_name_and_its_folders() {
    let paths = [
        "/Users/test_user/projects/app1/package.json",
        "/Users/test_user/projects/app1/readme.md",
        "/Users/test_user/projects/app2/package.json",
    ];
    for text in ["app1 package", "package app1", "app1/package", "APP1/Package.json"] {
        assert_eq!(found(&paths, text), [paths[0]], "{text:?}");
    }
    // The readme and the package are both under app1, but name none of it themselves.
    assert_eq!(found(&paths, "app1"), ["/Users/test_user/projects/app1"]);
    assert_eq!(found(&paths, "app1 projects"), ["/Users/test_user/projects/app1"]);
    assert_eq!(found(&paths, "app1 missing"), Vec::<String>::new());
}

#[test]
fn a_phrase_stays_in_one_name() {
    let paths = [
        "/a/holiday photos 2024.zip",
        "/a/photos holiday.zip",
        "/holiday/photos.zip",
    ];
    assert_eq!(found(&paths, "\"holiday photos\""), [paths[0]]);
    assert_eq!(found(&paths, "\"holiday photos"), [paths[0]]);
    assert_eq!(found(&paths, "holiday photos"), paths);
}

#[test]
fn home_reads_as_the_rows_show_it() {
    let paths = [
        "/Users/test_user/app1/notes.txt",
        "/Users/Shared/app1/notes.txt",
        "/Users/test_userid/app1/notes.txt",
    ];
    assert_eq!(found(&paths, "~ notes"), [paths[0]]);
    assert_eq!(found(&paths, "/Users/test_user/app1/notes"), [paths[0]]);
    assert_eq!(found(&paths, "Users notes"), [paths[2], paths[1]]);
    assert_eq!(found(&paths, "test_user notes"), [paths[2]]);
    // The home folder's own row still goes by its name.
    assert_eq!(
        found(&paths, "test_user Users"),
        ["/Users/test_userid", "/Users/test_user"]
    );
}

#[test]
fn a_drives_root_counts_among_the_folders() {
    let index = arena_with(&["/sub/report.pdf"]);
    let words = |text| {
        found_under(
            &index,
            &asking(text, PatternType::Words),
            "/Volumes/testshare",
            NameRules::MACOS,
        )
    };
    assert_eq!(words("testshare report"), ["/Volumes/testshare/sub/report.pdf"]);
    assert_eq!(words("volumes sub"), ["/Volumes/testshare/sub"]);

    // A drive mounted inside home shows `~` too.
    let inside_home = |text| {
        found_under(
            &index,
            &asking(text, PatternType::Words),
            "/Users/test_user/mnt",
            NameRules::MACOS,
        )
    };
    assert_eq!(inside_home("~ mnt report").len(), 1);
    assert!(inside_home("Users report").is_empty());
}

#[test]
fn the_best_match_comes_first() {
    // Newest last, so within a level the later ones lead, and no level can lean on dates.
    let paths = [
        "/a/app package",
        "/a/app package.json",
        "/a/my app package",
        "/a/package of app",
        "/app/package.json",
    ];
    assert_eq!(found(&paths, "app package"), paths);
    assert_eq!(found(&paths, "App  package").len(), 5);
}

#[test]
fn wildcards_and_regexes_are_the_patterns_they_were() {
    let paths = ["/a/report.pdf", "/pdf/report.txt", "/a/my report.pdf", "/a/rep"];
    let index = arena_with(&paths);
    for text in ["*.pdf", "rep*", "rep?rt.pdf", "a *.pdf"] {
        assert_eq!(
            found_under(&index, &asking(text, PatternType::Words), "", NameRules::MACOS),
            found_under(&index, &asking(text, PatternType::Glob), "", NameRules::MACOS),
            "{text:?}"
        );
    }
}

#[test]
fn one_word_finds_exactly_what_plain_text_found() {
    let paths = [
        "/report/report",
        "/a/Report.pdf",
        "/a/my report.pdf",
        "/report/notes.txt",
        "/a/reports/",
    ];
    let index = arena_with(&paths);
    for rules in [NameRules::MACOS, NameRules::LINUX, NameRules::WINDOWS] {
        for text in ["report", "Report", "o", ".pdf", "~"] {
            let words = found_under(&index, &asking(text, PatternType::Words), "", rules);
            let glob = found_under(&index, &asking(text, PatternType::Glob), "", rules);
            assert_eq!(words, glob, "{text:?}");
            // A quoted phrase too, which is how quick find (⌘⇧F) sends what's typed.
            let quoted = asking(&format!("\"{text}\""), PatternType::Words);
            assert_eq!(found_under(&index, &quoted, "", rules), glob, "quoted {text:?}");
        }
    }
}

/// Text and names out of whatever reads specially somewhere: quotation marks, separators, spaces,
/// both normal forms, letters whose case folds oddly, a newline, and regex syntax.
fn odd_text(most: usize) -> impl Strategy<Value = String> {
    let piece = prop::sample::select(vec![
        "a",
        "A",
        "b",
        "\"",
        "\"\"",
        "/",
        "\\",
        " ",
        "  ",
        "\u{a0}",
        "\u{feff}",
        "~",
        "tag:",
        "tag:red",
        "caf\u{e9}",
        "cafe\u{301}",
        "CAF\u{c9}",
        "\u{df}",
        "\u{130}",
        "\u{3c3}",
        "\u{3c2}",
        "\u{1f600}",
        "\n",
        ".",
        "(",
        "[a]",
        "^",
        "$",
        "+",
        "|",
        "{",
        "#",
        "-",
        "/Users/test_user",
        "*",
        "?",
    ]);
    prop::collection::vec(piece, 1..most).prop_map(|pieces| pieces.concat())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4_000))]

    /// Quick find (⌘⇧F) puts its rows where people select all and delete, so the quoted phrase it
    /// sends has to find what the same text found as a `Glob`, name for name, on every system.
    /// `asPhrase` in the app's `words.ts` is what writes that phrase.
    #[test]
    fn a_quoted_phrase_finds_exactly_what_the_text_found_as_a_glob(
        text in odd_text(6),
        around in prop::collection::vec((odd_text(4), odd_text(4)), 1..6),
        case_sensitive in any::<Option<bool>>(),
        rules in prop::sample::select(vec![NameRules::MACOS, NameRules::LINUX, NameRules::WINDOWS]),
    ) {
        let sent = if text.contains(['*', '?']) { text.clone() } else { format!("\"{}\"", text.replace('"', "\"\"")) };
        let compile = |text: &str, pattern_type| {
            let query = SearchQuery { case_sensitive, ..asking(text, pattern_type) };
            CompiledQuery::compile(&query, Evaluator::LiveWalk, &rules, Some(HOME)).expect("the query compiles")
        };
        let (glob, phrase) = (compile(&text, PatternType::Glob), compile(&sent, PatternType::Words));
        for (before, after) in around {
            for name in [format!("{before}{text}{after}"), format!("{before}{after}"), text.to_uppercase(), text.to_lowercase(), before.clone()] {
                let candidate = Candidate { name: &name, is_directory: false, size: None, modified_at: None };
                let by_glob = glob.matches_name_alone(&candidate);
                // Folders holding every word must make no difference to one phrase.
                let by_phrase = phrase.matches(&candidate, |words| words.all());
                prop_assert_eq!(by_phrase, by_glob, "{:?} sent as {:?}, over {:?}", text, sent, name);
            }
        }
    }
}

#[test]
fn text_that_comes_to_no_word_never_lists_everything() {
    let index = arena_with(&["/a/notes.txt", "/a/say \"hi\".txt"]);
    for rules in [NameRules::MACOS, NameRules::LINUX, NameRules::WINDOWS] {
        for text in ["/", " / ", "\"", "\"\"", "//"] {
            let words = found_under(&index, &asking(text, PatternType::Words), "", rules);
            let glob = found_under(&index, &asking(text.trim(), PatternType::Glob), "", rules);
            assert_eq!(words, glob, "{text:?}");
            assert!(words.len() < 2, "{text:?}");
        }
    }
}

#[test]
fn home_pasted_alone_finds_the_home_folder() {
    let paths = ["/Users/test_user/notes~.txt", "/Users/test_user/a.txt"];
    for text in ["/Users/test_user", "/Users/test_user/"] {
        assert_eq!(found(&paths, text), ["/Users/test_user"], "{text:?}");
    }
}

#[derive(serde::Deserialize)]
struct WholePathCases {
    #[serde(rename = "wholePath")]
    whole_path: Vec<WholePathCase>,
}

#[derive(serde::Deserialize)]
struct WholePathCase {
    text: String,
    first: String,
    others: Vec<String>,
}

/// The cases the dialog's re-rank of a walk (`lib/search/live-ranking.ts`) is held to as well.
#[test]
fn the_item_whose_whole_path_was_typed_comes_first() {
    let cases: WholePathCases =
        serde_json::from_str(include_str!("../../words_cases.json")).expect("the shared cases parse");
    for WholePathCase { text, first, others } in &cases.whole_path {
        // The item itself is the oldest, so dates can't help it.
        let paths: Vec<&str> = std::iter::once(first).chain(others).map(String::as_str).collect();
        let listed = found(&paths, text);
        assert_eq!(listed.first(), Some(first), "{text:?}");
        assert!(
            others.iter().all(|other| listed.contains(other)),
            "{text:?} found {listed:?}"
        );
    }
}

#[test]
fn a_whole_path_leads_on_a_mounted_drive_and_under_windows_too() {
    let index = arena_with(&[
        "/sub/report.pdf",
        "/sub/my volumes testshare sub report.pdf",
        "/sub/c: sub report.pdf",
    ]);
    let first = |text, root, rules| found_under(&index, &asking(text, PatternType::Words), root, rules).remove(0);
    let (share, drive) = ("/Volumes/testshare", "C:/");
    for text in [
        "/Volumes/testshare/sub/report.pdf",
        "/volumes/testshare/sub/report.pdf/",
    ] {
        assert_eq!(
            first(text, share, NameRules::MACOS),
            "/Volumes/testshare/sub/report.pdf"
        );
    }
    for text in ["C:\\sub\\report.pdf", "c:/Sub/report.pdf", "C:\\sub\\report.pdf\\"] {
        assert_eq!(first(text, drive, NameRules::WINDOWS), "C:/sub/report.pdf", "{text:?}");
    }
    // Inside a home that is itself on the mount, `~` is the mount's folders and home's.
    let in_home = first("~/mnt/sub/report.pdf", "/Users/test_user/mnt", NameRules::MACOS);
    assert_eq!(in_home, "/Users/test_user/mnt/sub/report.pdf");
}

#[test]
fn a_quoted_path_is_a_phrase_and_keeps_its_order() {
    // Quick find (⌘⇧F) sends what's typed in quotation marks: its order must stay a `Glob`'s.
    let index = arena_with(&["/zebra", "/a/zebra"]);
    for text in ["/zebra", "zebra"] {
        let quoted = found_under(
            &index,
            &asking(&format!("\"{text}\""), PatternType::Words),
            "",
            NameRules::MACOS,
        );
        assert_eq!(
            quoted,
            found_under(&index, &asking(text, PatternType::Glob), "", NameRules::MACOS)
        );
    }
}

#[test]
fn a_words_query_keeps_the_other_filters() {
    let index = arena_with(&["/app/package/", "/app/package.json"]);
    let mut folders = asking("app package", PatternType::Words);
    folders.is_directory = Some(true);
    assert_eq!(found_under(&index, &folders, "", NameRules::MACOS), ["/app/package"]);
}

/// Names that share letters with the words below, home's among them.
fn a_name() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "Users",
        "test_user",
        "app",
        "App package",
        "package",
        "src",
        "caf\u{e9}",
        "cafe\u{301}",
        "a",
        "~",
        "x y",
    ])
}

proptest! {
    /// The arena climbs ids with a memo and a walk reads the path as text: one answer.
    #[test]
    fn the_arena_and_the_path_agree(
        paths in prop::collection::vec(prop::collection::vec(a_name(), 1..6), 1..12),
        words in prop::collection::vec(a_name(), 1..4),
        root in prop::sample::select(vec!["", "/Volumes/app", "/Users/test_user/src", "/Users"]),
        mac in any::<bool>(),
    ) {
        let rules = if mac { NameRules::MACOS } else { NameRules::LINUX };
        let paths: Vec<String> = paths.iter().map(|names| format!("/{}", names.join("/"))).collect();
        let index = arena_with(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        let query = asking(&words.join(" "), PatternType::Words);
        let compiled = CompiledQuery::compile(&query, Evaluator::LiveWalk, &rules, Some(HOME)).unwrap();

        let mut by_path: Vec<String> = (0..index.len())
            .filter(|&row| index.id(row) != 1)
            .filter_map(|row| {
                let path = format!("{root}{}", reconstruct_path_from_index(&index, index.id(row)));
                let candidate = Candidate {
                    name: index.name(row),
                    is_directory: index.is_directory(row),
                    size: None,
                    modified_at: None,
                };
                compiled.matches(&candidate, |words| words.above_path(&path, Some(HOME))).then_some(path)
            })
            .collect();
        let mut by_arena = found_under(&index, &query, root, rules);
        by_path.sort();
        by_arena.sort();
        prop_assert_eq!(by_arena, by_path);
    }
}
