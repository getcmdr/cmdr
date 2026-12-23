use cmdr_fs::log_error::LogError;
use cmdr_fs::log_private::LogPrivate;
use cmdr_fs::volume::VolumeError;

use super::*;

/// A byte source on another volume fails with a typed `VolumeError`, handed over in an
/// `io::Error` (`VolumeByteSource::read_at`). The archive error keeps it typed, so a log line
/// marks the parent's path; its words stay the volume error's own.
#[test]
fn a_byte_source_failure_marks_the_path_its_volume_error_names() {
    let path = "Trips/Lake House/photos.zip";
    let cause = VolumeError::PermissionDenied {
        path: path.to_string(),
        raw_os_error: None,
    };
    let error = ArchiveError::from(std::io::Error::other(ErrorDetail::of(cause.clone())));
    assert!(matches!(error, ArchiveError::Io { .. }), "{error:?}");
    let logged = LogError(&error).to_string();
    assert!(logged.contains(&LogPrivate::path(path).to_string()), "{logged:?}");
    assert_eq!(error.to_string(), format!("archive I/O error: {cause}"));
}

/// `OutOfMemory` is how a decoder refuses a limit of ours, and also what a read off a drive
/// or a share answers when the system runs short (`ENOMEM`). Only the first is about the archive.
#[test]
fn a_read_the_system_had_no_memory_for_is_no_verdict_on_the_archive() {
    let refused_by_a_decoder = ArchiveError::from(std::io::Error::from(std::io::ErrorKind::OutOfMemory));
    assert!(
        matches!(refused_by_a_decoder, ArchiveError::TooLarge(_)),
        "{refused_by_a_decoder:?}"
    );

    // `ENOMEM`, and Windows' `ERROR_NOT_ENOUGH_MEMORY`.
    let code = if cfg!(windows) { 8 } else { 12 };
    let read = std::io::Error::from_raw_os_error(code);
    assert_eq!(read.kind(), std::io::ErrorKind::OutOfMemory);
    let read = ArchiveError::from(read);
    assert!(
        matches!(&read, ArchiveError::Io { raw_os_error, .. } if *raw_os_error == Some(code)),
        "{read:?}"
    );
}
