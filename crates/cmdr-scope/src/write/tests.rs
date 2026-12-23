//! The lines Cmdr writes: each means its own folder, and reads well.

use super::*;
use crate::fold::{NameComparison, NameFold};
use crate::parse::parse;
use crate::scope::{Scope, VolumeLabel};

const BOOT: &str = "boot";
const NAS: &str = "smb-1";

/// A context for `volume`, where `label` is the NAS's name.
fn on<'a>(volume: &'a str, volumes: &'a [VolumeLabel<'a>]) -> ScopeContext<'a> {
    ScopeContext {
        names: NameComparison {
            case_insensitive: false,
            fold: NameFold::Exact,
        },
        volume,
        boot_volume: BOOT,
        home: Some("/Users/me"),
        volumes,
        sets: &[],
    }
}

const VOLUMES: &[VolumeLabel<'static>] = &[
    VolumeLabel {
        label: "Macintosh HD",
        id: BOOT,
    },
    VolumeLabel {
        label: "naspi",
        id: NAS,
    },
];

fn exclude(path: &str, volume: &str) -> String {
    folder_line(Action::Exclude, path, &on(volume, VOLUMES)).expect("it can be written")
}

#[test]
fn a_plain_folder_is_written_plainly() {
    assert_eq!(exclude("/srv/web", BOOT), "!/srv/web");
    assert_eq!(exclude("/srv/web/", BOOT), "!/srv/web");
    assert_eq!(exclude("/Users/me/My photos", BOOT), "!~/My photos");
    assert_eq!(exclude("/photos/2019", NAS), "![naspi]/photos/2019");
    assert_eq!(
        folder_line(Action::Include, "/srv", &on(BOOT, VOLUMES)).as_deref(),
        Ok("/srv")
    );
}

#[test]
fn the_roots_are_folders_too() {
    assert_eq!(exclude("/", BOOT), "!/");
    assert_eq!(exclude("/Users/me", BOOT), "!~/");
    assert_eq!(exclude("/", NAS), "![naspi]/");
}

#[test]
fn only_the_boot_volume_has_the_home_folder() {
    assert_eq!(exclude("/Users/me/a", NAS), "![naspi]/Users/me/a");
    assert_eq!(exclude("/Users/merle", BOOT), "!/Users/merle");
}

#[test]
fn what_means_something_is_escaped_and_nothing_else_is() {
    assert_eq!(exclude("/a*/what?/b\\c", BOOT), "!/a\\*/what\\?/b\\\\c");
    assert_eq!(exclude("/Acme #2/x#3/#4", BOOT), "!/Acme \\#2/x#3/#4");
    assert_eq!(exclude("/ a /b  ", BOOT), "!/ a /b \\ ");
    assert_eq!(exclude("/!a/@b/[c]/~", BOOT), "!/!a/@b/[c]/~");
    assert_eq!(exclude("/a\nb/c\r", BOOT), "!/a\\u{a}b/c\\u{d}");

    let odd = [VolumeLabel {
        label: "Disk ]1\\ #*",
        id: NAS,
    }];
    assert_eq!(
        folder_line(Action::Exclude, "/a", &on(NAS, &odd)).as_deref(),
        Ok("![Disk \\]1\\\\ #*]/a")
    );
}

#[test]
fn a_path_no_volume_holds_is_refused() {
    for path in ["", "a", "a/b", "//", "/a//b", "/a/./b", "/a/..", "/a\0b"] {
        assert_eq!(
            folder_line(Action::Exclude, path, &on(BOOT, VOLUMES)),
            Err(UnwritableFolder::NotAVolumePath),
            "{path:?}"
        );
    }
}

#[test]
fn a_volume_with_no_name_is_refused() {
    let blank = [VolumeLabel { label: " ", id: NAS }];
    for volumes in [&[][..], &blank[..]] {
        assert_eq!(
            folder_line(Action::Exclude, "/a", &on(NAS, volumes)),
            Err(UnwritableFolder::UnnamedVolume)
        );
    }
}

#[test]
fn a_share_at_two_addresses_is_covered_at_both() {
    let volumes = [
        VolumeLabel {
            label: "naspi",
            id: NAS,
        },
        VolumeLabel {
            label: "naspi",
            id: "smb-2",
        },
    ];
    let line = folder_line(Action::Exclude, "/secret", &on(NAS, &volumes)).expect("it can be written");
    for volume in [NAS, "smb-2"] {
        let scope = Scope::compile(&parse(&line).expect("it parses"), &on(volume, &volumes)).expect("it compiles");
        assert!(!scope.evaluate("/secret/a", false).included, "{volume}");
    }
}

mod proptests {
    use super::*;
    use proptest::prelude::*;

    /// A name of the characters the grammar reads, the ones a line can't hold, and a few plain ones.
    fn name() -> impl Strategy<Value = String> {
        r"[ab\\!#@\[\]*?~.:u{}^$ \t\n\r\u{a0}\u{2028}\u{e9}-]{1,6}"
            .prop_filter("no name is a dot part", |name| name != "." && name != "..")
    }

    fn path() -> impl Strategy<Value = String> {
        (any::<bool>(), prop::collection::vec(name(), 0..4)).prop_map(|(at_home, names)| {
            let home = if at_home { "/Users/me" } else { "" };
            match (home, names.join("/").as_str()) {
                ("", below) => format!("/{below}"),
                (home, "") => home.to_string(),
                (home, below) => format!("{home}/{below}"),
            }
        })
    }

    /// Paths that a wildcard, a cut escape, or a lost blank would confuse with `path`.
    fn neighbors(path: &str) -> Vec<String> {
        let mut near: Vec<String> = ["a", " ", "\\", "#", "*"]
            .iter()
            .map(|more| format!("{path}{more}"))
            .collect();
        let chars: Vec<char> = path.chars().collect();
        for at in 1..chars.len() {
            let with = |middle: &[char]| {
                [&chars[..at], middle, &chars[at + 1..]]
                    .concat()
                    .into_iter()
                    .collect::<String>()
            };
            near.push(with(&[]));
            near.push(with(&['a']));
            near.push(with(&['a', 'b']));
            near.push(chars[..at].iter().collect());
        }
        near.push(format!("/a{path}"));
        near
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2_000))]

        /// Whatever a folder and its volume are called, the line parses, in a text with lines around it
        /// and either kind of line end, and matches the folder, what's in it, and no neighbor.
        #[test]
        fn a_written_line_means_exactly_its_folder(
            folder in path(),
            on_nas in any::<bool>(),
            label in name(),
            line_end in prop_oneof![Just("\n"), Just("\r\n"), Just("")],
        ) {
            prop_assume!(!label.trim().is_empty());
            let volumes = [
                VolumeLabel { label: "Macintosh HD", id: BOOT },
                VolumeLabel { label: &label, id: NAS },
            ];
            let ctx = on(if on_nas { NAS } else { BOOT }, &volumes);
            let line = folder_line(Action::Include, &folder, &ctx).expect("it can be written");
            prop_assert_eq!(line.lines().count(), 1, "{:?}", line);

            let text = format!("[other]/x\n{line}{line_end}");
            let rules = parse(&text);
            prop_assert!(rules.is_ok(), "{:?} is refused: {:?}", line, rules);
            let scope = Scope::compile(&rules.expect("checked above"), &ctx).expect("it compiles");

            let inside = format!("{}/", folder.trim_end_matches('/'));
            for path in [folder.clone(), format!("{inside}a"), format!("{inside}*/b")] {
                for is_folder in [false, true] {
                    prop_assert_eq!(scope.evaluate(&path, is_folder).line, Some(2), "{:?} misses {:?}", line, path);
                }
            }
            for near in neighbors(&folder) {
                let near = near.trim_end_matches('/');
                let expected = near == folder.trim_end_matches('/') || near.starts_with(&inside);
                prop_assert_eq!(scope.evaluate(near, true).included, expected, "{:?} on {:?}", line, near);
            }
            // And it's the volume's alone.
            let elsewhere = Scope::compile(&parse(&line).expect("it parsed"), &on("elsewhere", &volumes)).expect("it compiles");
            prop_assert!(!elsewhere.evaluate(&folder, true).included);
        }
    }
}
