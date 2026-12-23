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
    assert_eq!(scope.evaluate("/Users/me/projects/a"), is_in(1));
    assert_eq!(scope.evaluate("/Users/me/music"), OUT_BY_DEFAULT);
}

#[test]
fn a_scope_that_starts_with_an_exclude_starts_from_everything() {
    let scope = scope("# all but these\n!dist\n~/projects");
    assert_eq!(scope.evaluate("/etc/hosts"), IN_BY_DEFAULT);
    assert_eq!(scope.evaluate("/etc/dist"), is_out(2));
}

#[test]
fn a_later_exclude_doesnt_change_the_start() {
    assert_eq!(scope("~/projects\n!dist").evaluate("/etc/hosts"), OUT_BY_DEFAULT);
}

#[test]
fn an_empty_scope_holds_nothing() {
    for text in ["", "# nothing yet"] {
        assert_eq!(scope(text).evaluate("/etc/hosts"), OUT_BY_DEFAULT, "{text:?}");
    }
}

#[test]
fn a_folder_inside_an_excluded_one_can_be_included_again() {
    // gitignore can't: it stops at the excluded parent. A rule here meets the whole path.
    let scope = scope("~/\n!~/Library\n~/Library/Mobile Documents\n!**/node_modules");
    assert_eq!(scope.evaluate("/Users/me/notes.txt"), is_in(1));
    assert_eq!(scope.evaluate("/Users/me/Library"), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Library/Logs/a.log"), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Library/Mobile Documents"), is_in(3));
    assert_eq!(scope.evaluate("/Users/me/Library/Mobile Documents/a/b"), is_in(3));
    assert_eq!(
        scope.evaluate("/Users/me/Library/Mobile Documents/a/node_modules/b"),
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
                scope(&format!("{first}\n!{last}")).evaluate(path),
                is_out(2),
                "{first} then !{last}"
            );
            assert_eq!(
                scope(&format!("!{first}\n{last}")).evaluate(path),
                is_in(2),
                "!{first} then {last}"
            );
        }
    }
}

#[test]
fn a_folder_rule_ends_where_a_name_ends() {
    let scope = scope("/tmp/a");
    assert_eq!(scope.evaluate("/tmp/a"), is_in(1));
    assert_eq!(scope.evaluate("/tmp/a/b"), is_in(1));
    assert_eq!(scope.evaluate("/tmp/a/"), is_in(1));
    assert_eq!(scope.evaluate("/tmp/abc"), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/tmp"), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/x/tmp/a"), OUT_BY_DEFAULT);
}

#[test]
fn a_name_rule_covers_the_entry_and_everything_in_it() {
    let scope = scope("**\n!dist");
    assert_eq!(scope.evaluate("/a/dist"), is_out(2));
    assert_eq!(scope.evaluate("/a/dist/b/c"), is_out(2));
    assert_eq!(scope.evaluate("/a/dist2"), is_in(1));
}

#[test]
fn a_root_rule_covers_the_root_itself() {
    for text in ["/", "[Macintosh HD]/**", "**"] {
        assert_eq!(scope(text).evaluate("/"), is_in(1), "{text:?}");
        assert_eq!(scope(text).evaluate("/a/b"), is_in(1), "{text:?}");
    }
}

#[test]
fn wildcards_stay_inside_a_name_and_two_stars_cross_folders() {
    let one = scope("/a/*/c");
    assert_eq!(one.evaluate("/a/b/c"), is_in(1));
    assert_eq!(one.evaluate("/a/b/c/d"), is_in(1));
    assert_eq!(one.evaluate("/a/b/x/c"), OUT_BY_DEFAULT);
    assert_eq!(one.evaluate("/a/c"), OUT_BY_DEFAULT);

    let any = scope("/a/**/c");
    for path in ["/a/c", "/a/b/c", "/a/b/x/c/d"] {
        assert_eq!(any.evaluate(path), is_in(1), "{path:?}");
    }
    assert_eq!(any.evaluate("/ac"), OUT_BY_DEFAULT);
    assert_eq!(any.evaluate("/a/bc"), OUT_BY_DEFAULT);

    let floating = scope("**/web/dist");
    assert_eq!(floating.evaluate("/web/dist"), is_in(1));
    assert_eq!(floating.evaluate("/x/y/web/dist/z"), is_in(1));
    assert_eq!(floating.evaluate("/x/myweb/dist"), OUT_BY_DEFAULT);

    let single = scope("photo-?");
    assert_eq!(single.evaluate("/a/photo-1/b"), is_in(1));
    assert_eq!(single.evaluate("/a/photo-12"), OUT_BY_DEFAULT);
}

#[test]
fn a_wildcard_reaches_a_newline() {
    assert_eq!(scope("*.tmp").evaluate("/a/b\nc.tmp"), is_in(1));
    assert_eq!(scope("/a/b*").evaluate("/a/b\nc/d"), is_in(1));
}

#[test]
fn an_escaped_wildcard_matches_only_itself() {
    let scope = scope("what\\?\n/a/\\*/b*");
    assert_eq!(scope.evaluate("/x/what?"), is_in(1));
    assert_eq!(scope.evaluate("/x/whats"), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/a/*/b"), is_in(2));
    assert_eq!(scope.evaluate("/a/x/b"), OUT_BY_DEFAULT);
}

#[test]
fn case_counts_only_when_the_caller_says_so() {
    let text = "/Srv/Web\nDist\n*.TMP\n/a/B*/c";
    let paths = [("/srv/web/x", 1), ("/x/dist", 2), ("/x/a.tmp", 3), ("/A/bb/C", 4)];
    let folding = compile_on(text, "boot", MAC).expect("it compiles");
    for (path, line) in paths {
        assert_eq!(folding.evaluate(path), is_in(line), "{path:?}");
        assert_eq!(scope(text).evaluate(path), OUT_BY_DEFAULT, "{path:?}");
    }
    assert_eq!(scope(text).evaluate("/Srv/Web/x"), is_in(1));

    // A person's choice holds on a volume whose own fold keeps case.
    let linux = NameComparison {
        case_insensitive: true,
        fold: NameFold::Exact,
    };
    let folding = compile_on(text, "boot", linux).expect("it compiles");
    for (path, line) in paths {
        assert_eq!(folding.evaluate(path), is_in(line), "{path:?}");
    }
}

#[test]
fn on_a_mac_every_kind_of_rule_meets_both_unicode_forms() {
    // APFS keeps whichever form a name was written in, so a rule typed in one has to find the other.
    for rule in ["Café", "Café*", "/Café/a", "/Café/*"] {
        for typed in [rule.to_string(), rule.replace('\u{e9}', "e\u{301}")] {
            let scope = compile_on(&typed, "boot", MAC).expect("it compiles");
            for path in ["/Caf\u{e9}/a", "/Cafe\u{301}/a"] {
                assert_eq!(scope.evaluate(path), is_in(1), "{typed:?} on {path:?}");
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
        assert_eq!(scope.evaluate("/caf\u{e9}/a"), is_in(1), "{rule:?}");
        assert_eq!(scope.evaluate("/cafe\u{301}/a"), OUT_BY_DEFAULT, "{rule:?}");
    }
}

// ── Volumes ──────────────────────────────────────────────────────────

#[test]
fn a_rule_holds_only_on_its_own_volume() {
    let text = "/photos\n~/photos\n[naspi]/photos\n[naspi]/x/*/y\ndist";
    let boot = compile_on(text, "boot", SENSITIVE).expect("it compiles");
    assert_eq!(boot.evaluate("/photos/a"), is_in(1));
    assert_eq!(boot.evaluate("/Users/me/photos/a"), is_in(2));
    assert_eq!(boot.evaluate("/x/1/y"), OUT_BY_DEFAULT);
    assert_eq!(boot.evaluate("/a/dist"), is_in(5));

    let nas = compile_on(text, "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(nas.evaluate("/photos/a"), is_in(3));
    assert_eq!(nas.evaluate("/Users/me/photos/a"), OUT_BY_DEFAULT);
    assert_eq!(nas.evaluate("/x/1/y"), is_in(4));
    assert_eq!(
        nas.evaluate("/a/dist"),
        is_in(5),
        "a name with no place is on every volume"
    );
}

#[test]
fn a_volume_reached_at_two_addresses_is_one_name() {
    for id in ["smb-1", "smb-2"] {
        let scope = compile_on("[naspi]/**\n![naspi]/secret", id, SENSITIVE).expect("it compiles");
        assert_eq!(scope.evaluate("/a"), is_in(1), "{id}");
        assert_eq!(scope.evaluate("/secret/a"), is_out(2), "{id}");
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
            assert_eq!(scope.evaluate("/secret/a"), is_out(1), "{typed:?} for {label:?}");
            assert_eq!(scope.unknown_volume_lines(), [0; 0], "{typed:?} for {label:?}");
        }
    }
}

#[test]
fn the_start_is_the_whole_scopes_not_the_volumes() {
    // The naspi rules alone start with an exclude; the scope doesn't.
    let scope = compile_on("~/\n![naspi]/junk", "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(scope.evaluate("/photos"), OUT_BY_DEFAULT);
    // And the other way: the exclude that starts from everything is on another volume.
    let scope = compile_on("!~/Library\n[naspi]/photos", "smb-1", SENSITIVE).expect("it compiles");
    assert_eq!(scope.evaluate("/music"), IN_BY_DEFAULT);
}

#[test]
fn a_volume_nobody_knows_is_reported_and_matches_nothing() {
    let scope = scope("~/\n[gone]/photos\n![gone]/*/x");
    assert_eq!(scope.unknown_volume_lines(), [2, 3]);
    assert_eq!(scope.evaluate("/photos"), OUT_BY_DEFAULT);
    assert_eq!(scope.evaluate("/Users/me/a"), is_in(1));
}

// ── Named sets ───────────────────────────────────────────────────────

#[test]
fn a_set_is_decided_by_the_line_that_names_it() {
    let scope = scope("~/\n!@boring\n/Users/me/a/node_modules/keep");
    assert_eq!(scope.evaluate("/Users/me/a/node_modules/x"), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/Caches/x"), is_out(2));
    assert_eq!(scope.evaluate("/Users/me/a/node_modules/keep"), is_in(3));
}

#[test]
fn a_set_can_hold_folders_on_any_volume() {
    let text = "**\n!@private";
    let boot = compile_on(text, "boot", SENSITIVE).expect("it compiles");
    assert_eq!(boot.evaluate("/Users/me/Private/a"), is_out(2));
    assert_eq!(boot.evaluate("/secret"), is_in(1));
    let nas = compile_on(text, "smb-2", SENSITIVE).expect("it compiles");
    assert_eq!(nas.evaluate("/secret"), is_out(2));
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
    assert_eq!(scope.evaluate("/Users/me/Private/a"), is_out(2));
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
    assert_eq!(scope.evaluate("/z/!a*[b]"), is_out(1));
    assert_eq!(scope.evaluate("/z/!axx[b]"), IN_BY_DEFAULT);
    assert_eq!(scope.evaluate("/z/\\xy"), is_out(2));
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
    assert_eq!(scope.evaluate("/tmp/abc"), is_out(1));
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
            prop_assert_eq!(scope(&lines.join("\n")).evaluate(&path), expected);
        }
    }
}
