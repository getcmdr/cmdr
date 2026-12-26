//! Where a NEW entry may not be made, however an agent asks: the read rules' places (credentials,
//! Cmdr's own data) and the autostart places, each by the spelling a home folder gives it, through
//! a link, and under a data dir the host moved. A create there can block a key
//! (`~/.ssh/authorized_keys`), jam Cmdr (`ai/memory/MEMORY.md`), or plant code that runs later
//! (a LaunchAgent, a shell rc file, a git hook).
#![cfg(unix)]

use super::*;
use crate::test_support::TestDir;

fn refused(path: &str, data_dir: Option<&Path>) -> Result<(), WriteStop> {
    write_gate_on(path, data_dir, &[])
}

#[test]
fn a_new_entry_in_a_credentials_folder_is_refused() {
    for path in [
        "/Users/someone/.ssh/authorized_keys",
        "/home/someone/.aws/config",
        "/Users/someone/.gnupg/new",
        // A Mac's disk opens `.config` by this name too, ligature and all.
        "/Users/someone/.con\u{fb01}g/gh/hosts.yml",
    ] {
        assert_eq!(
            refused(path, None),
            Err(WriteStop::Protected(Protected::Credentials)),
            "{path}"
        );
    }
}

#[test]
fn a_new_entry_in_cmdrs_own_data_is_refused_even_for_a_custom_data_dir() {
    let data = TestDir::new(&format!("write_gate_data_{}", std::process::id()));
    let memory = data.join("ai").join("memory").join("MEMORY.md");
    let text = cmdr_fs::app_path::app_text::of_native(&memory).expect("plain text");
    assert_eq!(
        refused(&text, Some(&*data)),
        Err(WriteStop::Protected(Protected::CmdrData))
    );
    assert_eq!(
        refused(
            "/Users/someone/Library/Application Support/com.veszelovszki.cmdr-dev/ai/memory/MEMORY.md",
            None
        ),
        Err(WriteStop::Protected(Protected::CmdrData))
    );
}

#[test]
fn every_autostart_place_is_refused_as_a_write_target() {
    for path in [
        // macOS
        "/Users/someone/Library/LaunchAgents/com.x.plist",
        "/Library/LaunchAgents/com.x.plist",
        "/Library/LaunchDaemons/com.x.plist",
        "/Users/someone/Library/Preferences/com.apple.loginitems.plist",
        "/Users/someone/Library/Application Support/com.apple.backgroundtaskmanagementagent/x",
        // Linux
        "/home/someone/.config/autostart/x.desktop",
        "/home/someone/.config/systemd/user/x.service",
        "/home/someone/.config/fish/config.fish",
        "/home/someone/.config/fish/conf.d/evil.fish",
        "/home/someone/.config/environment.d/10-evil.conf",
        // Windows
        "C:/Users/someone/AppData/Roaming/Microsoft/Windows/Start Menu/Programs/Startup/x.lnk",
        "C:/ProgramData/Microsoft/Windows/Start Menu/Programs/Startup/x.lnk",
        // A repository's hooks, anywhere, and Husky's, which `core.hooksPath` points git at.
        "/Users/someone/projects/app/.git/hooks/pre-commit",
        "/Users/someone/projects/app/.husky/pre-commit",
        "/Users/someone/projects/app/.husky/_/h",
    ] {
        assert_eq!(refused(path, None), Err(WriteStop::Autostart), "{path}");
    }
    for rc in [
        ".zshrc",
        ".bashrc",
        ".profile",
        ".bash_profile",
        ".zprofile",
        ".zshenv",
        ".bash_logout",
        ".zlogout",
        ".xprofile",
    ] {
        let path = format!("/Users/someone/{rc}");
        assert_eq!(refused(&path, None), Err(WriteStop::Autostart), "{path}");
    }
}

#[test]
fn an_ordinary_place_takes_a_new_entry() {
    for path in [
        "/Users/someone/Documents/new folder",
        "/Users/someone/projects/app/src/main.rs",
        "/Users/someone/notes/.zshrc-backup-notes/x",
        "/Users/someone/Library/Preferences/com.example.plist",
        "/Users/someone/.config/app/settings.toml",
    ] {
        assert_eq!(refused(path, None), Ok(()), "{path}");
    }
}

#[test]
fn a_link_into_a_protected_place_doesnt_hide_it() {
    let dir = TestDir::new(&format!("write_gate_link_{}", std::process::id()));
    let agents = dir.join("Library").join("LaunchAgents");
    std::fs::create_dir_all(&agents).unwrap();
    let link = dir.join("innocent");
    std::os::unix::fs::symlink(&agents, &link).unwrap();
    let text = cmdr_fs::app_path::app_text::of_native(&link.join("evil.plist")).expect("plain text");
    assert_eq!(refused(&text, None), Err(WriteStop::Autostart));
}

#[test]
fn a_dot_dot_in_the_name_is_applied_before_the_rules() {
    assert_eq!(
        refused("/Users/someone/Documents/../.ssh/authorized_keys", None),
        Err(WriteStop::Protected(Protected::Credentials))
    );
}

#[test]
fn text_that_names_no_place_is_unchecked_never_allowed() {
    assert_eq!(refused("relative/path", None), Err(WriteStop::Unchecked));
}
