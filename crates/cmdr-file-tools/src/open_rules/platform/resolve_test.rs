//! A rule's app: the bundle id wins, the saved path is the fallback, and neither found is gone.

use std::path::{Path, PathBuf};

use super::RuleApp;
use super::resolve::{AppLocator, resolve_app};

/// A Mac with these bundles installed (by id) and these app folders on disk.
struct FakeMac {
    installed: Vec<(&'static str, &'static str)>,
    on_disk: Vec<&'static str>,
}

impl AppLocator for FakeMac {
    fn installed_bundle(&self, bundle_id: &str) -> Option<PathBuf> {
        self.installed
            .iter()
            .find(|(id, _)| *id == bundle_id)
            .map(|(_, at)| PathBuf::from(at))
    }

    fn app_exists(&self, path: &Path) -> bool {
        self.on_disk.iter().any(|on_disk| path == Path::new(on_disk))
    }
}

fn app(bundle_id: Option<&str>, saved: &str) -> RuleApp {
    RuleApp {
        bundle_id: bundle_id.map(str::to_string),
        path: saved.into(),
        display_name: "Test Player".to_string(),
    }
}

#[test]
fn the_bundle_id_finds_an_app_an_update_moved() {
    let mac = FakeMac {
        installed: vec![("com.example.player", "/Applications/Test Player 2.app")],
        on_disk: vec!["/Applications/Test Player 2.app"],
    };
    assert_eq!(
        resolve_app(&app(Some("com.example.player"), "/Applications/Test Player.app"), &mac),
        Some(PathBuf::from("/Applications/Test Player 2.app"))
    );
}

/// A POSIX host only: the saved path is an absolute macOS path, and Windows reads `/Volumes/…` as
/// relative to the current drive, so `looks_like_an_app` rightly refuses it there.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_saved_path_finds_an_app_launchservices_doesnt_list() {
    let mac = FakeMac {
        installed: vec![],
        on_disk: vec!["/Volumes/testdisk/Test Player.app"],
    };
    assert_eq!(
        resolve_app(
            &app(Some("com.example.player"), "/Volumes/testdisk/Test Player.app"),
            &mac
        ),
        Some(PathBuf::from("/Volumes/testdisk/Test Player.app"))
    );
    assert_eq!(
        resolve_app(&app(None, "/Volumes/testdisk/Test Player.app"), &mac),
        Some(PathBuf::from("/Volumes/testdisk/Test Player.app")),
        "a bundle with no id"
    );
}

#[test]
fn neither_found_is_gone() {
    let mac = FakeMac {
        installed: vec![],
        on_disk: vec![],
    };
    assert_eq!(
        resolve_app(&app(Some("com.example.player"), "/Applications/Test Player.app"), &mac),
        None
    );
}

/// `open -a` reads a non-path as an app name to search for, so a hand-edited path that isn't an
/// absolute `.app` never launches.
#[test]
fn a_saved_path_that_isnt_an_absolute_app_never_counts() {
    let mac = FakeMac {
        installed: vec![],
        on_disk: vec!["Test Player.app", "/Applications/Test Player", "/usr/bin/true"],
    };
    for path in ["Test Player.app", "/Applications/Test Player", "/usr/bin/true", ""] {
        assert_eq!(resolve_app(&app(None, path), &mac), None, "{path:?}");
    }
}
