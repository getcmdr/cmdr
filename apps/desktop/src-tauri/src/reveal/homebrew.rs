//! Whether Homebrew installed the running copy of Cmdr, for the Settings warning that names
//! `brew uninstall` (#1848). Yes takes two signs that name THIS copy, and anything short of
//! both is a no, which keeps the general warning:
//!
//! 1. **Homebrew's record of the app points here.** Installing a cask moves the app out of
//!    `<prefix>/Caskroom/cmdr/<version>/` and leaves a link in its place, to where it went.
//!    `brew uninstall` removes that folder. So a copy in another folder than the one Homebrew
//!    used isn't it, whatever the Caskroom holds.
//! 2. **The app says Homebrew downloaded it**: the agent in its `com.apple.quarantine`. A copy
//!    dragged over Homebrew's later sits at the very same path, so the link alone can't tell
//!    them apart, but it carries the browser's name, or none. Cmdr's own updates sync into the
//!    bundle, so they leave the mark as it was (`crate::updater`).
//!
//! Both are Homebrew's own code: `cask/artifact/moved.rb` (`post_move`) and
//! `extend/os/mac/cask/quarantine.rb`, read at `35cfee0` (2026-12-23). A few local file reads,
//! no process. ❌ Not `analytics::install_channel`'s guess, which any Caskroom entry settles:
//! this answer is told to a person as a fact.

use std::path::{Path, PathBuf};

/// The cask's token and the app it installs (`docs/guides/homebrew-cask.md`).
const CASK_TOKEN: &str = "cmdr";
const CASK_APP: &str = "Cmdr.app";

/// The name Homebrew downloads under (`kLSQuarantineAgentNameKey`).
const AGENT: &str = "Homebrew Cask";

/// Whether Homebrew installed the app at `bundle`: `caskrooms` are the places to look for its
/// record, `quarantine` the bundle's own mark. Asked for the running copy by `commands.rs`.
pub(super) fn installed(bundle: &Path, caskrooms: &[PathBuf], quarantine: Option<&[u8]>) -> bool {
    quarantine.is_some_and(downloaded_by_homebrew) && caskrooms.iter().any(|caskroom| points_at(caskroom, bundle))
}

/// Whether the cask's record in `caskroom` links to `bundle`: one version folder in practice,
/// and `.metadata` beside it, which holds no app.
fn points_at(caskroom: &Path, bundle: &Path) -> bool {
    cmdr_fs::dir_read::read_dir(caskroom.join(CASK_TOKEN)).is_ok_and(|versions| {
        versions
            .flatten()
            .any(|version| std::fs::read_link(version.path().join(CASK_APP)).is_ok_and(|target| target == bundle))
    })
}

/// `0181;65f1c2a0;Homebrew\x20Cask;<uuid>`: flags, a time, the agent, an id. macOS writes the
/// agent's space as `\x20`.
fn downloaded_by_homebrew(quarantine: &[u8]) -> bool {
    std::str::from_utf8(quarantine)
        .ok()
        .and_then(|mark| mark.split(';').nth(2))
        .is_some_and(|agent| agent.replace(r"\x20", " ") == AGENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    const BY_HOMEBREW: &[u8] = br"01c1;65f1c2a0;Homebrew\x20Cask;0B4B8E6B-0000-0000-0000-000000000000";
    const BY_A_BROWSER: &[u8] = br"0083;65f1c2a0;Safari;0B4B8E6B-0000-0000-0000-000000000000";

    const APP: &str = "/Applications/Cmdr.app";

    /// A Caskroom whose record of `cmdr` 0.64.0 links to `target`, the way an install leaves it.
    fn caskroom_linking_to(dir: &TestDir, target: &str) -> PathBuf {
        let caskroom = dir.join("Caskroom");
        std::fs::create_dir_all(caskroom.join("cmdr/.metadata/0.64.0")).expect("the metadata");
        let version = caskroom.join("cmdr/0.64.0");
        std::fs::create_dir_all(&version).expect("a version");
        std::os::unix::fs::symlink(target, version.join("Cmdr.app")).expect("the record");
        caskroom
    }

    #[test]
    fn a_copy_homebrew_put_there_is_its_own_on_either_prefix() {
        let (dir, none) = (TestDir::new("reveal-brew"), TestDir::new("reveal-brew-none"));
        let caskroom = caskroom_linking_to(&dir, APP);
        for caskrooms in [
            [caskroom.clone(), none.join("Caskroom")],
            [none.join("Caskroom"), caskroom],
        ] {
            assert!(installed(Path::new(APP), &caskrooms, Some(BY_HOMEBREW)));
        }
    }

    /// `brew uninstall`, then a download from the site.
    #[test]
    fn a_copy_with_no_cask_behind_it_is_not() {
        let dir = TestDir::new("reveal-brew-gone");
        assert!(!installed(Path::new(APP), &[dir.join("Caskroom")], Some(BY_HOMEBREW)));
    }

    /// Homebrew's copy, and another by hand: beside it in a second Applications folder, or
    /// dragged over it, where the record still names the path.
    #[test]
    fn a_later_copy_by_hand_is_not() {
        let dir = TestDir::new("reveal-brew-by-hand");
        let caskrooms = [caskroom_linking_to(&dir, APP)];
        let elsewhere = Path::new("/Users/test_user_1/Applications/Cmdr.app");
        assert!(!installed(elsewhere, &caskrooms, Some(BY_HOMEBREW)));
        assert!(!installed(Path::new(APP), &caskrooms, Some(BY_A_BROWSER)));
    }

    /// Unsure is a no: no mark (AirDrop, `curl`, `xattr -d`), one that can't be read, or one that
    /// names Homebrew anywhere but as the agent.
    #[test]
    fn a_copy_that_does_not_say_who_downloaded_it_is_not() {
        let dir = TestDir::new("reveal-brew-unsure");
        let caskrooms = [caskroom_linking_to(&dir, APP)];
        for mark in [
            None,
            Some(&b""[..]),
            Some(b"0083;65f1c2a0"),
            Some(b"\xff\xfe;;Homebrew Cask"),
            Some(br"0083;Homebrew\x20Cask;Safari;id"),
        ] {
            assert!(!installed(Path::new(APP), &caskrooms, mark), "{mark:?}");
        }
    }

    /// A real folder where the link belongs is a cask that never finished installing.
    #[test]
    fn a_record_that_is_no_link_is_not() {
        let dir = TestDir::new("reveal-brew-staged");
        let caskroom = dir.join("Caskroom");
        std::fs::create_dir_all(caskroom.join("cmdr/0.64.0/Cmdr.app")).expect("a staged app");
        assert!(!installed(Path::new(APP), &[caskroom], Some(BY_HOMEBREW)));
    }
}
