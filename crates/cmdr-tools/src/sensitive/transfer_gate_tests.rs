//! The gate on writes that move existing things: a SOURCE is judged as the read gate judges it
//! (a copy out of `~/.ssh` is a read by another name), a folder's protected CONTENTS are left out
//! by name alone, and a place's physical identity tells a swapped link from the same folder.
#![cfg(unix)]

use std::os::unix::fs::symlink;

use super::*;
use crate::test_support::TestDir;

fn as_source(path: &str) -> Result<(), WriteStop> {
    write_source_gate_on(path, None, &[])
}

#[test]
fn a_source_the_read_rules_protect_can_not_be_copied_moved_compressed_or_renamed_out() {
    for (path, why) in [
        ("/Users/someone/.ssh/id_rsa", Protected::Credentials),
        ("/Users/someone/.ssh", Protected::Credentials),
        ("/home/someone/.aws/credentials", Protected::Credentials),
        ("/Users/someone/projects/app/.env", Protected::Credentials),
        ("/Users/someone/.npmrc", Protected::Credentials),
        (
            "/Users/someone/Library/Application Support/com.veszelovszki.cmdr/mcp.token",
            Protected::CmdrData,
        ),
    ] {
        assert_eq!(as_source(path), Err(WriteStop::Protected(why)), "{path}");
    }
    assert_eq!(as_source("/Users/someone/Documents/notes.txt"), Ok(()));
}

#[test]
fn a_source_in_an_autostart_place_is_not_protected_from_being_moved_away() {
    // Taking a launch agent OUT of the place that runs it disables it; only a new entry there is the risk.
    assert_eq!(as_source("/Users/someone/Library/LaunchAgents/com.x.plist"), Ok(()));
}

#[test]
fn a_link_into_credentials_is_refused_as_a_source_whichever_end_is_named() {
    let dir = TestDir::new(&format!("source_gate_link_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("home/.ssh")).expect("keys");
    std::fs::write(dir.join("home/.ssh/id_rsa"), "private").expect("a key");
    std::fs::create_dir_all(dir.join("docs")).expect("docs");
    symlink(dir.join("home/.ssh"), dir.join("docs/innocent")).expect("a link");
    symlink(dir.join("home/.ssh/id_rsa"), dir.join("docs/shortcut")).expect("a link to the key");

    for through in ["docs/innocent", "docs/innocent/id_rsa", "docs/shortcut"] {
        let text = cmdr_fs::app_path::app_text::of_native(&dir.join(through)).expect("plain text");
        assert_eq!(
            write_source_gate_on(&text, None, &[]),
            Err(WriteStop::Protected(Protected::Credentials)),
            "{through}"
        );
    }
    let fine = cmdr_fs::app_path::app_text::of_native(&dir.join("docs")).expect("plain text");
    assert_eq!(write_source_gate_on(&fine, None, &[]), Ok(()));
}

#[test]
fn a_source_nothing_can_place_fails_closed() {
    assert_eq!(as_source("relative/thing"), Err(WriteStop::Unchecked));
}

fn lands_text(path: &str, is_directory: bool) -> bool {
    lands_in_on(path, is_directory, None, &[]).any()
}

#[test]
fn an_entry_landing_in_autostart_or_protected_ground_is_left_out_by_its_landing_path() {
    // A folder merging into a person's repo or home lands each child at its own path: judged there.
    for (path, is_directory) in [
        ("/Users/someone/code/app/.git/hooks", true),
        ("/Users/someone/code/app/.git/hooks/post-checkout", false),
        ("/Users/someone/Library/LaunchAgents", true),
        ("/Users/someone/Library/LaunchAgents/com.example.plist", false),
        ("/home/someone/.config/autostart/x.desktop", false),
        ("/Users/someone/.ssh/authorized_keys", false),
        ("/Users/someone/code/app/.env", false),
        ("/Users/someone/Library/Application Support/com.veszelovszki.cmdr", true),
    ] {
        assert!(lands_text(path, is_directory), "{path}");
    }
    for (path, is_directory) in [
        // A repo's `.git` itself is walked: only what lands under its hooks is the risk.
        ("/Users/someone/code/app/.git", true),
        ("/Users/someone/code/app/.git/HEAD", false),
        ("/Users/someone/code/app/main.rs", false),
        ("/Users/someone/Library", true),
    ] {
        assert!(!lands_text(path, is_directory), "{path}");
    }
    // Each landing names its real kind: a repo's hooks run code, keys are private, Cmdr's data is its own.
    let kinds = |path: &str, is_directory: bool| lands_in_on(path, is_directory, None, &[]);
    assert_eq!(
        kinds("/Users/someone/code/app/.git/hooks", true),
        Grounds {
            autostart: true,
            repo_hooks: true,
            ..Grounds::NONE
        },
        "a repo's hooks run only inside that repo"
    );
    for os_place in [
        ("/home/someone/.config/systemd/user", true),
        ("/Users/someone/Library/LaunchAgents", true),
        ("/Users/someone/code/app/.husky", true),
    ] {
        let found = kinds(os_place.0, os_place.1);
        assert!(found.autostart, "{os_place:?}");
    }
    // An OS place is read by path, so no fresh-folder exemption: `repo_hooks` stays off.
    assert!(!kinds("/home/someone/.config/systemd/user", true).repo_hooks);
    assert!(!kinds("/Users/someone/Library/LaunchAgents", true).repo_hooks);
    assert!(kinds("/Users/someone/code/app/.husky", true).repo_hooks);
    assert_eq!(
        kinds("/Users/someone/.ssh/authorized_keys", false),
        Grounds {
            private: true,
            ..Grounds::NONE
        }
    );
    assert_eq!(
        kinds("/Users/someone/Library/Application Support/com.veszelovszki.cmdr", true),
        Grounds {
            cmdr_data: true,
            ..Grounds::NONE
        }
    );
}

fn leaves_out_text(path: &str, is_directory: bool) -> bool {
    sits_in_on(path, is_directory, None, &[]).any()
}

#[test]
fn protected_entries_inside_a_copied_folder_are_left_out_by_name() {
    for (path, is_directory) in [
        ("/Users/someone/docs/.ssh", true),
        ("/Users/someone/docs/.ssh/id_rsa", false),
        ("/Users/someone/docs/proj/.env", false),
        ("/Users/someone/docs/proj/.env.local", false),
        ("/Users/someone/docs/.npmrc", false),
        ("/Users/someone/docs/.aws", true),
        ("/Users/someone/docs/com.veszelovszki.cmdr", true),
    ] {
        assert!(leaves_out_text(path, is_directory), "{path}");
    }
    for (path, is_directory) in [
        ("/Users/someone/docs/notes.txt", false),
        ("/Users/someone/docs/proj", true),
        // A `.env` FOLDER is a Python venv: it's walked, and its own `.env`-named files are left out.
        ("/Users/someone/docs/proj/.env", true),
        ("/Users/someone/docs/proj/.env/bin/python", false),
    ] {
        assert!(!leaves_out_text(path, is_directory), "{path}");
    }
}

#[test]
fn a_custom_data_dir_is_left_out_too() {
    let data = TestDir::new(&format!("leave_out_data_{}", std::process::id()));
    let text = cmdr_fs::app_path::app_text::of_native(&data).expect("plain text");
    assert!(sits_in_on(&text, true, Some(&*data), &[]).cmdr_data);
    assert!(sits_in_on(&format!("{text}/ai/memory/MEMORY.md"), false, Some(&*data), &[]).cmdr_data);
}

fn identity(path: &Path) -> Physical {
    let text = cmdr_fs::app_path::app_text::of_native(path).expect("plain text");
    physical_place(&text).expect("it resolves")
}

#[test]
fn a_place_reads_the_same_until_a_link_is_swapped_in() {
    let dir = TestDir::new(&format!("identity_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("out")).expect("out");
    std::fs::create_dir_all(dir.join("elsewhere")).expect("elsewhere");
    let before = identity(&dir.join("out"));
    assert_eq!(before, identity(&dir.join("out")), "the same folder twice");

    std::fs::remove_dir(dir.join("out")).expect("remove");
    symlink(dir.join("elsewhere"), dir.join("out")).expect("a link");
    assert_ne!(
        before,
        identity(&dir.join("out")),
        "a swapped link is a different place"
    );
}

#[test]
fn a_place_that_isnt_there_yet_is_the_real_path_of_what_exists_plus_the_rest() {
    let dir = TestDir::new(&format!("identity_missing_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("out")).expect("out");
    let text = cmdr_fs::app_path::app_text::of_native(&dir.join("out/new/deeper")).expect("plain text");
    let Physical::Disk { real, node } = physical_place(&text).expect("resolves its longest prefix") else {
        panic!("a disk place")
    };
    assert!(real.ends_with("out/new/deeper"));
    assert!(node.is_some(), "the node of what exists, `out`");
}

#[test]
fn a_scheme_place_is_named_and_a_path_with_no_native_spelling_fails_closed() {
    assert_eq!(physical_place("mtp://phone/DCIM"), Ok(Physical::Named));
    assert_eq!(physical_place("relative/thing"), Err(WriteStop::Unchecked));
}

// ============================================================================
// Ground UNDER a path: what moving, trashing, or merging into it takes along
// ============================================================================

fn held(path: &str) -> Result<Vec<Holds>, WriteStop> {
    holds_on(path, None, &[])
}

#[test]
fn the_parent_of_an_anchored_rule_holds_the_ground_under_it() {
    // Moving any of these would strip the name (`library/containers/...`) that protects what's inside.
    for path in [
        "/Users/someone/Library/Containers",
        "/Users/someone/Library/Group Containers",
        "/Users/someone/AppData/Local/Google",
    ] {
        let found = held(path).expect("it resolves");
        assert!(
            found.iter().any(|held| matches!(held, Holds::Protected(_))),
            "{path}: {found:?}"
        );
    }
}

#[test]
fn only_the_real_data_dirs_parent_holds_cmdrs_own_data() {
    let data = TestDir::new(&format!("holds_data_{}", std::process::id()));
    let inner = data.join("ai");
    std::fs::create_dir_all(&inner).expect("data");
    let text = |p: &Path| cmdr_fs::app_path::app_text::of_native(p).expect("plain text");
    let parent = data.parent().expect("a parent").to_path_buf();
    assert!(
        holds_on(&text(&parent), Some(&data), &[])
            .expect("it resolves")
            .contains(&Holds::CmdrData),
        "the data dir's parent"
    );
    assert!(
        holds_on(&text(&data), Some(&data), &[])
            .expect("it resolves")
            .contains(&Holds::CmdrData),
        "the dir itself"
    );
    // A folder that only looks like the place Cmdr's data lives (a Unity project's `Library`
    // cache, an old Mac's `Library` on the Desktop) holds no Cmdr data a refusal could name.
    for path in [
        "/Users/someone/Desktop/old-mac/Library",
        "/Users/someone/projects/game/Library",
        "/Users/someone/Library/Application Support",
    ] {
        assert!(!held(path).expect("it resolves").contains(&Holds::CmdrData), "{path}");
    }
}

#[test]
fn every_kind_of_ground_under_a_place_is_named() {
    // `.git` holds its `config` (a token in a remote URL) AND its hooks: both kinds, so a question
    // about it can say it runs code.
    let git = held("/Users/someone/projects/app/.git").expect("it resolves");
    assert!(git.contains(&Holds::Protected(Protected::Credentials)), "{git:?}");
    assert!(git.contains(&Holds::Autostart), "{git:?}");
    assert_eq!(held("/home/someone/.config/systemd"), Ok(vec![Holds::Autostart]));
    let library = held("/Users/someone/Library").expect("it resolves");
    assert!(
        library.contains(&Holds::Autostart),
        "`Library` holds launch agents: {library:?}"
    );
    assert!(
        library.iter().any(|held| matches!(held, Holds::Protected(_))),
        "{library:?}"
    );
}

#[test]
fn ordinary_folders_hold_nothing() {
    for path in [
        "/Users/someone/Documents/taxes",
        "/Users/someone/Pictures",
        "/Users/someone/Desktop/Application Support",
        "/tmp/out",
        "/Volumes/share/public",
    ] {
        assert_eq!(held(path), Ok(Vec::new()), "{path}");
    }
}

#[test]
fn a_link_to_a_folder_above_cmdrs_data_holds_it_too() {
    let dir = TestDir::new(&format!("holds_link_{}", std::process::id()));
    let data = dir.join("Users/someone/Library/Application Support/com.veszelovszki.cmdr");
    std::fs::create_dir_all(&data).expect("the data dir");
    std::fs::create_dir_all(dir.join("docs")).expect("docs");
    symlink(
        dir.join("Users/someone/Library/Application Support"),
        dir.join("docs/shortcut"),
    )
    .expect("a link");
    let text = cmdr_fs::app_path::app_text::of_native(&dir.join("docs/shortcut")).expect("plain text");
    assert!(
        holds_on(&text, Some(&data), &[])
            .expect("it resolves")
            .contains(&Holds::CmdrData),
        "{text}"
    );
}

#[test]
fn a_folder_named_documents_holds_the_outlook_files_rule_under_it() {
    // `documents/outlook files` is an `Anywhere` rule, so any `Documents` is above it: moving one is a person's call.
    assert!(
        held("/Users/someone/Documents")
            .expect("it resolves")
            .contains(&Holds::Protected(Protected::MessageStore))
    );
}
