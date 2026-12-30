//! The ranking as a table: visits, what's typed, and the order that comes out.

use super::*;
use crate::app_path::PathFlavor;

const NOW: u64 = 1_800_000_000;

fn path(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("a path")
}

fn visited(text: &str, count: u32, age: u64) -> Visited {
    Visited {
        path: path(text),
        count,
        last_secs: NOW - age,
    }
}

fn recent(text: &str) -> Recent {
    Recent {
        path: path(text),
        is_file: false,
    }
}

/// The paths `text` offers from inside `/Users/test_user_1/here`.
fn order(text: &str, visits: &[(&str, u32, u64)]) -> Vec<String> {
    let visited: Vec<Visited> = visits.iter().map(|(p, count, age)| visited(p, *count, *age)).collect();
    let (here, home) = (path("/Users/test_user_1/here"), path("/Users/test_user_1"));
    paths(&rank(
        text,
        &Known {
            here: Some(&here),
            home: Some(&home),
            visited: &visited,
            now_secs: NOW,
            ..Known::default()
        },
        |_| false,
    ))
}

fn paths(ranked: &Ranked) -> Vec<String> {
    ranked.rows.iter().map(|row| row.path.clone()).collect()
}

/// What's typed, the visits as `(folder, count, age of the last one)`, and the order.
type Case = (
    &'static str,
    &'static str,
    &'static [(&'static str, u32, u64)],
    &'static [&'static str],
);

const CASES: &[Case] = &[
    ("nothing visited", "proj", &[], &[]),
    (
        "more visits first",
        "proj",
        &[("/a/project-x", 3, 60), ("/a/projects", 9, 60)],
        &["/a/projects", "/a/project-x"],
    ),
    (
        "a visit in the last hour is worth 4, in the last day 2",
        "x",
        &[("/a/x-day", 5, HOUR), ("/a/x-hour", 3, HOUR - 1)],
        &["/a/x-hour", "/a/x-day"],
    ),
    (
        "in the last week a half, and a quarter after that",
        "x",
        &[
            ("/a/x-old", 5, 7 * DAY),
            ("/a/x-week", 3, 7 * DAY - 1),
            ("/a/x-day", 1, DAY - 1),
        ],
        &["/a/x-day", "/a/x-week", "/a/x-old"],
    ),
    (
        // Known and kept: the numbers to look at first when the week of trying it says so.
        "one visit in the last hour beats eight from over a week ago",
        "x",
        &[("/a/x-eight", 8, 8 * DAY), ("/a/x-one", 1, 60)],
        &["/a/x-one", "/a/x-eight"],
    ),
    (
        "a match mid-word comes after every match at a word",
        "tern",
        &[
            ("/a/lantern", 90, 60),
            ("/a/tern-count", 1, 30 * DAY),
            ("/a/tern", 1, 40 * DAY),
        ],
        &["/a/tern", "/a/tern-count", "/a/lantern"],
    ),
    (
        "a word starts after a separator, at a hump, and at a digit",
        "bar",
        &[
            ("/a/foo-bar", 5, 60),
            ("/a/fooBar", 4, 60),
            ("/a/2bar", 3, 60),
            ("/b/foobar", 9, 60),
        ],
        &["/a/foo-bar", "/a/fooBar", "/a/2bar", "/b/foobar"],
    ),
    (
        "visited alike: the exact name, then its start, then a later word",
        "docs",
        &[("/a/my docs", 2, 60), ("/a/docs-old", 2, 60), ("/a/docs", 2, 60)],
        &["/a/docs", "/a/docs-old", "/a/my docs"],
    ),
    (
        "alike in everything: by path",
        "docs",
        &[("/b/docs", 2, 60), ("/a/docs", 2, 60)],
        &["/a/docs", "/b/docs"],
    ),
    (
        "accents and case don't count, either way around",
        "RESUME",
        &[("/a/Re\u{301}sume\u{301}", 1, 60), ("/a/r\u{e9}sum\u{e9}s", 2, 60)],
        &["/a/r\u{e9}sum\u{e9}s", "/a/Re\u{301}sume\u{301}"],
    ),
    (
        "an accent typed finds a plain name",
        "caf\u{e9}",
        &[("/a/cafe", 1, 60)],
        &["/a/cafe"],
    ),
    (
        "the folder's own name has to match, not only the ones above",
        "lantern",
        &[("/a/lantern/src", 9, 60), ("/a/lantern", 1, 60)],
        &["/a/lantern"],
    ),
    (
        "words in any order, one of them in the name",
        "src lantern",
        &[
            ("/a/lantern/src", 1, 60),
            ("/a/harbor/src", 9, 60),
            ("/a/lantern", 9, 60),
        ],
        &["/a/lantern/src"],
    ),
    (
        "`/` parts words too",
        "lantern/src",
        &[("/a/lantern/src", 1, 60)],
        &["/a/lantern/src"],
    ),
    (
        "quotes keep words together",
        "\"road trip\"",
        &[("/a/trip road", 9, 60), ("/a/road trip", 1, 60)],
        &["/a/road trip"],
    ),
    (
        "a dot is part of the name",
        ".config",
        &[("/a/.config", 1, 60)],
        &["/a/.config"],
    ),
    ("a year is a name", "2024", &[("/a/2024", 1, 60)], &["/a/2024"]),
    (
        "a visit from the future counts as new",
        "x",
        &[("/a/x", 1, 0)],
        &["/a/x"],
    ),
    ("spaces around don't count", "  x ", &[("/a/x", 1, 60)], &["/a/x"]),
    (
        "the home folder's own path doesn't match",
        "x users",
        &[("/Users/test_user_1/x", 1, 60)],
        &[],
    ),
    ("a lone quote is nothing yet", "\"", &[("/a/x", 1, 60)], &[]),
    ("only spaces are nothing", "   ", &[("/a/x", 1, 60)], &[]),
];

#[test]
fn the_order_of_visited_folders() {
    for (what, text, visits, expected) in CASES {
        assert_eq!(order(text, visits), *expected, "{what}: {text:?}");
    }
}

/// Every group at once: the recent by number, the current folder's own, the visited, and the
/// folder the person is in.
#[test]
fn the_groups_come_in_order_and_no_folder_twice() {
    let here = path("/a/2 here");
    let recents = [recent("/r/first"), recent("/r/second")];
    let named = NamedHere {
        path: path("/a/2 here/2"),
        kind: PlaceKind::File,
    };
    let visits = [
        visited("/v/12x", 99, 60),
        visited("/v/2", 1, 60),
        visited("/r/second", 50, 60),
        visited("/a/2 here", 99, 60),
        visited("/a/2 here/2", 99, 60),
    ];
    let ranked = rank(
        "2",
        &Known {
            here: Some(&here),
            home: None,
            places: &[],
            named_here: Some(&named),
            recents: &recents,
            visited: &visits,
            on_screen: &[path("/a/2 here/2"), path("/a/2 here/2023")],
            now_secs: NOW,
        },
        |_| false,
    );

    let rows: Vec<_> = ranked
        .rows
        .iter()
        .map(|row| (row.path.as_str(), row.digit, row.kind, row.visited, row.here))
        .collect();
    assert_eq!(
        rows,
        [
            ("/r/second", Some(2), PlaceKind::Folder, false, false),
            ("/a/2 here/2", None, PlaceKind::File, true, false),
            ("/v/2", None, PlaceKind::Folder, true, false),
            ("/v/12x", None, PlaceKind::Folder, true, false),
            ("/a/2 here/2023", None, PlaceKind::Folder, false, false),
            ("/a/2 here", None, PlaceKind::Folder, true, true),
        ]
    );
}

#[test]
fn a_digit_picks_the_recent_with_its_number_and_zero_the_tenth() {
    let recents: Vec<Recent> = (1..=10).map(|n| recent(&format!("/r/recent-{n}"))).collect();
    let first = |text: &str, recents: &[Recent]| {
        let known = Known {
            recents,
            ..Known::default()
        };
        paths(&rank(text, &known, |_| false)).into_iter().next()
    };
    assert_eq!(first("1", &recents).as_deref(), Some("/r/recent-1"));
    assert_eq!(first("9", &recents).as_deref(), Some("/r/recent-9"));
    assert_eq!(first("0", &recents).as_deref(), Some("/r/recent-10"));
    assert!(first("3", &recents[..2]).is_none(), "no recent has that number");
    assert!(first("12", &recents).is_none(), "two digits are a name");
}

/// Where the disk ignores case, what's typed isn't how the folder is spelled. A visit is.
#[test]
fn a_visited_folder_typed_in_another_case_shows_its_own_spelling() {
    let named = NamedHere {
        path: path("/a/downloads"),
        kind: PlaceKind::Folder,
    };
    let visits = [visited("/a/Downloads", 3, 60)];
    let known = Known {
        named_here: Some(&named),
        visited: &visits,
        now_secs: NOW,
        ..Known::default()
    };
    let one_folder = normalize_for_comparison("/a/D") == normalize_for_comparison("/a/d");
    let expected: &[&str] = if one_folder {
        &["/a/Downloads"]
    } else {
        &["/a/downloads", "/a/Downloads"]
    };
    assert_eq!(paths(&rank("downloads", &known, |_| false)), expected);
}

/// `src/..` names the folder the person is in: that's no place to go first.
#[test]
fn text_that_names_the_current_folder_is_no_row_of_its_own() {
    let here = path("/a/lantern");
    let named = NamedHere {
        path: here.clone(),
        kind: PlaceKind::Folder,
    };
    let known = Known {
        here: Some(&here),
        named_here: Some(&named),
        ..Known::default()
    };
    assert!(rank("src/..", &known, |_| false).rows.is_empty());
}

#[test]
fn a_folder_that_is_gone_is_left_out_and_nothing_past_the_cap_is_looked_at() {
    let visits: Vec<Visited> = (0..200)
        .map(|n| visited(&format!("/a/x{n:03}"), 1_000 - n, 60))
        .collect();
    let known = Known {
        visited: &visits,
        now_secs: NOW,
        ..Known::default()
    };
    let mut looked = 0;
    let ranked = rank("x", &known, |path| {
        looked += 1;
        path.wire() == "/a/x000"
    });
    assert_eq!(ranked.rows.len(), MAX_ROWS);
    assert_eq!(ranked.rows[0].path, "/a/x001");
    assert!(ranked.more);
    assert_eq!(looked, MAX_ROWS + 1);
}

/// What the current folder holds was just looked at, and a recent is the person's own list.
#[test]
fn only_visited_rows_are_asked_whether_they_are_gone() {
    let here = path("/a/1");
    let named = NamedHere {
        path: path("/a/1/1"),
        kind: PlaceKind::Folder,
    };
    let recents = [recent("/r/one")];
    let known = Known {
        here: Some(&here),
        named_here: Some(&named),
        recents: &recents,
        ..Known::default()
    };
    let ranked = rank("1", &known, |path| panic!("asked about {}", path.wire()));
    assert_eq!(paths(&ranked), ["/r/one", "/a/1/1", "/a/1"]);
}

/// A part list in short: matched stretches in brackets.
fn marked(parts: &[TextPart]) -> String {
    parts
        .iter()
        .map(|part| {
            if part.matched {
                format!("[{}]", part.text)
            } else {
                part.text.clone()
            }
        })
        .collect()
}

#[test]
fn a_row_shows_its_name_and_folder_with_the_match_marked() {
    let home = path("/Users/test_user_1");
    let cases = [
        // The match at a word start wins over an earlier one mid-word.
        ("tern", "/a/lantern-tern", "lantern-[tern]", "/a"),
        (
            "cafe",
            "/Users/test_user_1/x/Cafe\u{301} Lumi",
            "[Caf\u{e9}] Lumi",
            "~/x",
        ),
        (
            "lantern src",
            "/Users/test_user_1/lantern/lantern/src",
            "[src]",
            "~/lantern/[lantern]",
        ),
        ("doc", "/Users/test_user_1/Documents", "[Doc]uments", "~"),
        (
            "doc",
            "/Users/test_user_10/Documents",
            "[Doc]uments",
            "/Users/test_user_10",
        ),
        ("top", "/top", "[top]", "/"),
    ];
    for (text, folder, name, parent) in cases {
        let visits = [visited(folder, 1, 60)];
        let known = Known {
            home: Some(&home),
            visited: &visits,
            now_secs: NOW,
            ..Known::default()
        };
        let ranked = rank(text, &known, |_| false);
        assert_eq!(marked(&ranked.rows[0].name), name, "{folder}");
        assert_eq!(marked(&ranked.rows[0].parent), parent, "{folder}");
    }
}

#[test]
fn a_windows_folder_reads_with_backslashes() {
    let windows = |text: &str| AppPathBuf::parse(text, PathFlavor::Windows).expect("a path");
    let home = windows("C:/Users/test_user_1");
    let visits = [Visited {
        path: windows("C:/Users/test_user_1/code/lantern"),
        count: 1,
        last_secs: NOW,
    }];
    let known = Known {
        home: Some(&home),
        visited: &visits,
        now_secs: NOW,
        ..Known::default()
    };
    let ranked = rank("lant", &known, |_| false);
    assert_eq!(ranked.rows[0].path, "C:/Users/test_user_1/code/lantern");
    assert_eq!(marked(&ranked.rows[0].parent), "~\\code");
}

/// What `text` keeps of the folders on screen in `/a/pane`.
fn on_screen(text: &str, names: &[&str]) -> Vec<String> {
    let folders: Vec<AppPathBuf> = names.iter().map(|name| path(&format!("/a/pane/{name}"))).collect();
    let rows = folders
        .iter()
        .map(|folder| (folder.shown_name().expect("a name"), &**folder));
    matching_on_screen(text, rows, &Known::default(), |folder| Some(folder.to_owned()))
        .iter()
        .map(|folder| folder.shown_name().expect("a name").into_owned())
        .collect()
}

#[test]
fn folders_on_screen_are_found_by_part_of_their_name_the_best_match_first() {
    let cases: &[(&str, &[&str], &[&str])] = &[
        ("docu", &["Music", "Documents"], &["Documents"]),
        ("burst", &["Burst"], &["Burst"]),
        (
            "tern",
            &["lantern", "my tern", "tern-b", "tern-a", "tern"],
            &["tern", "tern-a", "tern-b", "my tern", "lantern"],
        ),
        ("resume", &["R\u{e9}sum\u{e9}s", "result"], &["R\u{e9}sum\u{e9}s"]),
        ("\u{e9}t\u{e9}", &["ete", "\u{c9}t\u{e9}"], &["ete", "\u{c9}t\u{e9}"]),
        ("trip road", &["road trip", "road"], &["road trip"]),
        // The folder the pane shows counts as the one above, as for a visited folder.
        ("pane src", &["src", "lib"], &["src"]),
        ("pane", &["src"], &[]),
        ("", &["src"], &[]),
        ("/", &["src"], &[]),
    ];
    for (text, names, expected) in cases {
        assert_eq!(on_screen(text, names), *expected, "{text:?}");
    }
}

/// Copying every match of one letter is what a full folder can't afford.
#[test]
fn a_full_folder_keeps_only_as_many_as_can_show_and_asks_only_about_those() {
    let names: Vec<String> = (0..5_000).map(|n| format!("x{n:04}")).collect();
    let folders: Vec<AppPathBuf> = names.iter().map(|name| path(&format!("/a/{name}"))).collect();
    let rows = names
        .iter()
        .zip(&folders)
        .map(|(name, folder)| (name.as_str().into(), &**folder));
    let asked = std::cell::Cell::new(0);
    let kept = matching_on_screen("x", rows, &Known::default(), |folder| {
        asked.set(asked.get() + 1);
        (folder.wire() != "/a/x0000").then(|| folder.to_owned())
    });
    assert_eq!(kept.len(), MOST_ON_SCREEN);
    assert_eq!(kept[0].wire(), "/a/x0001");
    assert_eq!(asked.get(), MOST_ON_SCREEN + 1);

    let ranked = rank(
        "x",
        &Known {
            on_screen: &kept,
            ..Known::default()
        },
        |_| panic!("looked"),
    );
    assert_eq!(ranked.rows.len(), MAX_ROWS);
    assert!(ranked.more);
}

/// Visited, typed, and on screen is one folder, and it's one row.
#[test]
fn a_folder_on_screen_shows_up_once_below_the_visited_ones() {
    let named = NamedHere {
        path: path("/a/x"),
        kind: PlaceKind::Folder,
    };
    let known = Known {
        named_here: Some(&named),
        visited: &[visited("/v/lax", 1, 60), visited("/a/x-ray", 1, 60)],
        on_screen: &[path("/a/x"), path("/a/x-ray"), path("/a/x-axis")],
        now_secs: NOW,
        ..Known::default()
    };
    assert_eq!(
        paths(&rank("x", &known, |_| false)),
        ["/a/x", "/a/x-ray", "/v/lax", "/a/x-axis"]
    );
}

/// The pane knows how a folder is spelled where the disk answers for any case.
#[test]
fn a_folder_typed_in_another_case_shows_as_the_pane_spells_it() {
    let known = Known {
        named_here: Some(&NamedHere {
            path: path("/a/downloads"),
            kind: PlaceKind::Folder,
        }),
        on_screen: &[path("/a/Downloads")],
        ..Known::default()
    };
    let one_folder = normalize_for_comparison("/a/D") == normalize_for_comparison("/a/d");
    let expected: &[&str] = if one_folder {
        &["/a/Downloads"]
    } else {
        &["/a/downloads", "/a/Downloads"]
    };
    assert_eq!(paths(&rank("downloads", &known, |_| false)), expected);
}

/// A server can hold both, and each has to be reachable.
#[test]
fn two_folders_on_screen_that_differ_only_in_case_are_two_rows() {
    let named = NamedHere {
        path: path("/a/burst"),
        kind: PlaceKind::Folder,
    };
    let known = Known {
        named_here: Some(&named),
        on_screen: &[path("/a/Burst"), path("/a/burst")],
        ..Known::default()
    };
    assert_eq!(paths(&rank("burst", &known, |_| false)), ["/a/burst", "/a/Burst"]);
}

/// What a keystroke costs over a full folder:
/// `cargo test --release -p cmdr-fs --lib go_to_name -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement, for a release build"]
#[allow(clippy::print_stdout, reason = "the numbers are what it's run for")]
fn time_a_letter_over_a_full_folder() {
    for (what, stem) in [
        ("plain names", "Trip to a lake"),
        ("accents", "Kir\u{e1}ndul\u{e1}s a t\u{f3}hoz"),
    ] {
        let names: Vec<String> = (0..100_000).map(|n| format!("{stem} {n}")).collect();
        let folders: Vec<AppPathBuf> = names.iter().map(|name| path(&format!("/a/{name}"))).collect();
        for text in ["a", "t", "zzz", "a 99", "99999"] {
            let rows = names
                .iter()
                .zip(&folders)
                .map(|(name, folder)| (name.as_str().into(), &**folder));
            let started = std::time::Instant::now();
            let kept = matching_on_screen(text, rows, &Known::default(), |folder| Some(folder.to_owned()));
            println!("{what}, {text:?}: {} kept in {:?}", kept.len(), started.elapsed());
        }
    }
}

/// Visits aren't counted on servers and phones, so there a recent is all the list knows.
#[test]
fn recents_match_by_name_below_the_visited_folders_that_match_as_well() {
    let recents = [
        recent("/r/lantern"),
        recent("/r/tern-old"),
        recent("/r/tern"),
        recent("/r/harbor"),
        recent("/v/tern-visited"),
        recent("/r/tern-new"),
    ];
    let known = Known {
        recents: &recents,
        visited: &[visited("/v/tern-visited", 1, 30 * DAY), visited("/v/pattern", 99, 60)],
        on_screen: &[path("/a/ternary"), path("/r/tern")],
        now_secs: NOW,
        ..Known::default()
    };
    let ranked = rank("tern", &known, |_| false);
    assert_eq!(
        paths(&ranked),
        [
            "/v/tern-visited",
            "/r/tern",
            "/r/tern-old",
            "/r/tern-new",
            "/v/pattern",
            "/r/lantern",
            "/a/ternary",
        ]
    );
    assert_eq!(
        ranked.rows.iter().filter(|row| row.visited).count(),
        2,
        "a recent alone has no visits to forget"
    );
}

#[test]
fn a_recent_is_a_file_or_a_folder_and_gone_or_here_ones_are_left_out() {
    let here = path("/r/trip here");
    let recents = [
        Recent {
            path: path("/r/trip.txt"),
            is_file: true,
        },
        recent("/r/trip gone"),
        recent("/r/trip here"),
        recent("/r/trip"),
    ];
    let known = Known {
        here: Some(&here),
        recents: &recents,
        ..Known::default()
    };
    let gone = |path: &AppPath| path.wire() == "/r/trip gone";
    let rows = |text: &str| -> Vec<_> {
        let ranked = rank(text, &known, gone);
        ranked
            .rows
            .into_iter()
            .map(|row| (row.path, row.kind, row.here))
            .collect()
    };
    let row = |path: &str, kind, here| (path.to_owned(), kind, here);
    assert_eq!(
        rows("trip"),
        [
            row("/r/trip", PlaceKind::Folder, false),
            row("/r/trip.txt", PlaceKind::File, false),
            row("/r/trip here", PlaceKind::Folder, true),
        ]
    );
    assert_eq!(rows("1"), [row("/r/trip.txt", PlaceKind::File, false)]);
}

#[test]
fn a_row_on_a_server_or_a_phone_starts_with_its_name_never_its_address() {
    let place = |root: &str, name: &str| NamedPlace {
        root: path(root),
        name: name.into(),
    };
    let places = [
        place("mtp://0-5/65537", "Test phone"),
        place("sftp://test_user_1@testnas.local:22/", "Testnas"),
        place("s3://test_key@s3.test:443/", "Test account"),
        place("s3://test_key@s3.test:443/photos", "photos"),
        place("/", "Not a place to name"),
    ];
    let cases = [
        ("burst", "mtp://0-5/65537/DCIM/Burst", "[Burst]", "Test phone/DCIM"),
        ("dcim", "mtp://0-5/65537/DCIM", "[DCIM]", "Test phone"),
        ("phone", "mtp://0-5/65537", "Test [phone]", ""),
        // The name counts as a folder above, and the address doesn't.
        (
            "phone burst",
            "mtp://0-5/65537/DCIM/Burst",
            "[Burst]",
            "Test [phone]/DCIM",
        ),
        ("srv", "sftp://test_user_1@testnas.local:22/srv", "[srv]", "Testnas"),
        ("testnas", "sftp://test_user_1@testnas.local:22/", "[Testnas]", ""),
        (
            "lake",
            "s3://test_key@s3.test:443/photos/2026/lake",
            "[lake]",
            "photos/2026",
        ),
        ("other", "s3://test_key@s3.test:443/other", "[other]", "Test account"),
        ("x", "/a/x", "[x]", "/a"),
    ];
    let row = |text: &str, folder: &str| {
        let known = Known {
            recents: &[recent(folder)],
            places: &places,
            ..Known::default()
        };
        rank(text, &known, |_| false).rows.into_iter().next()
    };
    for (text, folder, name, parent) in cases {
        let row = row(text, folder).unwrap_or_else(|| panic!("{text:?} finds {folder}"));
        assert_eq!(
            (marked(&row.name), marked(&row.parent)),
            (name.to_owned(), parent.to_owned()),
            "{folder}"
        );
        assert_eq!(row.path, folder, "it goes to the address");
    }
    assert_eq!(row("65537 burst", "mtp://0-5/65537/DCIM/Burst"), None);
}
