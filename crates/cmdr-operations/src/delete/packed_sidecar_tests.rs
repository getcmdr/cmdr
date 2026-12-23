//! "Move into the archive" beside `._name` files. A delete of `name` takes its `._name` along on
//! a FAT or exFAT disk (macOS does it) and on a share that keeps resource forks there (`cmdr-smb`
//! does it), so whatever a `._name` holds that the archive doesn't has to keep `name` in place.
//!
//! No disk or server here takes one along, so each cell checks that the item stayed.

use std::path::Path;
use std::time::SystemTime;

use cmdr_archive::test_fixtures::apple_double_sidecar;
use cmdr_fs::app_path;
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::os_junk_files::OsJunkFiles;
use cmdr_fs::volume::Volume;

use super::packed_sweep_tests::{ActOn, Cell, LOCAL, REMOTE, counts, posix, unix};
use crate::testing::app_path_of;
use crate::types::WriteOperationPhase;

/// The file's own size and date say nothing about its resource fork: only the `._name` row does.
#[tokio::test]
async fn a_server_file_whose_sidecar_changed_or_is_new_stays() {
    let cell = Cell::new();
    let server = cell
        .server(&[
            ("/docs/changed.txt", b"same"),
            ("/docs/._changed.txt", b"fork"),
            ("/docs/first.txt", b"same"),
            ("/docs/plain.txt", b"same"),
            ("/docs/._plain.txt", b"fork"),
        ])
        .await;
    let sources = [posix("/docs")];
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.set_modified_at(Path::new("/docs/._changed.txt"), Some(unix(SystemTime::now())));
    // An old date is no proof: a copy can keep one. The compress walked this folder without it.
    server
        .create_file(app_path!("/docs/._first.txt"), b"fork")
        .await
        .expect("add");
    server.set_modified_at(Path::new("/docs/._first.txt"), Some(1_000_000_000));

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    for kept in ["changed.txt", "._changed.txt", "first.txt", "._first.txt"] {
        assert!(
            server.exists(&posix(&format!("/docs/{kept}"))).await,
            "must stay: {kept}"
        );
    }
    assert!(
        !server.exists(app_path!("/docs/plain.txt")).await,
        "an untouched pair goes"
    );
    assert!(!server.exists(app_path!("/docs/._plain.txt")).await);
    assert_eq!(
        counts(done.appeared_during_move),
        (0, 2, 0),
        "a file and its sidecar are one item"
    );
}

/// Picked by itself, a file's `._name` never went into the archive, so its date has to say
/// whether it changed since, and what's in it whether anything would be lost with it.
#[tokio::test]
async fn a_server_file_picked_by_itself_stays_beside_a_sidecar_worth_keeping() {
    // What macOS leaves beside every file it copies to such a share.
    let blank = apple_double_sidecar(&[
        ("com.apple.FinderInfo", &[0; 32]),
        ("com.apple.quarantine", b"0083;0;Safari;"),
        ("com.apple.ResourceFork", &blank_fork()),
    ]);
    let fork = apple_double_sidecar(&[("com.apple.ResourceFork", b"an old font")]);
    let cell = Cell::new();
    let server = cell
        .server(&[
            ("/docs/changed.txt", b"same"),
            ("/docs/._changed.txt", &blank),
            ("/docs/plain.txt", b"same"),
            ("/docs/._plain.txt", &blank),
            ("/docs/font", b""),
            ("/docs/._font", &fork),
            ("/docs/unreadable", b"same"),
            ("/docs/._unreadable", b"what is this"),
        ])
        .await;
    let sources = ["changed.txt", "plain.txt", "font", "unreadable"].map(|name| posix(&format!("/docs/{name}")));
    let packed_by = cell.compress(REMOTE, &sources, &ActOn::quiet()).await;
    server.set_modified_at(Path::new("/docs/._changed.txt"), Some(unix(SystemTime::now())));

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    for kept in ["changed.txt", "font", "unreadable"] {
        assert!(
            server.exists(&posix(&format!("/docs/{kept}"))).await,
            "must stay: {kept}"
        );
    }
    assert!(!server.exists(app_path!("/docs/plain.txt")).await);
    let left = done.appeared_during_move.expect("what stayed is news");
    assert_eq!(left.not_held_count, 2);
    assert_eq!(counts(Some(left)), (0, 0, 1));
}

/// With clutter skipped, a server's `._name` files don't go into the archive, and they're where
/// it keeps the tags and forks.
#[tokio::test]
async fn a_server_file_whose_sidecar_was_skipped_as_clutter_stays_with_it() {
    let tags = apple_double_sidecar(&[("com.apple.metadata:_kMDItemUserTags", b"bplist00 Red")]);
    let cell = Cell::new();
    let server = cell
        .server(&[
            ("/docs/tagged.txt", b"same"),
            ("/docs/._tagged.txt", &tags),
            ("/docs/plain.txt", b"same"),
        ])
        .await;
    let sources = [posix("/docs")];
    let packed_by = cell
        .compress_as("out.zip", OsJunkFiles::Skip, REMOTE, &sources, &ActOn::quiet())
        .await;

    let done = cell.delete(REMOTE, &sources, &packed_by).await;

    assert!(server.exists(app_path!("/docs/tagged.txt")).await);
    assert!(server.exists(app_path!("/docs/._tagged.txt")).await);
    assert!(!server.exists(app_path!("/docs/plain.txt")).await);
    assert_eq!(done.appeared_during_move.expect("news").not_held_count, 1);
}

/// The same on a local disk that isn't one of a Mac's: a share mounted on Linux, or files copied
/// off one, keep an item's tags in an ordinary `._name` the disk itself never reads.
#[tokio::test]
async fn a_local_file_whose_sidecar_was_skipped_as_clutter_stays_with_it() {
    let tags = apple_double_sidecar(&[("com.apple.metadata:_kMDItemUserTags", b"bplist00 Red")]);
    let quarantine = apple_double_sidecar(&[("com.apple.quarantine", b"0083;0;Safari;")]);
    let cell = Cell::new();
    for (name, bytes) in [
        ("docs/tagged.txt", b"same".as_slice()),
        ("docs/._tagged.txt", &tags),
        ("docs/download.txt", b"same"),
        ("docs/._download.txt", &quarantine),
        ("docs/sub/a.txt", b"same"),
        ("docs/._sub", &tags),
    ] {
        cell.write(name, bytes);
    }
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell
        .compress_as("out.zip", OsJunkFiles::Skip, LOCAL, &sources, &ActOn::quiet())
        .await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    for kept in ["tagged.txt", "._tagged.txt", "sub", "._sub"] {
        assert!(cell.local(&format!("docs/{kept}")).exists(), "must stay: {kept}");
    }
    for gone in ["download.txt", "sub/a.txt"] {
        assert!(!cell.local(&format!("docs/{gone}")).exists(), "must go: {gone}");
    }
    assert_eq!(done.appeared_during_move.expect("news").not_held_count, 2);
}

/// The fork xnu writes into a `._name` that has none (`RF_EMPTY_TAG`).
fn blank_fork() -> Vec<u8> {
    let mut fork = vec![0; 286];
    let tag = b"This resource fork intentionally left blank";
    fork[16..16 + tag.len()].copy_from_slice(tag);
    fork
}

/// Removing a folder takes its `._name` along too.
#[tokio::test]
async fn a_folder_tagged_while_cmdr_asks_stays_with_its_new_tags() {
    let cell = Cell::new();
    cell.write("docs/tagged/a.txt", b"same");
    let retagged = cell.write("docs/._tagged", b"old tags");
    cell.write("docs/first/a.txt", b"same");
    cell.write("docs/plain/a.txt", b"same");
    cell.write("docs/._plain", b"tags");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::write(&retagged, b"new tags").expect("tag");
    std::fs::write(cell.local("docs/._first"), b"new tags").expect("tag");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(cell.local("docs/tagged").exists() && cell.local("docs/first").exists());
    assert_eq!(std::fs::read(&retagged).expect("kept"), b"new tags");
    assert!(cell.local("docs/._first").exists());
    assert!(
        !cell.local("docs/tagged/a.txt").exists(),
        "what's in it is in the archive"
    );
    assert!(!cell.local("docs/plain").exists() && !cell.local("docs/._plain").exists());
    assert_eq!(counts(done.appeared_during_move), (0, 2, 0));
}

#[tokio::test]
async fn a_selected_folder_stays_beside_a_newer_sidecar_and_goes_beside_an_old_one() {
    for tagged in [false, true] {
        let cell = Cell::new();
        cell.write("docs/a.txt", b"same");
        let sidecar = cell.write("._docs", b"old tags");
        let sources = [app_path_of(&cell.local("docs"))];
        let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
        if tagged {
            std::fs::write(&sidecar, b"new tags").expect("tag");
        }

        let done = cell.delete(LOCAL, &sources, &packed_by).await;

        assert_eq!(cell.local("docs").exists(), tagged, "tagged: {tagged}");
        assert_eq!(counts(done.appeared_during_move), (0, 0, u32::from(tagged)));
    }
}

/// A stick renamed on Windows: `photo.JPG` became `photo.jpg` and its `._photo.JPG` didn't. macOS
/// ignores case there, so the two still belong together.
#[tokio::test]
async fn a_sidecar_whose_case_differs_still_belongs_to_its_file() {
    let cell = Cell::new();
    for n in 0..8 {
        cell.write(&format!("docs/pair/{n}.jpg"), b"same");
        cell.write(&format!("docs/pair/._{n}.JPG"), b"tags");
        cell.write(&format!("{n}.jpg"), b"same");
        cell.write(&format!("._{n}.JPG"), b"tags");
    }
    let saved = cell.write("docs/saved.jpg", b"first");
    let its_tags = cell.write("docs/._saved.JPG", b"tags");
    let sources: Vec<_> = std::iter::once("docs".to_string())
        .chain((0..8).flat_map(|n| [format!("._{n}.JPG"), format!("{n}.jpg")]))
        .map(|name| app_path_of(&cell.local(&name)))
        .collect();
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    std::fs::write(&saved, b"final").expect("save over");

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert_eq!(std::fs::read(&saved).expect("kept"), b"final");
    assert!(its_tags.exists(), "a file that stays keeps its tags");
    assert!(!cell.local("docs/pair").exists(), "untouched pairs go");
    for n in 0..8 {
        assert!(!cell.local(&format!("{n}.jpg")).exists() && !cell.local(&format!("._{n}.JPG")).exists());
    }
    assert_eq!(counts(done.appeared_during_move), (0, 1, 0));
}

/// A name so long that no `._name` fits beside it has no tags to lose.
#[tokio::test]
async fn a_file_whose_name_leaves_no_room_for_a_sidecar_goes() {
    let cell = Cell::new();
    let file = cell.write(&format!("docs/{}", "n".repeat(254)), b"same");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;

    let done = cell.delete(LOCAL, &sources, &packed_by).await;

    assert!(!file.exists());
    assert_eq!(counts(done.appeared_during_move), (0, 0, 0));
}

/// An app saves the file again right after it went: its folder stays, so the source isn't gone.
#[tokio::test]
async fn a_folder_that_stays_for_a_file_that_came_back_is_not_reported_gone() {
    let cell = Cell::new();
    let file = cell.write("docs/a.txt", b"same");
    let sidecar = cell.write("docs/._a.txt", b"tags");
    let sources = [app_path_of(&cell.local("docs"))];
    let packed_by = cell.compress(LOCAL, &sources, &ActOn::quiet()).await;
    let in_sink = file.clone();
    let events = ActOn::until(WriteOperationPhase::Deleting, move || {
        !in_sink.exists() && std::fs::write(&in_sink, b"back").is_ok()
    });

    cell.start_delete(LOCAL, &sources, &packed_by, &events).await;
    events.completed().await;

    assert_eq!(std::fs::read(&file).expect("kept"), b"back");
    assert!(sidecar.exists());
    let gone: Vec<bool> = events
        .inner
        .source_items_done
        .lock_ignore_poison()
        .iter()
        .map(|item| item.source_removed)
        .collect();
    assert_eq!(gone, [false]);
}
