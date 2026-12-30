//! What each OS answer becomes, by its code and ❌ never its text.

use super::*;

/// A full disk and a spent quota have one fix, room, and nothing was measured:
/// neither may read as a generic failure, nor as "needs 0 bytes".
#[cfg(unix)]
#[test]
fn a_full_disk_and_a_spent_quota_are_a_full_destination() {
    for errno in [libc::ENOSPC, libc::EDQUOT] {
        let err = classify_io_error(
            &std::io::Error::from_raw_os_error(errno),
            "/Volumes/Stick/a".to_string(),
        );
        assert!(
            matches!(&err, WriteOperationError::DestinationFull { path } if path == "/Volumes/Stick/a"),
            "errno {errno}: got {err:?}"
        );
    }
}

/// The copy that moves the bytes itself (to another drive, or a share) says so too, and
/// any other refusal of it stays the plain one.
#[cfg(unix)]
#[test]
fn a_refused_write_names_a_full_destination() {
    let refused = |errno| {
        let e = std::io::Error::from_raw_os_error(errno);
        classify_refused_write(&e, "/Volumes/Stick/a".to_string(), "write to destination")
    };
    for errno in [libc::ENOSPC, libc::EDQUOT] {
        let err = refused(errno);
        assert!(
            matches!(&err, WriteOperationError::DestinationFull { path } if path == "/Volumes/Stick/a"),
            "errno {errno}: got {err:?}"
        );
    }
    for errno in [libc::EACCES, libc::EPERM] {
        let err = refused(errno);
        let side = Some(PermissionSide::Destination);
        assert!(
            matches!(&err, WriteOperationError::PermissionDenied { side: said, errno: Some(kept), .. }
                if *said == side && *kept == errno),
            "errno {errno}: got {err:?}"
        );
    }
    let err = refused(libc::EROFS);
    assert!(
        matches!(&err, WriteOperationError::ReadOnlyDevice { .. }),
        "got {err:?}"
    );
    // ❗ A drive or a share that's going, and a folder that went: nobody can tell whose, which stops.
    for errno in [
        libc::EIO,
        libc::ESTALE,
        libc::ENXIO,
        libc::ENODEV,
        libc::ENOENT,
        libc::ETIMEDOUT,
    ] {
        let err = refused(errno);
        assert!(
            matches!(&err, WriteOperationError::WriteError { .. }),
            "errno {errno}: got {err:?}"
        );
    }
}

/// The same for the read: only a refused right and a missing file are the file's own.
#[cfg(unix)]
#[test]
fn a_refused_read_is_the_files_own_only_where_the_answer_says_so() {
    let refused = |errno| {
        let e = std::io::Error::from_raw_os_error(errno);
        classify_refused_read(&e, "/Users/test/a".to_string(), "read from source")
    };
    for errno in [libc::EACCES, libc::EPERM] {
        let err = refused(errno);
        let side = Some(PermissionSide::Source);
        assert!(
            matches!(&err, WriteOperationError::PermissionDenied { side: said, errno: Some(kept), .. }
                if *said == side && *kept == errno),
            "errno {errno}: got {err:?}"
        );
    }
    let err = refused(libc::ENOENT);
    assert!(
        matches!(&err, WriteOperationError::SourceNotFound { .. }),
        "got {err:?}"
    );
    for errno in [libc::EIO, libc::ESTALE, libc::ENXIO, libc::ENODEV, libc::ETIMEDOUT] {
        let err = refused(errno);
        assert!(
            matches!(&err, WriteOperationError::ReadError { .. }),
            "errno {errno}: got {err:?}"
        );
    }
}

/// A native call answers one errno for both ends, so a file nobody here may read used to read as a
/// destination that takes no files.
#[cfg(unix)]
#[test]
fn a_native_copy_of_a_file_that_cant_be_read_is_refused_by_the_source() {
    use std::os::unix::fs::PermissionsExt;

    // Root reads it all the same, as in a Linux container.
    if cmdr_fs::testing::is_root() {
        return;
    }
    let dir = cmdr_fs::testing::TestDir::new("refused_by_the_source");
    let (source, destination) = (dir.join("a.txt"), dir.join("to/a.txt"));
    std::fs::write(&source, b"x").expect("write");
    let source_text = crate::wire_paths::engine_text(&source);
    let refused = std::io::Error::from_raw_os_error(libc::EACCES);
    let classified = |mode| {
        std::fs::set_permissions(&source, std::fs::Permissions::from_mode(mode)).expect("chmod");
        classify_copy_io_error(&refused, &source, &destination)
    };
    let err = classified(0o000);
    assert!(
        matches!(&err, WriteOperationError::PermissionDenied { path, side: Some(PermissionSide::Source), refused_folder: None, .. }
            if *path == source_text),
        "got {err:?}"
    );
    let err = classified(0o600);
    assert!(
        matches!(&err, WriteOperationError::PermissionDenied { path, side: None, .. } if *path == crate::wire_paths::engine_text(&destination)),
        "a readable source leaves only the destination: {err:?}"
    );
}

/// Windows' own numbers for both.
#[cfg(windows)]
#[test]
fn windows_codes_say_whose_a_refusal_is() {
    use windows_sys::Win32::Foundation as win;
    let coded = |code: win::WIN32_ERROR| std::io::Error::from_raw_os_error(code as i32);
    let write = |code| classify_refused_write(&coded(code), r"C:\to\a".to_string(), "write to destination");
    let read = |code| classify_refused_read(&coded(code), r"C:\from\a".to_string(), "read from source");
    assert!(matches!(
        write(win::ERROR_ACCESS_DENIED),
        WriteOperationError::PermissionDenied {
            side: Some(PermissionSide::Destination),
            ..
        }
    ));
    assert!(matches!(
        write(win::ERROR_WRITE_PROTECT),
        WriteOperationError::ReadOnlyDevice { .. }
    ));
    assert!(matches!(
        write(win::ERROR_DISK_FULL),
        WriteOperationError::DestinationFull { .. }
    ));
    assert!(matches!(
        read(win::ERROR_ACCESS_DENIED),
        WriteOperationError::PermissionDenied {
            side: Some(PermissionSide::Source),
            ..
        }
    ));
    for code in [
        win::ERROR_NOT_READY,
        win::ERROR_DEV_NOT_EXIST,
        win::ERROR_NETNAME_DELETED,
    ] {
        let (write, read) = (write(code), read(code));
        assert!(
            matches!(&write, WriteOperationError::WriteError { .. }),
            "{code}: {write:?}"
        );
        assert!(
            matches!(&read, WriteOperationError::ReadError { .. }),
            "{code}: {read:?}"
        );
    }
}

/// Every errno the transfer engine waits out as a dropped link reads as one
/// here too: the two used to keep separate lists, and this one lacked
/// `ECONNRESET` (plus `EPIPE` and `ECONNABORTED`, which neither had).
#[cfg(unix)]
#[test]
fn a_dropped_link_is_an_interrupted_connection() {
    for errno in [
        libc::ECONNRESET,
        libc::EPIPE,
        libc::ECONNABORTED,
        libc::ENOTCONN,
        libc::ENETDOWN,
        libc::ENETUNREACH,
        libc::EHOSTUNREACH,
        libc::ETIMEDOUT,
    ] {
        let err = classify_io_error(
            &std::io::Error::from_raw_os_error(errno),
            "/Volumes/testshare/a".to_string(),
        );
        assert!(
            matches!(&err, WriteOperationError::ConnectionInterrupted { path } if path == "/Volumes/testshare/a"),
            "errno {errno}: got {err:?}"
        );
    }
}

#[test]
fn archive_needs_password_is_expected_recoverable() {
    // Both the fresh prompt and the wrong-attempt re-prompt are recoverable.
    for wrong_attempt in [false, true] {
        let err = WriteOperationError::ArchiveNeedsPassword {
            path: "/secret.zip".to_string(),
            container: cmdr_fs::volume::LockedContainer::Archive,
            wrong_attempt,
        };
        assert!(
            err.is_expected_recoverable(),
            "needs-password must stay below the auto-report threshold (wrong_attempt={wrong_attempt})"
        );
    }
}

/// ❗ A same-volume move of a Finder-locked file refuses with `EPERM` from
/// `rename(2)`, whose errno can't say which side refused; the item's own lock
/// flag can, and it's the source. Without it the dialog said "You don't have
/// permission to move files here" (QA round 2, M5).
#[cfg(target_os = "macos")]
#[test]
fn a_rename_refused_over_a_locked_source_names_the_source() {
    let dir = tempfile::tempdir().expect("temp dir");
    let locked = dir.path().join("locked.txt");
    std::fs::write(&locked, "hi").expect("write");
    let chflags = |flags: &str| {
        let done = std::process::Command::new("chflags").arg(flags).arg(&locked).status();
        assert!(done.is_ok_and(|status| status.success()), "chflags {flags}");
    };
    chflags("uchg");
    let refused = std::fs::rename(&locked, dir.path().join("moved.txt")).expect_err("a locked file won't rename");
    let error = classify_io_error(&refused, locked.display().to_string()).sided_by_locked_source(&locked);
    chflags("nouchg");

    assert!(
        matches!(
            error,
            WriteOperationError::PermissionDenied {
                side: Some(PermissionSide::Source),
                ..
            }
        ),
        "got {error:?}"
    );
}

/// cmdr-reports#111: a file open elsewhere on a share refused three copies, and
/// each logged at error, which crossed the auto-send threshold. The refusal is
/// the world's doing and the dialog says what to do, so it logs at warn, on
/// its own and as the cause a wrapper carries.
#[test]
fn a_file_in_use_is_an_expected_refusal() {
    let in_use = || WriteOperationError::FileInUse {
        path: "/Volumes/share/report.pdf".to_string(),
    };
    assert!(in_use().is_expected_refusal());
    let not_removed = WriteOperationError::SourceNotRemoved {
        path: "/Volumes/share/report.pdf".to_string(),
        landed_at: "/Users/me/report.pdf".to_string(),
        cause: Box::new(in_use()),
    };
    assert!(not_removed.is_expected_refusal());
}

/// A file system with no link operation answers `symlink(2)` with `ENOTSUP`,
/// `EOPNOTSUPP`, or `ENOSYS`, and Windows' link creation with
/// `ERROR_INVALID_FUNCTION` (FAT, exFAT) or `ERROR_NOT_SUPPORTED`: the typed
/// refusal. `EPERM` (an immutable folder as readily as Linux's
/// exFAT) and `EACCES` stay permission refusals.
#[test]
fn a_link_the_file_system_cant_hold_is_links_not_supported() {
    let link = Path::new("/Volumes/USB/note.txt");
    #[cfg(unix)]
    let errnos = vec![libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOSYS];
    #[cfg(windows)]
    let errnos = vec![1, 50];
    let refusals = std::iter::once(std::io::Error::from(std::io::ErrorKind::Unsupported))
        .chain(errnos.into_iter().map(std::io::Error::from_raw_os_error));
    for e in refusals {
        let err = classify_link_creation_error(&e, link);
        assert!(
            matches!(&err, WriteOperationError::LinksNotSupported { path } if path == "/Volumes/USB/note.txt"),
            "{e:?}: got {err:?}"
        );
        assert!(err.is_expected_refusal(), "a drive's limit is the world's refusal");
    }
    #[cfg(unix)]
    for errno in [libc::EPERM, libc::EACCES] {
        let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(errno), link);
        assert!(
            matches!(err, WriteOperationError::PermissionDenied { .. }),
            "{errno}: got {err:?}"
        );
    }
}

/// A symlink without Developer Mode or an elevated Cmdr (`ERROR_PRIVILEGE_NOT_HELD`)
/// is something the person can allow, ❌ never "this drive can't hold links": NTFS
/// holds them fine (#1376).
#[cfg(windows)]
#[test]
fn a_windows_link_without_the_privilege_needs_developer_mode() {
    let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(1314), Path::new("C:/x/link"));
    assert!(
        matches!(&err, WriteOperationError::LinksNeedDeveloperMode { path } if path == "C:/x/link"),
        "got {err:?}"
    );
    assert!(err.is_expected_refusal());
}

/// No POSIX errno reads as a missing privilege: `EPERM` keeps its meaning.
#[cfg(unix)]
#[test]
fn no_posix_errno_reads_as_a_missing_link_privilege() {
    let err = classify_link_creation_error(&std::io::Error::from_raw_os_error(libc::EPERM), Path::new("/x/link"));
    assert!(
        !matches!(err, WriteOperationError::LinksNeedDeveloperMode { .. }),
        "got {err:?}"
    );
}

/// A local file another app holds open (Windows' `ERROR_SHARING_VIOLATION` and
/// `ERROR_LOCK_VIOLATION`) is the refusal an SMB share's sharing violation is. No
/// Unix code means this, so the cell runs only there.
#[cfg(windows)]
#[test]
fn a_windows_sharing_violation_is_a_file_in_use() {
    for code in [32, 33] {
        let err = classify_io_error(&std::io::Error::from_raw_os_error(code), "C:\\a.pdf".to_string());
        assert!(
            matches!(err, WriteOperationError::FileInUse { .. }),
            "{code}: got {err:?}"
        );
    }
}

/// The ONE rule, shared with the frontend's `logLevelFor` through
/// `write_error_log_levels.json`: a sample of every variant and the level it earns. An
/// expected refusal logged at error auto-sends a report about the person's environment
/// (cmdr-reports#99, #110: a permission refusal and a file open elsewhere on a share).
#[test]
fn every_variant_logs_at_the_level_the_frontend_gives_it() {
    #[derive(serde::Deserialize)]
    struct Case {
        level: String,
        error: WriteOperationError,
    }
    #[derive(serde::Deserialize)]
    struct Fixture {
        cases: Vec<Case>,
    }
    let fixture: Fixture =
        serde_json::from_str(include_str!("write_error_log_levels.json")).expect("the shared cases parse");
    assert!(fixture.cases.len() > 50, "the shared cases cover every variant");
    for case in fixture.cases {
        let warn = match case.level.as_str() {
            "warn" => true,
            "error" => false,
            other => panic!("unknown level {other:?}"),
        };
        assert_eq!(
            case.error.is_expected_refusal(),
            warn,
            "{:?} should log at {}",
            case.error,
            case.level
        );
    }
}

#[test]
fn genuine_failures_are_not_expected_refusals() {
    let failures = [
        WriteOperationError::IoError {
            path: "/x".to_string(),
            message: "boom".into(),
        },
        WriteOperationError::SourceNotRemoved {
            path: "/x".to_string(),
            landed_at: "/y".to_string(),
            cause: Box::new(WriteOperationError::IoError {
                path: "/x".to_string(),
                message: "boom".into(),
            }),
        },
    ];
    for err in failures {
        assert!(!err.is_expected_refusal(), "must still log at error: {err:?}");
    }
}

#[test]
fn genuine_failures_are_not_expected_recoverable() {
    let failures = [
        WriteOperationError::IoError {
            path: "/x".to_string(),
            message: "boom".into(),
        },
        WriteOperationError::SourceNotFound { path: "/x".to_string() },
        WriteOperationError::permission_denied("/x".to_string(), "denied".to_string(), None, None, None),
    ];
    for err in failures {
        assert!(
            !err.is_expected_recoverable(),
            "genuine failure must still log at error and auto-report: {err:?}"
        );
    }
}

/// What one errno's write failure becomes, and which end the native copy names.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    PermissionDenied(crate::types::PermissionRefusal),
    SourceNotFound,
    DestinationExists,
    DeviceDisconnected,
    DestinationFull,
    ReadOnlyDevice,
    NameTooLong,
    ConnectionInterrupted,
    IoError,
}

/// The outcome, and the path the error names.
#[cfg(unix)]
fn outcome_of(err: &WriteOperationError) -> (Outcome, &str) {
    match err {
        WriteOperationError::PermissionDenied { refusal, path, .. } => (Outcome::PermissionDenied(*refusal), path),
        WriteOperationError::SourceNotFound { path } => (Outcome::SourceNotFound, path),
        WriteOperationError::DestinationExists { path } => (Outcome::DestinationExists, path),
        WriteOperationError::DeviceDisconnected { path, side: None } => (Outcome::DeviceDisconnected, path),
        WriteOperationError::DestinationFull { path } => (Outcome::DestinationFull, path),
        WriteOperationError::ReadOnlyDevice {
            path,
            side: ReadOnlySide::Destination,
            device_name: None,
        } => (Outcome::ReadOnlyDevice, path),
        WriteOperationError::NameTooLong { path } => (Outcome::NameTooLong, path),
        WriteOperationError::ConnectionInterrupted { path } => (Outcome::ConnectionInterrupted, path),
        WriteOperationError::IoError { path, .. } => (Outcome::IoError, path),
        other => panic!("an outcome the table doesn't know: {other:?}"),
    }
}

/// The characterization table, every errno: what a local write failure becomes,
/// and whether a native copy's failure names the destination. Each named errno
/// is listed; every other one is a generic failure naming the source.
#[cfg(unix)]
#[test]
fn every_errno_keeps_its_write_outcome_and_its_side() {
    use crate::types::PermissionRefusal::{FolderPermissions, SystemProtected};

    let named = [
        (libc::EPERM, Outcome::PermissionDenied(SystemProtected), true),
        (libc::EACCES, Outcome::PermissionDenied(FolderPermissions), true),
        (libc::ENOENT, Outcome::SourceNotFound, false),
        (libc::EEXIST, Outcome::DestinationExists, true),
        (libc::ENXIO, Outcome::DeviceDisconnected, false),
        (libc::ENODEV, Outcome::DeviceDisconnected, false),
        (libc::ENOSPC, Outcome::DestinationFull, true),
        (libc::EDQUOT, Outcome::DestinationFull, true),
        (libc::EROFS, Outcome::ReadOnlyDevice, true),
        (libc::ENAMETOOLONG, Outcome::NameTooLong, true),
        (libc::EPIPE, Outcome::ConnectionInterrupted, false),
        (libc::ECONNRESET, Outcome::ConnectionInterrupted, false),
        (libc::ECONNABORTED, Outcome::ConnectionInterrupted, false),
        (libc::ENOTCONN, Outcome::ConnectionInterrupted, false),
        (libc::ETIMEDOUT, Outcome::ConnectionInterrupted, false),
        (libc::ENETDOWN, Outcome::ConnectionInterrupted, false),
        (libc::ENETUNREACH, Outcome::ConnectionInterrupted, false),
        (libc::EHOSTUNREACH, Outcome::ConnectionInterrupted, false),
    ];
    let (source, destination) = (Path::new("/src/a"), Path::new("/dst/a"));
    for code in 0..=4096 {
        let (outcome, names_destination) = named
            .iter()
            .find(|(errno, ..)| *errno == code)
            .map_or((Outcome::IoError, false), |&(_, outcome, side)| (outcome, side));
        let err = std::io::Error::from_raw_os_error(code);
        let classified = classify_io_error(&err, "/p".to_string());
        assert_eq!(outcome_of(&classified), (outcome, "/p"), "errno {code}");
        let copied = classify_copy_io_error(&err, source, destination);
        let expected = if names_destination { destination } else { source };
        let expected = expected.display().to_string();
        assert_eq!(outcome_of(&copied), (outcome, expected.as_str()), "errno {code}");
    }
}

/// A refusal's advice, every errno: only `EACCES` and `EPERM` say who refused.
#[cfg(unix)]
#[test]
fn every_errno_keeps_its_permission_advice() {
    use crate::types::PermissionRefusal;

    for code in 0..=4096 {
        let expected = match code {
            libc::EACCES => PermissionRefusal::FolderPermissions,
            libc::EPERM => PermissionRefusal::SystemProtected,
            _ => PermissionRefusal::Unclassified,
        };
        assert_eq!(PermissionRefusal::from_errno(Some(code)), expected, "errno {code}");
    }
    assert_eq!(PermissionRefusal::from_errno(None), PermissionRefusal::Unclassified);
}
