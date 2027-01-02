//! How plain text splits into words, and which of them a name or a path holds.

use super::*;

const HOME: Option<&str> = Some("/Users/test_user");

fn split(text: &str) -> Vec<String> {
    parse_words(text, &NameRules::MACOS, HOME).words
}

#[test]
fn whitespace_and_slashes_separate_words() {
    assert_eq!(split("app1 package"), ["app1", "package"]);
    assert_eq!(split("  app1 \t package  "), ["app1", "package"]);
    assert_eq!(split("app1/package.json"), ["app1", "package.json"]);
    assert_eq!(split("/src//lib/"), ["src", "lib"]);
    assert_eq!(split("app1 app1"), ["app1"]);
}

/// It found next to nothing before there were words, and asking nothing would list every file.
#[test]
fn text_that_comes_to_no_word_is_looked_for_as_typed() {
    for text in ["/", "//", "\"", "\"\"", "   "] {
        assert!(!split(text).is_empty(), "{text:?}");
    }
    assert_eq!(split(" / "), ["/"]);
    assert_eq!(split("\""), ["\""]);
    assert_eq!(split("   "), ["   "]);
}

#[test]
fn a_backslash_separates_only_where_no_name_can_hold_one() {
    assert_eq!(split("a\\b"), ["a\\b"]);
    assert_eq!(parse_words("a\\b", &NameRules::WINDOWS, None).words, ["a", "b"]);
}

#[test]
fn quotation_marks_keep_a_phrase_together() {
    assert_eq!(split("\"holiday photos\" 2024"), ["holiday photos", "2024"]);
    // Still being typed: the phrase so far.
    assert_eq!(split("\"holiday ph"), ["holiday ph"]);
    assert_eq!(split("\"a/b\""), ["a/b"]);
    assert_eq!(split("\"a b\"c"), ["a b", "c"]);
    // Doubled inside a phrase, it's the mark itself; inside a word it's a letter.
    assert_eq!(split("\"12\"\" vinyl\""), ["12\" vinyl"]);
    assert_eq!(split("\"\"\"quoted\"\"\""), ["\"quoted\""]);
    assert_eq!(split("12\" vinyl"), ["12\"", "vinyl"]);
}

#[test]
fn a_path_from_home_starts_with_a_tilde() {
    assert_eq!(split("/Users/test_user/projects/app1"), ["~", "projects", "app1"]);
    assert_eq!(split("/users/TEST_USER/projects"), ["~", "projects"]);
    assert_eq!(split("package /Users/test_user/projects"), ["package", "~", "projects"]);
    assert_eq!(split("~/projects"), ["~", "projects"]);
    assert_eq!(split("package /Users/test_user"), ["package", "~"]);
    // Home itself: its row reads `test_user` in `/Users`, and no name there holds a `~`.
    for home in ["/Users/test_user", "/Users/test_user/"] {
        assert_eq!(split(home), ["Users", "test_user"]);
    }
    // Somebody else's folder, and home's name further down a path, are as typed.
    assert_eq!(split("/Users/test_userid/x"), ["Users", "test_userid", "x"]);
    assert_eq!(split("/mnt/Users/test_user/x"), ["mnt", "Users", "test_user", "x"]);

    let windows = |text| parse_words(text, &NameRules::WINDOWS, Some("C:/Users/test_user")).words;
    assert_eq!(windows("C:\\Users\\test_user\\projects"), ["~", "projects"]);
    assert_eq!(windows("C:/Users/test_user/projects"), ["~", "projects"]);
}

#[test]
fn a_home_boundary_inside_a_letter_is_no_boundary() {
    assert_eq!(split("/Users/test_use\u{e9}x"), ["Users", "test_use\u{e9}x"]);
}

#[test]
fn the_phrase_is_the_text_without_its_quotation_marks() {
    let phrase = |text| parse_words(text, &NameRules::MACOS, HOME).phrase;
    assert_eq!(phrase("holiday photos"), "holiday photos");
    assert_eq!(phrase("\"holiday photos\""), "holiday photos");
    assert_eq!(phrase("\"holiday photos\" 2024"), "holiday photos 2024");
    assert_eq!(phrase("src/"), "src");
}

#[test]
fn text_past_the_most_words_is_one_phrase() {
    let text = (0..65).map(|n| format!("w{n}")).collect::<Vec<_>>().join(" ");
    assert_eq!(split(&text), std::slice::from_ref(&text));
    let most = (0..64).map(|n| format!("w{n}x")).collect::<Vec<_>>().join(" ");
    assert_eq!(split(&most).len(), 64);
    let words = Words::compile(&split(&most), true, &NameRules::MACOS).unwrap().unwrap();
    assert_eq!(words.in_name(&most), words.all());
}

fn words(text: &str, rules: &NameRules) -> Words {
    Words::compile(
        &parse_words(text, rules, HOME).words,
        rules.case_insensitive_by_default,
        rules,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn a_word_is_found_in_either_normal_form() {
    for typed in ["caf\u{e9} terrace", "cafe\u{301} terrace"] {
        let words = words(typed, &NameRules::MACOS);
        for name in ["Terrace at the CAF\u{c9}", "terrace cafe\u{301}"] {
            assert_eq!(words.in_name(name), words.all(), "{typed:?} in {name:?}");
        }
    }
    let linux = words("caf\u{e9} terrace", &NameRules::LINUX);
    assert_ne!(linux.in_name("cafe\u{301} terrace"), linux.all());
    assert_ne!(linux.in_name("CAF\u{c9} terrace"), linux.all());
}

#[test]
fn a_words_punctuation_is_literal() {
    let words = words("a.b (1)", &NameRules::MACOS);
    assert_eq!(words.in_name("a.b (1).txt"), words.all());
    assert_ne!(words.in_name("axb (1).txt"), words.all());
}

#[test]
fn the_folders_above_are_the_ones_a_row_shows() {
    let asks = |text: &str, path: &str| {
        let words = words(text, &NameRules::MACOS);
        words.above_path(path, HOME) == words.all()
    };
    assert!(asks("projects app1", "/Users/test_user/projects/app1/package.json"));
    assert!(asks("~", "/Users/test_user/notes.txt"));
    assert!(!asks("Users", "/Users/test_user/notes.txt"));
    assert!(!asks("test_user", "/Users/test_user/notes.txt"));
    assert!(asks("Users", "/Users/Shared/notes.txt"));
    assert!(asks("testshare", "/Volumes/testshare/notes.txt"));
    // The entry's own name isn't above it.
    assert!(!asks("package", "/Users/test_user/package.json"));
}

#[derive(serde::Deserialize)]
struct Cases {
    split: Vec<SplitCase>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SplitCase {
    text: String,
    #[serde(default)]
    backslash_separates: bool,
    words: Vec<String>,
    phrase: String,
}

/// The cases the dialog's own splitting (`lib/search/words.ts`) is held to as well.
#[test]
fn the_shared_cases_split_as_the_dialog_splits_them() {
    let cases: Cases = serde_json::from_str(include_str!("../words_cases.json")).expect("the shared cases parse");
    for case in cases.split {
        let rules = if case.backslash_separates {
            NameRules::WINDOWS
        } else {
            NameRules::MACOS
        };
        let parsed = parse_words(&case.text, &rules, None);
        assert_eq!(
            (&parsed.words, &parsed.phrase),
            (&case.words, &case.phrase),
            "{:?}",
            case.text
        );
    }
}
