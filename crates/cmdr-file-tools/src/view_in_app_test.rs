//! "View in app": no View rule launches nothing and says so, a file inside an archive goes as a
//! copy, and the refusals are the open path's own.

use super::*;

const FILE: &str = "/test_data/notes.md";

fn found() -> RuleOpen {
    RuleOpen::App("/Applications/viewer.app".into())
}

fn missing() -> RuleOpen {
    RuleOpen::Missing {
        extension: "md".into(),
        app_name: "viewer".into(),
    }
}

/// Whatever the file and its volume, so "Open in app" gives the answer it always gives.
#[test]
fn no_view_rule_launches_nothing_and_refuses_nothing() {
    for needs_copy in [false, true] {
        for reaches in [false, true] {
            assert_eq!(view_launch(RuleOpen::NoRule, FILE, needs_copy, reaches), Ok(None));
        }
    }
}

#[test]
fn the_view_app_gets_the_file_itself() {
    assert_eq!(
        view_launch(found(), FILE, false, true),
        Ok(Some(ViewLaunch::File("/Applications/viewer.app".into())))
    );
}

/// Like "Open with": the copy is on this computer even when the archive's volume has no mount.
#[test]
fn a_file_only_a_route_serves_goes_as_a_copy_wherever_it_lives() {
    for reaches in [false, true] {
        assert_eq!(
            view_launch(found(), "/test_data/bundle.zip/notes.md", true, reaches),
            Ok(Some(ViewLaunch::Copy("/Applications/viewer.app".into())))
        );
    }
}

#[test]
fn a_volume_other_apps_cant_read_refuses_like_open() {
    assert_eq!(
        view_launch(found(), FILE, false, false),
        Err(OpenPathError::NotOnThisMac)
    );
    assert_eq!(
        view_launch(missing(), FILE, false, false),
        Err(OpenPathError::NotOnThisMac)
    );
}

/// A phone's file among search results: nothing is registered under that row's volume.
#[test]
fn a_path_with_a_scheme_is_never_handed_to_an_app() {
    assert_eq!(
        view_launch(found(), "adb://test-phone/sdcard/notes.md", false, true),
        Err(OpenPathError::NotOnThisMac)
    );
}

#[test]
fn a_missing_view_app_opens_nothing() {
    for needs_copy in [false, true] {
        assert_eq!(
            view_launch(missing(), FILE, needs_copy, true),
            Err(OpenPathError::RuleAppMissing {
                extension: "md".into(),
                app_name: "viewer".into(),
            })
        );
    }
}

/// Where the platform offers no rules, a rules file from a Mac changes nothing.
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[tokio::test]
async fn off_macos_there_is_never_a_view_rule() {
    let answer = view_in_app(FILE.to_string(), None, false, |_, _| panic!("no copy launches here")).await;
    assert_eq!(answer, Ok(ViewInAppOutcome::NoViewRule));
}
