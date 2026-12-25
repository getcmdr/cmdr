use cmdr_fs::app_path::AppPath;
use cmdr_fs::volume::{LockedContainer, RoutedKind, VolumeError};

use super::ReadRefusal;
use super::{map_volume_error, read_refusal};
use crate::{ArchiveFailureKind, ViewerError};

const ROUTES: [Option<RoutedKind>; 4] = [
    None,
    Some(RoutedKind::Archive),
    Some(RoutedKind::GitPortal),
    Some(RoutedKind::Restic),
];

fn refused() -> VolumeError {
    VolumeError::PermissionDenied {
        path: "/refused".into(),
        raw_os_error: Some(13),
    }
}

fn app(path: &str) -> &AppPath {
    AppPath::from_normalized(path).expect("a canonical app path")
}

/// A refusal names who can lift it, whatever route read it: a zip nobody may read is as
/// closed as a file, and a Retry changes neither.
#[test]
fn a_refused_read_says_who_can_grant_access_on_every_route() {
    let cases = [
        ("adb://R58M/sdcard/DCIM/a.jpg", ReadRefusal::Phone),
        ("sftp://test_user_1@testnas.local:22/home/a.pdf", ReadRefusal::Server),
        (
            "s3://test_user_1@s3.testnas.local:443/bucket/a.pdf",
            ReadRefusal::Server,
        ),
        ("/tmp/cmdr-viewer-test/a.pdf", ReadRefusal::FilePermissions),
    ];
    for (path, refusal) in cases {
        for routed in ROUTES {
            assert_eq!(
                map_volume_error(refused(), routed, app(path)),
                ViewerError::PermissionDenied { refusal },
                "{path}, routed: {routed:?}"
            );
        }
    }
}

/// A share or drive that went away is a Retry once it's back, so it never reads as the
/// generic "couldn't read" or an archive that's damaged.
#[test]
fn a_disconnected_device_says_so_on_every_route() {
    for routed in ROUTES {
        assert_eq!(
            map_volume_error(
                VolumeError::DeviceDisconnected("session lost".into()),
                routed,
                app("/Volumes/share/a.pdf")
            ),
            ViewerError::DeviceDisconnected,
            "routed: {routed:?}"
        );
    }
}

/// A switched-off direct connection reads as itself on every route: nothing dropped, and
/// nothing is wrong with the file.
#[test]
fn a_switched_off_direct_connection_says_so_on_every_route() {
    for routed in ROUTES {
        assert_eq!(
            map_volume_error(
                VolumeError::DirectConnectionOff("share".into()),
                routed,
                app("/Volumes/share/a.pdf")
            ),
            ViewerError::DirectConnectionOff,
            "routed: {routed:?}"
        );
    }
}

#[test]
fn a_local_path_outside_every_privacy_gate_is_the_files_own_permissions() {
    assert_eq!(
        read_refusal(
            "/tmp/cmdr-viewer-test/a.pdf",
            Some(std::path::Path::new("/tmp/cmdr-viewer-test/a.pdf"))
        ),
        ReadRefusal::FilePermissions
    );
    assert_eq!(read_refusal("mtp://dev-1/65537/DCIM/a.jpg", None), ReadRefusal::Phone);
}

/// A local file this account can't read opens with the typed refusal, never the generic
/// read failure.
#[cfg(unix)]
#[test]
fn a_local_file_without_read_permission_opens_as_a_permission_refusal() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = cmdr_fs::testing::TestDir::new("viewer-refused-read");
    let file = dir.as_ref().join("locked.txt");
    std::fs::write(&file, "secret").expect("write the file");
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).expect("lock it");
    // Root reads through any mode, so there's nothing to test as root.
    let readable_anyway = std::fs::File::open(&file).is_ok();
    let opened = crate::source::open_local(&file);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("unlock it");
    if readable_anyway {
        return;
    }
    assert_eq!(
        opened.err(),
        Some(ViewerError::PermissionDenied {
            refusal: ReadRefusal::FilePermissions
        })
    );
}

/// A locked container keeps what an unlock prompt needs, whichever route read it: an
/// archive entry, a 7z inside a restic snapshot, a repo, or a plain read.
#[test]
fn a_locked_container_keeps_its_kind_and_whether_the_last_password_was_rejected() {
    let routes = [
        Some(RoutedKind::Archive),
        Some(RoutedKind::ArchiveInSnapshot),
        Some(RoutedKind::Restic),
        Some(RoutedKind::GitPortal),
        None,
    ];
    for routed in routes {
        for (container, wrong_attempt) in [
            (LockedContainer::Archive, false),
            (LockedContainer::Archive, true),
            (LockedContainer::ResticRepo, false),
        ] {
            let mapped = map_volume_error(
                VolumeError::NeedsPassword {
                    container,
                    wrong_attempt,
                },
                routed,
                app("/tmp/cmdr-viewer-test/locked.zip/a.txt"),
            );
            assert_eq!(
                mapped,
                ViewerError::NeedsPassword {
                    container,
                    wrong_attempt
                },
                "{routed:?}, {container:?}, {wrong_attempt}"
            );
        }
    }
}

/// The rest of the archive family still lands on `Archive`, with its typed failure.
#[test]
fn an_unsupported_archive_entry_stays_an_archive_failure() {
    let mapped = map_volume_error(
        VolumeError::NotSupported,
        Some(RoutedKind::Archive),
        app("/tmp/cmdr-viewer-test/a.zip/a.txt"),
    );
    assert!(
        matches!(
            mapped,
            ViewerError::Archive {
                failure: ArchiveFailureKind::Unsupported,
                ..
            }
        ),
        "got {mapped:?}"
    );
}

/// #2239: an archive past Cmdr's limits read as a kind of archive it doesn't know.
#[test]
fn an_archive_too_large_to_read_says_so() {
    for routed in [
        RoutedKind::Archive,
        RoutedKind::ArchiveInSnapshot,
        RoutedKind::NestedArchive,
    ] {
        let mapped = map_volume_error(
            VolumeError::ArchiveTooLarge("its paths exceed the limit".into()),
            Some(routed),
            app("/tmp/cmdr-viewer-test/a.zip/a.txt"),
        );
        assert!(
            matches!(
                mapped,
                ViewerError::Archive {
                    failure: ArchiveFailureKind::TooLarge,
                    ..
                }
            ),
            "{routed:?}: got {mapped:?}"
        );
    }
}

/// #2314: a link in an archive has no bytes, which is no reason to call the archive damaged.
#[test]
fn a_link_in_an_archive_says_its_a_link() {
    let mapped = map_volume_error(
        VolumeError::NoContent("/tmp/cmdr-viewer-test/a.zip/link".into()),
        Some(RoutedKind::Archive),
        app("/tmp/cmdr-viewer-test/a.zip/link"),
    );
    assert!(
        matches!(
            mapped,
            ViewerError::Archive {
                failure: ArchiveFailureKind::Link,
                ..
            }
        ),
        "got {mapped:?}"
    );
}

/// getcmdr/cmdr#1934: a read that failed inside an archive (a cloud stub its provider
/// didn't deliver, a file that came up short) read as "may be damaged", with no Retry.
/// It's a plain `Io` on every route now, and damaged bytes stay `Archive`.
#[test]
fn a_failed_read_inside_an_archive_is_a_retryable_io_fault_not_a_damaged_archive() {
    for routed in [Some(RoutedKind::Archive), Some(RoutedKind::ArchiveInSnapshot), None] {
        let mapped = map_volume_error(
            VolumeError::IoError {
                message: "Operation timed out".into(),
                raw_os_error: Some(60),
            },
            routed,
            app("/tmp/cmdr-viewer-test/photos.zip/beach.jpg"),
        );
        assert!(matches!(mapped, ViewerError::Io { .. }), "{routed:?}: got {mapped:?}");
    }
    let damaged = map_volume_error(
        VolumeError::ArchiveDamaged("bad crc".into()),
        Some(RoutedKind::Archive),
        app("/tmp/cmdr-viewer-test/photos.zip/beach.jpg"),
    );
    assert!(
        matches!(
            damaged,
            ViewerError::Archive {
                failure: ArchiveFailureKind::Unreadable,
                ..
            }
        ),
        "got {damaged:?}"
    );
}
