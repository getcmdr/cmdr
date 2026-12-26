//! One definition of "never grantable", held over one corpus: what a grant leaves out is exactly what
//! the content and write gates refuse, plus other apps' containers, which only a grant leaves out.

use super::*;
use crate::test_support::TestDir;

/// Places of every kind, and ordinary ones beside them, on each OS's home.
const CORPUS: &[(&str, Option<NeverKind>)] = &[
    ("/Users/someone/.ssh", Some(NeverKind::Credentials)),
    ("/Users/someone/.ssh/id_ed25519", Some(NeverKind::Credentials)),
    ("/Users/someone/Projects/x/.git/config", Some(NeverKind::Credentials)),
    ("/Users/someone/Projects/x/.env", Some(NeverKind::Credentials)),
    (
        "/Users/someone/Library/Keychains/login.keychain-db",
        Some(NeverKind::Credentials),
    ),
    (
        "/Users/someone/Library/Containers/com.bitwarden.desktop/Data/x",
        Some(NeverKind::Credentials),
    ),
    ("/Users/someone/Library/Safari/History.db", Some(NeverKind::BrowserData)),
    (
        "/home/someone/.config/google-chrome/Default",
        Some(NeverKind::BrowserData),
    ),
    ("/Users/someone/Library/Mail/V10/x.emlx", Some(NeverKind::MessageStore)),
    ("/Users/someone/Library/Messages/chat.db", Some(NeverKind::MessageStore)),
    (
        "/Users/someone/Library/Application Support/com.veszelovszki.cmdr/mcp.token",
        Some(NeverKind::CmdrData),
    ),
    ("/Users/someone/Library/Containers", Some(NeverKind::AppContainer)),
    (
        "/Users/someone/library/containers/com.example.app/Data/x",
        Some(NeverKind::AppContainer),
    ),
    (
        "/Users/someone/Library/Group Containers/group.com.example/x.sqlite",
        Some(NeverKind::AppContainer),
    ),
    (
        "/Volumes/Backup/Users/someone/Library/Containers/a/x",
        Some(NeverKind::AppContainer),
    ),
    ("/Users/someone/Projects/library/containers/mod.rs", None),
    ("/Users/someone/Projects/x/.git", None),
    ("/Users/someone/Projects/x/src/main.rs", None),
    ("/Users/someone/Documents/notes/a.md", None),
    ("/Users/someone/Library/Preferences/x.plist", None),
    ("/home/someone/photos/a.jpg", None),
];

#[test]
fn a_grant_leaves_out_what_the_gates_refuse_and_app_containers_besides() {
    let never = AppNeverGrantable::of(None, &[], None);
    for (path, want) in CORPUS {
        assert_eq!(never.judge(path), *want, "{path}");
        // A read, and either end of a write, by the same rules on the same text. The gates resolve
        // links besides, so only their name half is compared: none of these places exists here.
        let gated = check_rules(path, None, &[]);
        let refuses = !matches!(want, None | Some(NeverKind::AppContainer));
        assert_eq!(gated.is_err(), refuses, "the gates' rules on {path}: {gated:?}");
        let source = gate_on(path, None, &[]);
        assert_eq!(
            matches!(source, Err(GateStop::Protected(_))),
            refuses,
            "a read or a write's source at {path}: {source:?}"
        );
        let target = write_gate_on(path, None, &[]);
        assert_eq!(
            matches!(target, Err(WriteStop::Protected(_))),
            refuses,
            "a write's target at {path}: {target:?}"
        );
    }
}

/// A Mac reaches the corpus through its own home too, wherever that is.
#[test]
fn containers_in_an_unusual_home_are_still_never_grantable() {
    let never = AppNeverGrantable::of(None, &[], Some(PathBuf::from("/data/homes/someone")));
    assert_eq!(
        never.judge("/data/homes/someone/Library/Containers/com.example.app"),
        Some(NeverKind::AppContainer)
    );
    assert_eq!(
        never.judge("/data/homes/other/Library/Containers/com.example.app"),
        None
    );
}

#[test]
fn a_custom_data_dir_is_never_grantable_by_either_spelling() {
    let dir = TestDir::new("never-data-dir");
    let real = dir.canonicalize().expect("a real path");
    let never = AppNeverGrantable::of(Some(dir.to_path_buf()), &[], None);
    for spelled in [dir.to_path_buf(), real] {
        let text = spelled.join("agent.db").to_string_lossy().into_owned();
        assert_eq!(never.judge(&text), Some(NeverKind::CmdrData), "{text}");
    }
}

/// The predicate judges a NAME: a place that isn't there reads as one that is.
#[test]
fn whether_the_place_exists_never_changes_the_answer() {
    let dir = TestDir::new("never-existence");
    let place = dir.join(".ssh").join("id");
    let text = place.to_string_lossy().into_owned();
    let never = AppNeverGrantable::of(None, &[], None);
    let missing = never.judge(&text);
    std::fs::create_dir_all(place.parent().expect("a parent")).expect("a folder");
    std::fs::write(&place, "x").expect("a file");
    assert_eq!(missing, Some(NeverKind::Credentials));
    assert_eq!(never.judge(&text), missing);
}
