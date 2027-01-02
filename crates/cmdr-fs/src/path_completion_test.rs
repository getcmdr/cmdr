//! Tab's rules as a table: the folders that are there, what's typed, and what the box says next.

use super::*;
use crate::app_path::PathArithmetic;

fn candidates(at: &str, names: &[&str]) -> Vec<Candidate> {
    let at = AppPathBuf::parse(at, PathFlavor::Posix).expect("a folder");
    names
        .iter()
        .map(|name| {
            let own = AppNameBuf::from_typed(name, namer_of(&at.wire())).expect("a name");
            Candidate {
                name: (*name).to_owned(),
                path: at.join(own.as_app_name()).expect("a path"),
            }
        })
        .collect()
}

fn tab_as(text: &str, names: &[&str], folding: Folding, flavor: PathFlavor) -> PathCompletion {
    let typed = TypedStart::of(text, flavor).expect("a path");
    typed
        .place(CompletionAsk::Fill)
        .unwrap_or_else(|| typed.complete(CompletionAsk::Fill, &candidates("/here", names), folding, str::cmp))
}

/// Tab on a drive that ignores case.
fn tab(text: &str, names: &[&str]) -> PathCompletion {
    tab_as(text, names, Folding::Folded, PathFlavor::Posix)
}

fn filled(text: &str) -> PathCompletion {
    PathCompletion::Filled { text: text.to_owned() }
}

/// The box's text, the listed names, and how many there are.
fn several(answer: PathCompletion) -> (String, Vec<String>, u32) {
    let PathCompletion::Several { text, folders, total } = answer else {
        panic!("not several: {answer:?}");
    };
    let whole = |folder: &CompletedFolder| folder.name.iter().map(|part| part.text.as_str()).collect();
    (text, folders.iter().map(whole).collect(), total)
}

fn names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn one_folder_is_filled_in_as_the_drive_spells_it() {
    let there = ["Documents", "Downloads", "Music"];
    assert_eq!(tab("~/doc", &there), filled("~/Documents/"));
    assert_eq!(tab("/here/M", &there), filled("/here/Music/"));
    assert_eq!(tab("../mus", &there), filled("../Music/"));
    assert_eq!(tab("src/mus", &there), filled("src/Music/"));
    // The whole name typed only needs its separator.
    assert_eq!(tab("~/Music", &there), filled("~/Music/"));
    // The only folder there needs no letter at all.
    assert_eq!(tab("~/a/", &["b"]), filled("~/a/b/"));
}

#[test]
fn several_folders_fill_in_what_they_share() {
    let there = ["Downloads", "Documents", "Music"];
    assert_eq!(
        several(tab("~/d", &there)),
        ("~/Do".into(), names(&["Documents", "Downloads"]), 2)
    );
    // Nothing more in common: the text stays.
    assert_eq!(several(tab("~/", &there)).0, "~/");
    assert_eq!(several(tab("~/Do", &there)).0, "~/Do");
    // One name can be the start of another.
    assert_eq!(
        several(tab("~/no", &["Notes old", "Notes"])),
        ("~/Notes".into(), names(&["Notes", "Notes old"]), 2)
    );
}

#[test]
fn no_folder_is_nothing() {
    assert_eq!(tab("~/x", &["Documents"]), PathCompletion::Nothing);
    assert_eq!(tab("~/", &[]), PathCompletion::Nothing);
}

#[test]
fn dot_folders_count_once_the_dot_is_typed() {
    let there = [".config", ".cache", "code"];
    assert_eq!(tab("~/", &there), filled("~/code/"));
    assert_eq!(tab("~/c", &there), filled("~/code/"));
    assert_eq!(several(tab("~/.", &there)).1, names(&[".cache", ".config"]));
    assert_eq!(tab("~/.co", &there), filled("~/.config/"));
}

#[test]
fn a_place_only_needs_its_separator() {
    for (typed, expected) in [
        ("~", "~/"),
        (".", "./"),
        ("..", "../"),
        ("../..", "../../"),
        (" ~", "~/"),
    ] {
        assert_eq!(tab(typed, &["a"]), filled(expected), "{typed}");
    }
    // While the list narrows, there's nothing to list for one.
    let typed = TypedStart::of("~/a/..", PathFlavor::Posix).expect("a path");
    assert_eq!(typed.place(CompletionAsk::Narrow), Some(PathCompletion::Nothing));
}

#[test]
fn what_isnt_a_path_isnt_completed() {
    for text in [
        "",
        "  ",
        "doc",
        ".config",
        "sftp://testnas.local/a",
        "s3://bucket/a",
        "C:",
    ] {
        assert_eq!(TypedStart::of(text, PathFlavor::Posix), None, "{text:?}");
    }
    assert_eq!(TypedStart::of("doc", PathFlavor::Windows), None);
}

#[test]
fn the_folder_to_look_in_is_everything_before_the_name() {
    let folder = |text| TypedStart::of(text, PathFlavor::Posix).expect("a path").folder();
    assert_eq!(folder("/us"), "/");
    assert_eq!(folder("~/a/b"), "~/a/");
    assert_eq!(folder("src/lib"), "src/");
    // A name can start with a `~`, and then it's in the current folder.
    assert_eq!(folder("~backup"), "./");
}

#[test]
fn windows_keeps_the_separator_that_was_typed() {
    let tab = |text| tab_as(text, &["Users"], Folding::Folded, PathFlavor::Windows);
    assert_eq!(tab(r"C:\us"), filled(r"C:\Users\"));
    assert_eq!(tab("C:/us"), filled("C:/Users/"));
    assert_eq!(tab(r"~\us"), filled(r"~\Users\"));
    assert_eq!(tab("C:"), filled(r"C:\"));
    assert_eq!(tab("~"), filled(r"~\"));
    // On a Mac, a `\` is part of a name.
    assert_eq!(
        tab_as(r"~/a\", &[r"a\b"], Folding::Folded, PathFlavor::Posix),
        filled(r"~/a\b/")
    );
}

#[test]
fn case_counts_where_the_drive_says_so() {
    let there = ["Data", "data"];
    let exact = |text| tab_as(text, &there, Folding::Exact, PathFlavor::Posix);
    assert_eq!(exact("/d"), filled("/data/"));
    assert_eq!(exact("/D"), filled("/Data/"));
    assert_eq!(exact("/DA"), PathCompletion::Nothing);
    assert_eq!(several(tab("/d", &["Data", "database"])).0, "/Data");
}

#[test]
fn either_unicode_form_of_a_letter_finds_the_folder() {
    let (composed, decomposed) = ("R\u{e9}sum\u{e9}s", "Re\u{301}sume\u{301}s");
    for folding in [Folding::Folded, Folding::Exact] {
        for (typed, there) in [("R\u{e9}", decomposed), ("Re\u{301}", composed)] {
            assert_eq!(
                tab_as(&format!("~/{typed}"), &[there], folding, PathFlavor::Posix),
                filled(&format!("~/{there}/"))
            );
        }
    }
    // What two names share never ends inside a letter: `e` and `é` differ.
    let there = ["cafe\u{301}", "cafes"];
    assert_eq!(
        several(tab_as("/c", &there, Folding::Exact, PathFlavor::Posix)).0,
        "/caf"
    );
}

#[test]
fn a_long_list_shows_the_first_ten_and_the_count() {
    let all: Vec<String> = (0..25).rev().map(|n| format!("trip {n:02}")).collect();
    let all: Vec<&str> = all.iter().map(String::as_str).collect();
    let (text, listed, total) = several(tab("~/t", &all));
    assert_eq!((text.as_str(), total), ("~/trip ", 25));
    assert_eq!(listed.first().map(String::as_str), Some("trip 00"));
    assert_eq!(listed.last().map(String::as_str), Some("trip 09"));
    assert_eq!(listed.len(), MAX_FOLDERS);
}

#[test]
fn narrowing_never_changes_the_text() {
    let typed = TypedStart::of("~/do", PathFlavor::Posix).expect("a path");
    let narrow = |there: &[&str]| {
        typed.complete(
            CompletionAsk::Narrow,
            &candidates("/here", there),
            Folding::Folded,
            str::cmp,
        )
    };
    assert_eq!(several(narrow(&["Documents", "Downloads"])).0, "~/do");
    assert_eq!(
        several(narrow(&["Documents"])),
        ("~/do".into(), names(&["Documents"]), 1)
    );
    assert_eq!(narrow(&["Music"]), PathCompletion::Nothing);
}

#[test]
fn the_typed_part_of_a_name_is_marked() {
    let PathCompletion::Several { folders, .. } = tab("~/do", &["Documents", "Downloads"]) else {
        panic!("two folders");
    };
    let parts: Vec<(&str, bool)> = folders[0]
        .name
        .iter()
        .map(|part| (part.text.as_str(), part.matched))
        .collect();
    assert_eq!(parts, [("Do", true), ("cuments", false)]);
    assert_eq!(folders[0].path, "/here/Documents");
    assert_eq!(folders[0].text.as_deref(), Some("~/Documents/"));
}

/// Filling such a name in would name another folder, or none, so it's only listed.
#[test]
fn a_name_nobody_can_type_is_listed_and_not_filled_in() {
    let at = AppPathBuf::parse("/here", PathFlavor::Posix).expect("a folder");
    let lone_byte = AppNameBuf::from_native_os(std::ffi::OsStr::new("caf\u{10FEE9}")).expect("a name");
    let there = [
        Candidate {
            name: "caf\u{FFFD}".into(),
            path: at.join(lone_byte.as_app_name()).expect("a path"),
        },
        candidates("/here", &["two\nlines"]).remove(0),
    ];
    for (typed, shared) in [("~/c", "~/caf"), ("~/t", "~/two")] {
        let typed = TypedStart::of(typed, PathFlavor::Posix).expect("a path");
        let answer = typed.complete(CompletionAsk::Fill, &there, Folding::Folded, str::cmp);
        let PathCompletion::Several { text, folders, total } = answer else {
            panic!("listed");
        };
        assert_eq!((text.as_str(), total, &folders[0].text), (shared, 1, &None));
    }
    // Windows drops a dot at the end of typed text.
    let (_, listed, _) = several(tab_as(r"C:\d", &["dup."], Folding::Folded, PathFlavor::Windows));
    assert_eq!(listed, names(&["dup."]));
}

/// Two folders of one name on a phone: typed, the name could mean either.
#[test]
fn a_phones_same_named_folders_are_listed_apart_and_never_filled_in() {
    let twin = |id: u64| Candidate {
        name: "Camera".into(),
        path: AppPathBuf::from_wire(&format!(
            "mtp://test-phone/65537/DCIM/{}/Camera",
            crate::twin_path::pick_segment(id)
        ))
        .expect("a path"),
    };
    let typed = TypedStart::of("./cam", PathFlavor::Posix).expect("a path");
    let answer = typed.complete(CompletionAsk::Fill, &[twin(7), twin(8)], Folding::Folded, str::cmp);
    let PathCompletion::Several { text, folders, total } = answer else {
        panic!("not several: {answer:?}");
    };
    assert_eq!((text.as_str(), total), ("./Camera", 2));
    assert_ne!(folders[0].path, folders[1].path);
    assert!(folders.iter().all(|folder| folder.text.is_none()), "{folders:?}");
}
