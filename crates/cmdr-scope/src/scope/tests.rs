//! The verdicts: the last match wins, on the whole path, one volume at a time.

use super::*;
use crate::fold::NameFold;
use crate::parse::parse;
use crate::rule::{Action, Target};

const SENSITIVE: NameComparison = NameComparison {
    case_insensitive: false,
    fold: NameFold::Exact,
};
const MAC: NameComparison = NameComparison {
    case_insensitive: true,
    fold: NameFold::NfdLowercase,
};

/// What the entry asked about is.
const FILE: bool = false;
const FOLDER: bool = true;

const VOLUMES: &[VolumeLabel<'static>] = &[
    VolumeLabel {
        label: "Macintosh HD",
        id: "boot",
    },
    VolumeLabel {
        label: "naspi",
        id: "smb-1",
    },
    // The same share at a second address.
    VolumeLabel {
        label: "naspi",
        id: "smb-2",
    },
];

/// Compile `text` for `volume`, with `@boring` and `@private` to name.
fn compile_on(text: &str, volume: &str, names: NameComparison) -> Result<Scope, CompileError> {
    let private = parse("~/Private\n[naspi]/secret").expect("the set parses");
    let sets = [
        NamedSet {
            name: "boring",
            members: ["node_modules", "Caches"].map(Pattern::name).to_vec(),
        },
        NamedSet {
            name: "private",
            members: private
                .into_iter()
                .filter_map(|rule| match rule.target {
                    Target::Pattern(pattern) => Some(pattern),
                    Target::Set(_) => None,
                })
                .collect(),
        },
    ];
    Scope::compile(
        &parse(text).unwrap_or_else(|problems| panic!("{text:?}: {problems:?}")),
        &ScopeContext {
            names,
            volume,
            boot_volume: "boot",
            home: Some("/Users/me"),
            volumes: VOLUMES,
            sets: &sets,
        },
    )
}

/// `text` compiled for the boot volume, where case counts.
fn scope(text: &str) -> Scope {
    compile_on(text, "boot", SENSITIVE).expect("it compiles")
}

fn is_in(line: usize) -> Verdict {
    Verdict {
        included: true,
        line: Some(line),
    }
}

fn is_out(line: usize) -> Verdict {
    Verdict {
        included: false,
        line: Some(line),
    }
}

const OUT_BY_DEFAULT: Verdict = Verdict {
    included: false,
    line: None,
};
const IN_BY_DEFAULT: Verdict = Verdict {
    included: true,
    line: None,
};

#[test]
fn a_path_no_rule_matches_is_out() {
    let scope = scope("~/projects");
    assert_eq!(scope.evaluate("/Users/me/projects/a", FILE), is_in(1));
    assert_eq!(scope.evaluate("/Users/me/music", FILE), OUT_BY_DEFAULT);
}

#[test]
fn a_scope_that_starts_with_an_exclude_starts_from_everything() {
    let scope = scope("# all but these\n!dist\n~/projects");
    assert_eq!(scope.evaluate("/etc/hosts", FILE), IN_BY_DEFAULT);
    assert_eq!(scope.evaluate("/etc/dist", FILE), is_out(2));
}

#[test]
fn a_later_exclude_doesnt_change_the_start() {
    assert_eq!(scope("~/projects\n!dist").evaluate("/etc/hosts", FILE), OUT_BY_DEFAULT);
}

#[test]
fn an_empty_scope_holds_nothing() {
    for text in ["", "# nothing yet"] {
        assert_eq!(scope(text).evaluate("/etc/hosts", FILE), OUT_BY_DEFAULT, "{text:?}");
    }
}

#[test]
fn a_folder_inside_an_excluded_one_can_be_included_again() {
    // gitignore can't: it stops at the excluded parent. A rule here meets the whole path.
    let scope = scope("~/\n!~/Library\n~/Library/Mobile Documents\n!**/node_modules");
    assert_eq!(scope.evaluate("/Users/me/notes.txt", FILE), is_in(1));
    assert_eq!(scope.evaluate("/Users/me/Library", FILE), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Library/Logs/a.log", FILE), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Library/Mobile Documents", FILE), is_in(3));
    assert_eq!(scope.evaluate("/Users/me/Library/Mobile Documents/a/b", FILE), is_in(3));
    assert_eq!(
        scope.evaluate("/Users/me/Library/Mobile Documents/a/node_modules/b", FILE),
        is_out(4)
    );
}

#[test]
fn the_last_match_wins_across_every_kind_of_rule() {
    let path = "/srv/web/dist/app.tmp";
    // Each kind of rule matches the path; whichever stands last decides.
    let kinds = ["dist", "*.tmp", "/srv/web", "/srv/*/dist", "**/web/dist", "**", "/"];
    for first in kinds {
        for last in kinds {
            assert_eq!(
                scope(&format!("{first}\n!{last}")).evaluate(path, FILE),
                is_out(2),
                "{first} then !{last}"
            );
            assert_eq!(
                scope(&format!("!{first}\n{last}")).evaluate(path, FILE),
                is_in(2),
                "!{first} then {last}"
            );
        }
    }
}

#[test]
fn a_folder_rule_ends_where_a_name_ends() {
    let scope = scope("/tmp/a");
    assert_eq!(scope.evaluate("/tmp/a", FILE), is_in(1));
    assert_eq!(scope.evaluate("/tmp/a/b", FILE), is_in(1));
    assert_eq!(scope.evaluate("/tmp/a/", FILE), is_in(1));
    assert_eq!(scope.evaluate("/tmp/abc", FILE), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/tmp", FILE), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/x/tmp/a", FILE), OUT_BY_DEFAULT);
}

#[test]
fn a_name_rule_covers_the_entry_and_everything_in_it() {
    let scope = scope("**\n!dist");
    assert_eq!(scope.evaluate("/a/dist", FILE), is_out(2));
    assert_eq!(scope.evaluate("/a/dist/b/c", FILE), is_out(2));
    assert_eq!(scope.evaluate("/a/dist2", FILE), is_in(1));
}

#[test]
fn a_root_rule_covers_the_root_itself() {
    for text in ["/", "[Macintosh HD]/**", "**"] {
        assert_eq!(scope(text).evaluate("/", FILE), is_in(1), "{text:?}");
        assert_eq!(scope(text).evaluate("/a/b", FILE), is_in(1), "{text:?}");
    }
}

#[test]
fn wildcards_stay_inside_a_name_and_two_stars_cross_folders() {
    let one = scope("/a/*/c");
    assert_eq!(one.evaluate("/a/b/c", FILE), is_in(1));
    assert_eq!(one.evaluate("/a/b/c/d", FILE), is_in(1));
    assert_eq!(one.evaluate("/a/b/x/c", FILE), OUT_BY_DEFAULT);
    assert_eq!(one.evaluate("/a/c", FILE), OUT_BY_DEFAULT);

    let any = scope("/a/**/c");
    for path in ["/a/c", "/a/b/c", "/a/b/x/c/d"] {
        assert_eq!(any.evaluate(path, FILE), is_in(1), "{path:?}");
    }
    assert_eq!(any.evaluate("/ac", FILE), OUT_BY_DEFAULT);
    assert_eq!(any.evaluate("/a/bc", FILE), OUT_BY_DEFAULT);

    let floating = scope("**/web/dist");
    assert_eq!(floating.evaluate("/web/dist", FILE), is_in(1));
    assert_eq!(floating.evaluate("/x/y/web/dist/z", FILE), is_in(1));
    assert_eq!(floating.evaluate("/x/myweb/dist", FILE), OUT_BY_DEFAULT);

    let single = scope("photo-?");
    assert_eq!(single.evaluate("/a/photo-1/b", FILE), is_in(1));
    assert_eq!(single.evaluate("/a/photo-12", FILE), OUT_BY_DEFAULT);
}

#[test]
fn a_wildcard_reaches_a_newline() {
    assert_eq!(scope("*.tmp").evaluate("/a/b\nc.tmp", FILE), is_in(1));
    assert_eq!(scope("/a/b*").evaluate("/a/b\nc/d", FILE), is_in(1));
}

#[test]
fn an_escaped_wildcard_matches_only_itself() {
    let scope = scope("what\\?\n/a/\\*/b*");
    assert_eq!(scope.evaluate("/x/what?", FILE), is_in(1));
    assert_eq!(scope.evaluate("/x/whats", FILE), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/a/*/b", FILE), is_in(2));
    assert_eq!(scope.evaluate("/a/x/b", FILE), OUT_BY_DEFAULT);
}

#[test]
fn case_counts_only_when_the_caller_says_so() {
    let text = "/Srv/Web\nDist\n*.TMP\n/a/B*/c";
    let paths = [("/srv/web/x", 1), ("/x/dist", 2), ("/x/a.tmp", 3), ("/A/bb/C", 4)];
    let folding = compile_on(text, "boot", MAC).expect("it compiles");
    for (path, line) in paths {
        assert_eq!(folding.evaluate(path, FILE), is_in(line), "{path:?}");
        assert_eq!(scope(text).evaluate(path, FILE), OUT_BY_DEFAULT, "{path:?}");
    }
    assert_eq!(scope(text).evaluate("/Srv/Web/x", FILE), is_in(1));

    // A person's choice holds on a volume whose own fold keeps case.
    let linux = NameComparison {
        case_insensitive: true,
        fold: NameFold::Exact,
    };
    let folding = compile_on(text, "boot", linux).expect("it compiles");
    for (path, line) in paths {
        assert_eq!(folding.evaluate(path, FILE), is_in(line), "{path:?}");
    }
}

#[test]
fn on_a_mac_every_kind_of_rule_meets_both_unicode_forms() {
    // APFS keeps whichever form a name was written in, so a rule typed in one has to find the other.
    for rule in ["Café", "Café*", "/Café/a", "/Café/*"] {
        for typed in [rule.to_string(), rule.replace('\u{e9}', "e\u{301}")] {
            let scope = compile_on(&typed, "boot", MAC).expect("it compiles");
            for path in ["/Caf\u{e9}/a", "/Cafe\u{301}/a"] {
                assert_eq!(scope.evaluate(path, FILE), is_in(1), "{typed:?} on {path:?}");
            }
        }
    }
    // Where two forms are two names, a rule means the one it was typed in.
    let ntfs = NameComparison {
        case_insensitive: true,
        fold: NameFold::Lowercase,
    };
    for rule in ["Caf\u{e9}", "Caf\u{e9}*", "/Caf\u{e9}/a", "/Caf\u{e9}/*"] {
        let scope = compile_on(rule, "boot", ntfs).expect("it compiles");
        assert_eq!(scope.evaluate("/caf\u{e9}/a", FILE), is_in(1), "{rule:?}");
        assert_eq!(scope.evaluate("/cafe\u{301}/a", FILE), OUT_BY_DEFAULT, "{rule:?}");
    }
}

#[test]
fn a_folders_only_rule_passes_over_a_file() {
    // Each kind of pattern that can say it. The file is out by the rule before.
    for rule in ["dist/", "di*/", "**/web/dist/", "/a/*/dist/", "/a/**/dist/"] {
        let scope = scope(&format!("!/a\n{rule}"));
        let path = "/a/web/dist";
        assert_eq!(scope.evaluate(path, FOLDER), is_in(2), "{rule:?}");
        assert_eq!(scope.evaluate(path, FILE), is_out(1), "{rule:?}");
        // What's in the folder is in, files and folders alike.
        for kind in [FILE, FOLDER] {
            assert_eq!(scope.evaluate("/a/web/dist/x", kind), is_in(2), "{rule:?}");
            assert_eq!(scope.evaluate("/a/web/dist/x/y", kind), is_in(2), "{rule:?}");
        }
    }
}

#[test]
fn a_folders_only_rule_leaves_a_file_to_the_same_name_before_it() {
    let scope = scope("dist\n!dist/");
    assert_eq!(scope.evaluate("/a/dist", FOLDER), is_out(2));
    assert_eq!(scope.evaluate("/a/dist", FILE), is_in(1));
    // The one name search asks about is a folder's.
    assert_eq!(scope.name_rule("dist"), Some(is_out(2)));
}

// ── What's inside an excluded folder ─────────────────────────────────

#[test]
fn an_excluded_folder_is_skipped_unless_a_later_line_brings_something_back() {
    let inside = |text: &str| scope(text).inside("/a/b");
    // Nothing after the exclude, so nothing in it can be in, whatever was included before.
    for text in [
        "!/a/b",
        "/a/b/c\nc\n!/a/b",
        "/a\n!b",
        "/a\n!b/",
        "/\n!/a/*",
        "!/",
        "/x",
        "",
    ] {
        assert_eq!(inside(text), Inside::Nothing, "{text:?}");
    }
    // A later line that's about somewhere else.
    for text in ["!/a/b\n/a/bc", "!/a/b\n/a/c/b", "!/a/b\n/a/c/*"] {
        assert_eq!(inside(text), Inside::Nothing, "{text:?}");
    }
    // A later line names a place in it.
    for text in ["!/a/b\n/a/b/c/d", "!/a/b\n/a/b/c\n!/a/b/c/d", "/a/b/c"] {
        assert_eq!(inside(text), Inside::Something, "{text:?}");
    }
    // Unless that place is taken out again.
    for text in [
        "!/a/b\n/a/b/c\n!/a/b/c",
        "!/a/b\n/a/b/c/d\n!c",
        "!/a/b\n/a/b/c\n!/a/b/*",
    ] {
        assert_eq!(inside(text), Inside::Nothing, "{text:?}");
    }
    // Whether these match something depends on what's there.
    for text in [
        "!/a/b\nkeep",
        "!/a/b\n*.jpg",
        "!/a/b\nkeep/",
        "!/a/b\n**/x/y",
        "!/a/b\n/a/*/keep",
        "!/a/b\n/a/**/keep",
        "!/a/b\n/**/keep/x",
        // The folder itself is in, and what's in it could still be out by name.
        "!/a/b\n/a/*",
        "/a/b\n!*.jpg",
        // In if it's a file, and nobody has looked.
        "!/a/b\n/a/b/c\n!c/",
    ] {
        assert_eq!(inside(text), Inside::Unsure, "{text:?}");
    }
}

#[test]
fn what_is_inside_is_asked_of_one_volume() {
    let text = "!secret\n[naspi]/secret/shared";
    let ask = |volume| {
        compile_on(text, volume, SENSITIVE)
            .expect("it compiles")
            .inside("/secret")
    };
    assert_eq!(ask("boot"), Inside::Nothing);
    assert_eq!(ask("smb-1"), Inside::Something);
}

#[test]
fn what_is_inside_compares_names_as_the_volume_does() {
    let text = "!/Photos\n/photos/Caf\u{e9}";
    let mac = compile_on(text, "boot", MAC).expect("it compiles");
    assert_eq!(mac.inside("/PHOTOS"), Inside::Something);
    assert_eq!(scope(text).inside("/Photos"), Inside::Nothing);
}

/// A name can be one character on disk and two in the key the rules are compared by, so a `?` that takes the
/// key out can leave the folder itself in.
#[test]
fn a_folder_with_an_accent_is_never_skipped_by_a_count_of_its_letters() {
    for (text, on_disk) in [
        ("!/a\n/a/\u{e9}\n!/a/??", "/a/\u{e9}"),
        ("!/a\n/a/x\u{e9}/b\n!/a/???", "/a/x\u{e9}/b"),
    ] {
        let scope = compile_on(text, "boot", MAC).expect("it compiles");
        assert!(scope.evaluate(on_disk, FOLDER).included, "{text:?}");
        assert_ne!(scope.inside("/a"), Inside::Nothing, "{text:?}");
    }
}

// ── Volumes ──────────────────────────────────────────────────────────

#[test]
fn a_rule_holds_only_on_its_own_volume() {
    let text = "/photos\n~/photos\n[naspi]/photos\n[naspi]/x/*/y\ndist";
    let boot = compile_on(text, "boot", SENSITIVE).expect("it compiles");
    assert_eq!(boot.evaluate("/photos/a", FILE), is_in(1));
    assert_eq!(boot.evaluate("/Users/me/photos/a", FILE), is_in(2));
    assert_eq!(boot.evaluate("/x/1/y", FILE), OUT_BY_DEFAULT);
    assert_eq!(boot.evaluate("/a/dist", FILE), is_in(5));

    let nas = compile_on(text, "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(nas.evaluate("/photos/a", FILE), is_in(3));
    assert_eq!(nas.evaluate("/Users/me/photos/a", FILE), OUT_BY_DEFAULT);
    assert_eq!(nas.evaluate("/x/1/y", FILE), is_in(4));
    assert_eq!(
        nas.evaluate("/a/dist", FILE),
        is_in(5),
        "a name with no place is on every volume"
    );
}

#[test]
fn a_volume_reached_at_two_addresses_is_one_name() {
    for id in ["smb-1", "smb-2"] {
        let scope = compile_on("[naspi]/**\n![naspi]/secret", id, SENSITIVE).expect("it compiles");
        assert_eq!(scope.evaluate("/a", FILE), is_in(1), "{id}");
        assert_eq!(scope.evaluate("/secret/a", FILE), is_out(2), "{id}");
    }
}

#[test]
fn a_volume_name_is_met_in_either_unicode_form() {
    // A person types `é` as one character, and a Mac volume can carry it as two. An exclude that
    // missed its volume over that would let the folder in.
    for (typed, label) in [("Caf\u{e9}", "Cafe\u{301}"), ("Cafe\u{301}", "Caf\u{e9}")] {
        for names in [MAC, SENSITIVE] {
            let rules = parse(&format!("![{typed}]/secret")).expect("it parses");
            let ctx = ScopeContext {
                names,
                volumes: &[VolumeLabel { label, id: "boot" }],
                ..no_home()
            };
            let scope = Scope::compile(&rules, &ctx).expect("it compiles");
            assert_eq!(scope.evaluate("/secret/a", FILE), is_out(1), "{typed:?} for {label:?}");
            assert_eq!(scope.unknown_volume_lines(), [0; 0], "{typed:?} for {label:?}");
        }
    }
}

#[test]
fn the_start_is_the_whole_scopes_not_the_volumes() {
    // The naspi rules alone start with an exclude; the scope doesn't.
    let scope = compile_on("~/\n![naspi]/junk", "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(scope.evaluate("/photos", FILE), OUT_BY_DEFAULT);
    // And the other way: the exclude that starts from everything is on another volume.
    let scope = compile_on("!~/Library\n[naspi]/photos", "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(scope.evaluate("/music", FILE), IN_BY_DEFAULT);
}

#[test]
fn a_volume_nobody_knows_is_reported_and_matches_nothing() {
    let scope = scope("~/\n[gone]/photos\n![gone]/*/x");
    assert_eq!(scope.unknown_volume_lines(), [2, 3]);
    assert_eq!(scope.evaluate("/photos", FILE), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/Users/me/a", FILE), is_in(1));
}

// ── Named sets ───────────────────────────────────────────────────────

#[test]
fn a_set_is_decided_by_the_line_that_names_it() {
    let scope = scope("~/\n!@boring\n/Users/me/a/node_modules/keep");
    assert_eq!(scope.evaluate("/Users/me/a/node_modules/x", FILE), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Caches/x", FILE), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/a/node_modules/keep", FILE), is_in(3));
}

#[test]
fn a_set_can_hold_folders_on_any_volume() {
    let text = "**\n!@private";
    let boot = compile_on(text, "boot", SENSITIVE).expect("it compiles");
    assert_eq!(boot.evaluate("/Users/me/Private/a", FILE), is_out(2));
    assert_eq!(boot.evaluate("/secret", FILE), is_in(1));
    let nas = compile_on(text, "smb-2", SENSITIVE).expect("it compiles");
    assert_eq!(nas.evaluate("/secret", FILE), is_out(2));
}

#[test]
fn a_set_with_a_folder_on_an_unknown_volume_is_reported_by_the_line_that_names_it() {
    let members = parse("[gone]/secret\n~/Private").expect("the set parses");
    let sets = [NamedSet {
        name: "private",
        members: members
            .into_iter()
            .filter_map(|rule| match rule.target {
                Target::Pattern(pattern) => Some(pattern),
                Target::Set(_) => None,
            })
            .collect(),
    }];
    let ctx = ScopeContext {
        home: Some("/Users/me"),
        sets: &sets,
        ..no_home()
    };
    let scope = Scope::compile(&parse("**\n!@private").expect("it parses"), &ctx).expect("it compiles");
    assert_eq!(scope.unknown_volume_lines(), [2]);
    // Its other members still hold.
    assert_eq!(scope.evaluate("/Users/me/Private/a", FILE), is_out(2));
}

#[test]
fn an_unknown_set_is_refused_whatever_the_volume() {
    for volume in ["boot", "smb-1"] {
        assert_eq!(
            compile_on("~/\n!@privat", volume, SENSITIVE).err(),
            Some(CompileError::UnknownSet {
                line: 2,
                name: "privat".to_string()
            })
        );
    }
}

// ── What the caller lacks ────────────────────────────────────────────

/// The names-only context a caller like search compiles under.
fn no_home() -> ScopeContext<'static> {
    ScopeContext {
        names: SENSITIVE,
        volume: "boot",
        boot_volume: "boot",
        home: None,
        volumes: &[],
        sets: &[],
    }
}

#[test]
fn a_home_rule_with_no_home_folder_is_refused() {
    let rules = parse("/a\n!~/b").expect("it parses");
    assert_eq!(
        Scope::compile(&rules, &no_home()).err(),
        Some(CompileError::NoHomeFolder { line: 2 })
    );
}

#[test]
fn a_glob_too_big_to_compile_is_refused() {
    for text in [
        format!("/a\n{}*", "x".repeat(500_000)),
        format!("/a\n/{}/*", "x".repeat(500_000)),
    ] {
        let rules = parse(&text).expect("it parses");
        assert!(matches!(
            Scope::compile(&rules, &no_home()),
            Err(CompileError::GlobTooComplex { line: 2, .. })
        ));
    }
}

// ── Rules built from raw names ───────────────────────────────────────

fn exclude(line: usize, pattern: Pattern) -> Rule {
    Rule {
        line,
        action: Action::Exclude,
        target: Target::Pattern(pattern),
    }
}

#[test]
fn a_built_name_is_taken_literally() {
    let rules = [
        exclude(1, Pattern::name("!a*[b]")),
        exclude(2, Pattern::name_glob("\\x?")),
    ];
    let scope = Scope::compile(&rules, &no_home()).expect("it compiles");
    assert_eq!(scope.evaluate("/z/!a*[b]", FILE), is_out(1));
    assert_eq!(scope.evaluate("/z/!axx[b]", FILE), IN_BY_DEFAULT);
    assert_eq!(scope.evaluate("/z/\\xy", FILE), is_out(2));
}

#[test]
fn path_text_is_a_bare_prefix_that_always_minds_case() {
    let rules = [exclude(1, Pattern::path_text("/tmp/a"))];
    let ctx = ScopeContext {
        names: MAC,
        ..no_home()
    };
    let scope = Scope::compile(&rules, &ctx).expect("it compiles");
    assert!(scope.has_path_text_rules() && !scope.has_name_rules());
    assert_eq!(scope.evaluate("/tmp/abc", FILE), is_out(1));
    assert_eq!(scope.path_text_rule("/tmp/abc"), Some(is_out(1)));
    assert_eq!(scope.path_text_rule("/TMP/abc"), None);
}

#[test]
fn a_name_asked_alone_gets_the_last_name_rule() {
    let scope = scope("!*.bundle\nKeep.bundle\n/a");
    assert!(scope.has_name_rules());
    assert_eq!(scope.name_rule("Some.bundle"), Some(is_out(1)));
    assert_eq!(scope.name_rule("Keep.bundle"), Some(is_in(2)));
    assert_eq!(scope.name_rule("a"), None);
}

mod proptests {
    use super::*;
    use proptest::prelude::*;

    /// A line over a two-letter alphabet, so random rules and random paths meet often.
    fn line() -> impl Strategy<Value = String> {
        let part = prop_oneof![4 => "[ab]", 1 => Just("*".to_string()), 1 => Just("?b".to_string())];
        let deep = prop_oneof![5 => part.clone(), 1 => Just("**".to_string())];
        let anchored = prop::collection::vec(deep, 0..4).prop_map(|parts| format!("/{}", parts.join("/")));
        let floating = prop::collection::vec(part.clone(), 1..3).prop_map(|parts| format!("**/{}", parts.join("/")));
        (any::<bool>(), prop_oneof![part, anchored, floating])
            .prop_map(|(exclude, line)| if exclude { format!("!{line}") } else { line })
    }

    fn path() -> impl Strategy<Value = String> {
        prop::collection::vec("[ab]{1,2}", 0..5).prop_map(|names| format!("/{}", names.join("/")))
    }

    /// Whether the names of a path match a pattern's parts, anything under it included: the grammar's
    /// meaning, written as plain recursion with no hash, regex, or fold.
    fn covers(parts: &[&str], names: &[&str]) -> bool {
        match (parts, names) {
            ([], _) => true,
            (["**", rest @ ..], _) => (0..=names.len()).any(|skipped| covers(rest, &names[skipped..])),
            ([part, rest @ ..], [name, below @ ..]) => {
                let fits = match *part {
                    "*" => true,
                    "?b" => name.len() == 2 && name.ends_with('b'),
                    exact => exact == *name,
                };
                fits && covers(rest, below)
            }
            (_, []) => false,
        }
    }

    fn matches(line: &str, path: &str) -> bool {
        let line = line.trim_start_matches('!');
        let floating;
        let anchored = if line.starts_with('/') || line.starts_with("**") {
            line
        } else {
            floating = format!("**/{line}");
            &floating
        };
        let split = |text: &'_ str| {
            text.split('/')
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        };
        let (parts, names) = (split(anchored), split(path));
        covers(
            &parts.iter().map(String::as_str).collect::<Vec<_>>(),
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2_000))]

        /// The compiled lookups answer what reading the lines from the top would.
        #[test]
        fn the_verdict_is_the_last_line_that_matches(lines in prop::collection::vec(line(), 0..6), path in path()) {
            let expected = match lines.iter().rposition(|line| matches(line, &path)) {
                Some(at) => Verdict { included: !lines[at].starts_with('!'), line: Some(at + 1) },
                None => Verdict { included: lines.first().is_some_and(|line| line.starts_with('!')), line: None },
            };
            prop_assert_eq!(scope(&lines.join("\n")).evaluate(&path, FILE), expected);
        }

        /// A folder called skippable holds nothing that's in, and one said to hold something does.
        #[test]
        fn what_is_inside_agrees_with_asking_every_path(
            lines in prop::collection::vec((line(), any::<bool>()), 0..6),
            folder in path(),
        ) {
            let text: Vec<String> = lines
                .into_iter()
                .map(|(line, slash)| if slash && !line.ends_with('/') { format!("{line}/") } else { line })
                .collect();
            let scope = scope(&text.join("\n"));
            let folder = folder.trim_end_matches('/');
            // Every path up to three names deeper: as deep as a line can name below its own start.
            let names = ["a", "b", "aa", "ab", "ba", "bb"];
            let mut level = vec![folder.to_string()];
            let mut any_in = false;
            for _ in 0..3 {
                level = level.iter().flat_map(|above| names.map(|name| format!("{above}/{name}"))).collect();
                any_in |= level.iter().any(|path| [FILE, FOLDER].iter().any(|&kind| scope.evaluate(path, kind).included));
            }
            match scope.inside(folder) {
                Inside::Nothing => prop_assert!(!any_in, "{:?} skips {:?}", text, folder),
                Inside::Something => prop_assert!(any_in, "{:?} looks into {:?}", text, folder),
                Inside::Unsure => {}
            }
        }
    }
}
