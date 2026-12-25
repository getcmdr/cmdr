//! The grammar: what each line reads as, and which lines are refused.

use super::*;
use crate::glob::{Segment, Token};
use crate::rule::{Action, Pattern, Place, Shape, Target};

/// The one rule `line` reads as.
fn rule(line: &str) -> Rule {
    let mut rules = parse(line).unwrap_or_else(|problems| panic!("{line:?} is refused: {problems:?}"));
    assert_eq!(rules.len(), 1, "{line:?} is one rule, got {rules:?}");
    rules.remove(0)
}

/// What the include line `line` matches.
fn shape(line: &str) -> Shape {
    match rule(line) {
        Rule {
            action: Action::Include,
            target: Target::Pattern(Pattern {
                shape,
                folders_only: false,
            }),
            ..
        } => shape,
        other => panic!("{line:?} isn't an include pattern: {other:?}"),
    }
}

/// Why `line` is refused.
fn problem(line: &str) -> LineProblem {
    let problems = match parse(line) {
        Err(problems) => problems,
        Ok(rules) => panic!("{line:?} is accepted: {rules:?}"),
    };
    assert_eq!(problems.len(), 1, "{line:?}: {problems:?}");
    problems[0].problem
}

fn name(name: &str) -> Shape {
    Shape::Name(name.to_string())
}

fn folder(place: Place, path: &str) -> Shape {
    Shape::Folder {
        place,
        path: path.to_string(),
    }
}

fn volume(label: &str) -> Place {
    Place::Volume(label.to_string())
}

fn literal(text: &str) -> Vec<Token> {
    text.chars().map(Token::Literal).collect()
}

#[test]
fn a_scope_reads_one_rule_a_line_and_keeps_the_line_numbers() {
    let rules = parse("# My projects\n\n~/projects  # mine\r\n!**/node_modules\n   \n@important\n").expect("it parses");
    let lines: Vec<_> = rules.iter().map(|rule| (rule.line, rule.action)).collect();
    assert_eq!(
        lines,
        [(3, Action::Include), (4, Action::Exclude), (6, Action::Include)]
    );
}

#[test]
fn nothing_but_comments_and_blank_lines_is_no_rules() {
    assert_eq!(parse(""), Ok(vec![]));
    assert_eq!(parse("\n  # one\n#two\n\t\n"), Ok(vec![]));
}

#[test]
fn a_hash_starts_a_comment_only_where_a_word_starts() {
    assert_eq!(shape("notes#1"), name("notes#1"));
    assert_eq!(shape("notes #1"), name("notes"));
    assert_eq!(shape("notes \\#1"), name("notes #1"));
    assert_eq!(shape("\\#notes"), name("#notes"));
}

#[test]
fn a_backslash_in_a_comment_is_only_a_comment() {
    assert_eq!(shape("notes # C:\\Users"), name("notes"));
}

#[test]
fn an_exclamation_mark_excludes() {
    let excluded = rule("!  dist");
    assert_eq!(excluded.action, Action::Exclude);
    assert_eq!(excluded.target, Target::Pattern(Pattern::name("dist")));
    assert_eq!(shape("\\!important"), name("!important"));
    assert_eq!(shape("wow!"), name("wow!"));
}

#[test]
fn a_name_matches_anywhere_however_its_written() {
    for line in ["dist", "**/dist", "**/dist/**", "**/**/dist"] {
        assert_eq!(shape(line), name("dist"), "{line:?}");
    }
    assert_eq!(shape("My photos"), name("My photos"));
}

#[test]
fn a_folder_starts_at_a_place() {
    assert_eq!(shape("/Users/me"), folder(Place::Boot, "/Users/me"));
    assert_eq!(shape("~/Library"), folder(Place::Home, "/Library"));
    assert_eq!(shape("[naspi]/photos"), folder(volume("naspi"), "/photos"));
    for root in ["/", "/**"] {
        assert_eq!(shape(root), folder(Place::Boot, ""), "{root:?}");
    }
    for root in ["~", "~/", "~/**"] {
        assert_eq!(shape(root), folder(Place::Home, ""), "{root:?}");
    }
    for root in ["[naspi]", "[naspi]/", "[naspi]/**"] {
        assert_eq!(shape(root), folder(volume("naspi"), ""), "{root:?}");
    }
}

#[test]
fn a_folder_and_everything_in_it_is_the_folder() {
    for line in ["/photos", "/photos/", "/photos/**", "/photos/**/**"] {
        assert_eq!(shape(line), folder(Place::Boot, "/photos"), "{line:?}");
    }
}

#[test]
fn a_tilde_is_home_only_on_its_own() {
    assert_eq!(shape("~$report.docx"), name("~$report.docx"));
    assert_eq!(shape("\\~"), name("~"));
}

#[test]
fn a_volume_name_escapes_its_closing_bracket() {
    assert_eq!(shape("[Disk [2\\]]/a"), folder(volume("Disk [2]"), "/a"));
    assert_eq!(shape("[a\\\\]/b"), folder(volume("a\\"), "/b"));
    assert_eq!(shape("[Macintosh HD]/a"), folder(volume("Macintosh HD"), "/a"));
    // Inside brackets the grammar's other characters are ordinary.
    assert_eq!(shape("[Q*A?/@!]/b"), folder(volume("Q*A?/@!"), "/b"));
    assert_eq!(shape("[Disk #1]/b # a comment"), folder(volume("Disk #1"), "/b"));
}

#[test]
fn a_bracket_past_the_start_is_part_of_the_name() {
    assert_eq!(shape("photos [2019]"), name("photos [2019]"));
    assert_eq!(shape("\\[2019\\]"), name("[2019]"));
}

#[test]
fn an_at_sign_names_a_set() {
    assert_eq!(rule("@important").target, Target::Set("important".to_string()));
    let boring = rule("!@boring");
    assert_eq!(boring.action, Action::Exclude);
    assert_eq!(boring.target, Target::Set("boring".to_string()));
    assert_eq!(shape("\\@types"), name("@types"));
    assert_eq!(shape("me@home"), name("me@home"));
}

#[test]
fn a_wildcard_in_a_name_is_a_name_glob() {
    let mut tokens = vec![Token::AnyRun];
    tokens.extend(literal(".tm"));
    tokens.push(Token::AnyOne);
    for line in ["*.tm?", "**/*.tm?", "**/*.tm?/**"] {
        assert_eq!(
            shape(line),
            Shape::NameGlob {
                tokens: tokens.clone(),
                either_form: true
            },
            "{line:?}"
        );
    }
}

#[test]
fn an_escaped_wildcard_is_the_character() {
    assert_eq!(shape("what\\?"), name("what?"));
    assert_eq!(shape("\\*\\*"), name("**"));
    assert_eq!(shape("/a/\\*"), folder(Place::Boot, "/a/*"));
}

#[test]
fn a_wildcard_in_a_path_is_a_path_glob() {
    assert_eq!(
        shape("/a/**/b*"),
        Shape::PathGlob {
            place: Some(Place::Boot),
            segments: vec![
                Segment::Name(literal("a")),
                Segment::AnyDepth,
                Segment::Name(vec![Token::Literal('b'), Token::AnyRun]),
            ]
        }
    );
    assert_eq!(
        shape("**/a/b"),
        Shape::PathGlob {
            place: None,
            segments: vec![Segment::Name(literal("a")), Segment::Name(literal("b"))]
        }
    );
    assert_eq!(
        shape("**"),
        Shape::PathGlob {
            place: None,
            segments: vec![]
        }
    );
}

#[test]
fn an_escaped_space_survives_the_trim() {
    assert_eq!(shape("  dist  "), name("dist"));
    assert_eq!(shape("dist\\ "), name("dist "));
    assert_eq!(shape("\\ dist"), name(" dist"));
}

#[test]
fn any_blank_can_be_escaped_since_any_blank_is_trimmed() {
    // ⌥Space types a no-break space on a Mac, so names do end in one. Trimmed, the line would read as
    // the folder next to it.
    for blank in ['\u{a0}', '\t', '\u{3000}'] {
        assert_eq!(shape(&format!("dist{blank}")), name("dist"), "{blank:?}");
        assert_eq!(
            shape(&format!("~/dist\\{blank}")),
            folder(Place::Home, &format!("/dist{blank}")),
            "{blank:?}"
        );
        assert_eq!(
            shape(&format!("a\\{blank}#1")),
            name(&format!("a{blank}#1")),
            "{blank:?}"
        );
    }
}

#[test]
fn a_line_that_cant_be_used_says_why() {
    use LineProblem::*;
    for (line, why) in [
        ("!", NothingToExclude),
        ("!  # nothing", NothingToExclude),
        ("!!dist", RepeatedExclude),
        ("C:\\Users", UnknownEscape),
        ("dist\\", UnknownEscape),
        ("[naspi/photos", UnclosedVolumeName),
        ("[naspi\\]/photos", UnclosedVolumeName),
        ("[]/photos", EmptyVolumeName),
        ("[ ]/photos", EmptyVolumeName),
        ("[naspi]photos", NoSlashAfterVolume),
        ("@", InvalidSetName),
        ("@boring/dist", InvalidSetName),
        ("@boring things", InvalidSetName),
        ("photos/2019", RelativePath),
        ("node_modules/**", RelativePath),
        ("C:/Users", DriveLetter),
        ("/a//b", EmptyPathPart),
        ("//server/share", EmptyPathPart),
        ("**//a", EmptyPathPart),
        ("/a/../b", DotPathPart),
        ("/a/.", DotPathPart),
        ("..", DotPathPart),
    ] {
        assert_eq!(problem(line), why, "{line:?}");
    }
}

/// Whether `line`, with or without its last `/`, reads as one pattern but for the "folders only".
fn is_folders_only(line: &str) -> bool {
    let pattern = |line: &str| match rule(line).target {
        Target::Pattern(pattern) => pattern,
        other => panic!("{line:?} isn't a pattern: {other:?}"),
    };
    let (with, without) = (pattern(line), pattern(line.trim_end_matches('/')));
    assert_eq!(with.shape, without.shape, "{line:?}");
    assert!(!without.folders_only, "{line:?}");
    with.folders_only
}

#[test]
fn a_slash_after_a_name_or_a_glob_means_folders_only() {
    for line in [
        "dist/",
        "!dist/",
        "*.tmp/",
        "**/dist/",
        "**/",
        "**/web/dist/",
        "/a/*/",
        "~/**/b/",
        "[naspi]/a?/",
    ] {
        assert!(is_folders_only(line), "{line:?}");
    }
    // A whole path names one entry, whatever kind it is, so there the slash says nothing.
    for line in ["/photos/", "~/photos/", "[naspi]/photos/"] {
        assert!(!is_folders_only(line), "{line:?}");
    }
    // And an escaped one isn't a thing: no name holds a slash.
    assert_eq!(problem("dist\\/"), LineProblem::UnknownEscape);
}

#[test]
fn a_windows_drive_letter_is_refused_as_one() {
    // Its own problem, so an editor can offer `[C:]/Users`. Read as a folder named `C:`, a `!C:/`
    // would leave out nothing and say nothing.
    for line in ["C:/", "!C:/", "c:/Users", "Z:/a/*"] {
        assert_eq!(problem(line), LineProblem::DriveLetter, "{line:?}");
    }
    assert_eq!(shape("C:"), name("C:"));
    assert_eq!(shape("**/C:"), name("C:"));
    assert_eq!(shape("[C:]/Users"), folder(volume("C:"), "/Users"));
}

#[test]
fn a_character_can_be_written_by_its_number() {
    assert_eq!(shape("a\\u{a}b"), name("a\nb"));
    assert_eq!(shape("/a\\u{D}"), folder(Place::Boot, "/a\r"));
    // It's that character and never what the grammar makes of it.
    assert_eq!(shape("\\u{2a}.tmp\\u{20}"), name("*.tmp "));
    for line in [
        "\\u",
        "\\ua",
        "\\u{",
        "\\u{a",
        "\\u{}",
        "\\u{g}",
        "\\u{+a}",
        "\\u{d800}",
        "\\u{0000041}",
        // No name holds these.
        "\\u{2f}",
        "\\u{0}",
        "C:\\users",
    ] {
        assert_eq!(problem(line), LineProblem::UnknownEscape, "{line:?}");
    }
}

#[test]
fn every_unusable_line_is_reported_and_no_rule_survives_one() {
    // A scope with a bad line never applies, so the good lines don't come back beside it.
    assert_eq!(
        parse("~/ok\n!\n\n[oops\n!dist"),
        Err(vec![
            InvalidLine {
                line: 2,
                problem: LineProblem::NothingToExclude
            },
            InvalidLine {
                line: 4,
                problem: LineProblem::UnclosedVolumeName
            },
        ])
    );
}

mod proptests {
    use super::*;
    use proptest::prelude::*;

    /// `text` with every character the grammar gives a meaning escaped.
    fn escaped(text: &str) -> String {
        text.chars()
            .flat_map(|c| {
                let read = "\\!#@[]*?~".contains(c) || c.is_whitespace();
                read.then_some('\\').into_iter().chain([c])
            })
            .collect()
    }

    proptest! {
        /// Any name can be written down, and reads back as itself.
        #[test]
        fn an_escaped_name_reads_back(raw in r"[a\\!#@\[\]*?~. \t\u{a0}é-]{1,12}") {
            prop_assume!(raw != "." && raw != "..");
            prop_assert_eq!(shape(&escaped(&raw)), name(&raw));
        }

        /// So can any volume name.
        #[test]
        fn an_escaped_volume_name_reads_back(raw in r"[a\\!#@\[\]*?~/. \t\u{a0}é-]{1,12}") {
            prop_assume!(!raw.trim().is_empty());
            prop_assert_eq!(shape(&format!("[{}]/x", escaped(&raw))), folder(volume(&raw), "/x"));
        }

        /// Whatever is typed, each line is one rule, one problem, or blank, in line order.
        #[test]
        fn a_line_is_a_rule_a_problem_or_blank(text in r"([!@#\[\]\\~*?/.a \t]{0,8}\n){0,6}") {
            let lines: Vec<usize> = match parse(&text) {
                Ok(rules) => rules.iter().map(|rule| rule.line).collect(),
                Err(problems) => problems.iter().map(|problem| problem.line).collect(),
            };
            prop_assert!(lines.is_sorted_by(|a, b| a < b), "{:?}", lines);
            prop_assert!(lines.iter().all(|&line| (1..=text.lines().count()).contains(&line)));
        }
    }
}
