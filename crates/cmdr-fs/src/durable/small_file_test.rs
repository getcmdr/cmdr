//! [`durable_write_json`], and the retry behind its rename.

use super::*;

#[test]
fn durable_write_json_round_trips_content() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("store.json");
    let tmp = path.with_extension("json.tmp");

    durable_write_json(&path, &tmp, r#"{"a":1}"#).expect("durable write");

    let read_back = std::fs::read_to_string(&path).expect("read back");
    assert_eq!(read_back, r#"{"a":1}"#);
    // The temp file must be consumed by the rename, not left behind.
    assert!(!tmp.exists(), "temp file should be renamed away, not left behind");
}

#[test]
fn durable_write_json_overwrites_existing_file() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("store.json");
    let tmp = path.with_extension("json.tmp");

    std::fs::write(&path, "old contents that are much longer").expect("seed file");
    durable_write_json(&path, &tmp, "new").expect("durable write");

    assert_eq!(std::fs::read_to_string(&path).expect("read back"), "new");
}

/// The bounded retry behind `durable_write_json`'s rename (#1502): a transient refusal is
/// tried again after each pause, and the last refusal comes back once the pauses run out.
#[test]
fn a_transient_refusal_is_retried_until_it_clears() {
    let mut attempts = 0;
    let result = retry_while(
        || {
            attempts += 1;
            if attempts < 3 {
                Err(std::io::Error::other("held"))
            } else {
                Ok(())
            }
        },
        |_| true,
        &[std::time::Duration::ZERO; 4],
    );
    assert!(result.is_ok());
    assert_eq!(attempts, 3);
}

#[test]
fn a_refusal_that_outlasts_the_pauses_comes_back() {
    let mut attempts = 0;
    let result = retry_while(
        || {
            attempts += 1;
            Err(std::io::Error::other("held"))
        },
        |_| true,
        &[std::time::Duration::ZERO; 4],
    );
    assert!(result.is_err());
    assert_eq!(attempts, 5, "one try, then one per pause");
}

#[test]
fn a_lasting_refusal_is_not_retried() {
    let mut attempts = 0;
    let result = retry_while(
        || {
            attempts += 1;
            Err(std::io::Error::other("refused"))
        },
        |_| false,
        &[std::time::Duration::ZERO; 4],
    );
    assert!(result.is_err());
    assert_eq!(attempts, 1);
}

/// Opens `path` the way an indexer, a backup tool, or an antivirus scanner often does:
/// read and write sharing, ❗ no delete sharing, so nothing can rename over it meanwhile.
#[cfg(windows)]
fn hold_without_delete_sharing(path: &Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
        .expect("hold the destination")
}

#[cfg(windows)]
#[test]
fn a_save_waits_out_another_program_briefly_holding_the_file() {
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("store.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&path, "old").expect("seed file");
    let held = hold_without_delete_sharing(&path);
    let release = std::thread::spawn(move || {
        // allowed-test-sleep: the hold's length is the subject; it must end inside the retry.
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
    });

    durable_write_json(&path, &tmp, "new").expect("the save lands once the hold ends");
    release.join().expect("release thread");

    assert_eq!(std::fs::read_to_string(&path).expect("read back"), "new");
}

#[cfg(windows)]
#[test]
fn a_save_over_a_file_held_throughout_comes_back_as_an_in_use_refusal() {
    use crate::os_error::OsErrorClass;
    let dir = tempfile::tempdir().expect("create temp dir");
    let path = dir.path().join("store.json");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&path, "old").expect("seed file");
    let _held = hold_without_delete_sharing(&path);

    let err = durable_write_json(&path, &tmp, "new").expect_err("a held file can't be replaced");

    assert!(
        matches!(
            OsErrorClass::of_io(&err),
            Some(OsErrorClass::InUseByAnotherApp | OsErrorClass::AccessDenied)
        ),
        "{err:?}"
    );
    assert_eq!(std::fs::read_to_string(&path).expect("read back"), "old");
}
