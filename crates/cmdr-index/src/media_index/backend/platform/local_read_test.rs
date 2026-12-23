//! What the one local read opens, and what it answers when it doesn't.

use cmdr_fs::cloud_files::BytesPlace;

use super::*;
use crate::media_index::backend::platform::cloud_folder::CloudFolder;

fn read(files: &CloudFolder, path: &str) -> Result<Vec<u8>, VisionError> {
    read_local_image(files, path)
}

#[test]
fn an_online_only_photo_is_never_opened_and_isnt_a_bad_file() {
    let files = CloudFolder::new().with("/cloud/a.jpg", BytesPlace::OnlineOnly);
    assert!(matches!(read(&files, "/cloud/a.jpg"), Err(VisionError::OnlineOnly(_))));
    assert_eq!(files.opened(), Vec::<String>::new());
}

#[test]
fn a_photo_nothing_can_place_is_never_opened_and_isnt_called_cloud_only() {
    let files = CloudFolder::new().with("/cloud/a.jpg", BytesPlace::Unknown);
    assert!(matches!(read(&files, "/cloud/a.jpg"), Err(VisionError::Missing(_))));
    assert_eq!(files.opened(), Vec::<String>::new());
}

#[test]
fn a_photo_on_the_device_is_read() {
    let files = CloudFolder::new();
    assert_eq!(read(&files, "/cloud/a.jpg").expect("read"), CloudFolder::PICTURE);
    assert_eq!(files.opened(), ["/cloud/a.jpg"]);
}

/// The provider frees the photo after the first ask: the second one, with the file open, says so.
#[test]
fn a_photo_freed_as_its_opened_says_online_only() {
    let files = CloudFolder::new().freed_after(1, "/cloud/a.jpg");
    assert!(matches!(read(&files, "/cloud/a.jpg"), Err(VisionError::OnlineOnly(_))));
    assert_eq!(files.reads(), 0, "a read is what downloads");
}

// ── A regular file and nothing else (#547, #532) ──
//
// Each refusal must come promptly: a pipe with no writer would otherwise block the serialized
// Vision thread forever, and a link would read whatever it points at, an excluded folder or
// `/dev/zero` included.

/// Read `path` as the engine does, on a throwaway thread and for at most five seconds, so a read that
/// blocks fails the test instead of hanging the suite.
#[cfg(unix)]
fn read_within_deadline(path: &std::path::Path) -> Result<Vec<u8>, VisionError> {
    let (tx, rx) = std::sync::mpsc::channel();
    let path = path.to_string_lossy().to_string();
    std::thread::spawn(move || {
        let _ = tx.send(read_local_image(&ImageFiles, &path));
    });
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("the local read blocked instead of failing closed")
}

#[cfg(unix)]
#[test]
fn a_fifo_named_like_an_image_fails_promptly() {
    let dir = tempfile::tempdir().expect("temp");
    let fifo = dir.path().join("x.jpg");
    cmdr_fs::testing::make_fifo(&fifo).expect("mkfifo");
    assert!(matches!(read_within_deadline(&fifo), Err(VisionError::Decode(_))));
}

/// The walk already drops symlink rows; this is the backstop for a link swapped in between the walk
/// and the read.
#[cfg(unix)]
#[test]
fn a_symlink_is_refused_even_to_a_real_file() {
    let dir = tempfile::tempdir().expect("temp");
    let real = dir.path().join("real.jpg");
    std::fs::write(&real, b"picture").expect("a plain file");
    let link = dir.path().join("scan.jpg");
    cmdr_fs::testing::symlink(&real, &link).expect("symlink");
    assert!(matches!(read_within_deadline(&link), Err(VisionError::Decode(_))));
}

#[cfg(unix)]
#[test]
fn an_oversized_file_fails_closed() {
    let dir = tempfile::tempdir().expect("temp");
    let big = dir.path().join("huge.jpg");
    // Sparse, so the file costs no real disk.
    std::fs::File::create(&big)
        .and_then(|f| f.set_len(MAX_IMAGE_BYTES + 1))
        .expect("sparse file");
    assert!(matches!(read_within_deadline(&big), Err(VisionError::Decode(_))));
}

#[cfg(unix)]
#[test]
fn a_regular_file_gives_its_bytes_and_a_vanished_one_is_missing() {
    let dir = tempfile::tempdir().expect("temp");
    let photo = dir.path().join("photo.jpg");
    std::fs::write(&photo, b"picture").expect("a plain file");
    assert_eq!(read_within_deadline(&photo).expect("a regular file reads"), b"picture");
    assert!(matches!(
        read_within_deadline(&dir.path().join("gone.jpg")),
        Err(VisionError::Missing(_))
    ));
}
