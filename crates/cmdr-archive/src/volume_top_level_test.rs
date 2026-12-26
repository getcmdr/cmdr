//! What an extract finds at the top of an archive, and which archives nothing reads
//! ahead of one.

use std::sync::Arc;

use cmdr_fs::app_path;
use cmdr_fs::app_path::{AppPathBuf, PathFlavor};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, LockedContainer, Volume, VolumeError};

use crate::test_fixtures::{
    LinkItem, LinksFormat, apple_double_sidecar, build_encrypted_7z, build_encrypted_stored_7z, build_tar_gz,
    build_zip, links_archive, stored,
};
use crate::testing::at;
use crate::{ArchiveFormat, ArchiveVolume, TarCodec};

async fn archive_on(parent: InMemoryVolume, bytes: &[u8], format: ArchiveFormat) -> ArchiveVolume {
    let path = app_path!("/photos.bin");
    parent.create_file(path, bytes).await.expect("load the archive");
    ArchiveVolume::new_at(Arc::new(parent), path.to_owned(), format, VolumeHost::detached())
}

/// An archive on a drive the OS reads, by a path this OS can spell: Windows has none without a
/// drive letter. Nothing is there, so it's only for what's answered before a read.
fn unread_archive_on_disk(format: ArchiveFormat) -> ArchiveVolume {
    let path = if cfg!(windows) { "C:/photos.bin" } else { "/photos.bin" };
    let path = AppPathBuf::parse(path, PathFlavor::HOST).expect("a path");
    let disk = InMemoryVolume::new("disk").with_local_fs_access();
    ArchiveVolume::new_at(Arc::new(disk), path, format, VolumeHost::detached())
}

async fn archive(bytes: &[u8], format: ArchiveFormat) -> ArchiveVolume {
    archive_on(InMemoryVolume::new("parent"), bytes, format).await
}

fn names(rows: &[FileEntry]) -> Vec<String> {
    rows.iter().map(|row| row.name.wire().into_owned()).collect()
}

#[tokio::test]
async fn links_and_names_no_folder_takes_stay_in_the_archive() {
    let bytes = links_archive(
        LinksFormat::Tar,
        &[
            LinkItem::File("photos/a.jpg", b"a"),
            LinkItem::File("notes.txt", b"n"),
            LinkItem::Link("latest", b"photos/a.jpg"),
            LinkItem::Link("photos/inner", b"a.jpg"),
            LinkItem::File("../x", b"hostile"),
        ],
    );
    let archive = archive(&bytes, ArchiveFormat::Tar(TarCodec::Plain)).await;
    let top = archive.top_level(archive.root()).await.expect("the archive reads");
    assert_eq!(names(&top.entries), ["photos", "notes.txt"]);
    assert_eq!(
        names(&top.links),
        ["latest"],
        "a link inside a folder is the copy's business"
    );
    assert_eq!(top.unusable, 0);
    assert_eq!(top.index.unlisted_files(), 1, "`../x`");

    let photos = archive
        .top_level(&at(archive.root(), "photos"))
        .await
        .expect("a folder in it reads too");
    assert_eq!(
        (names(&photos.entries), names(&photos.links)),
        (vec!["a.jpg".into()], vec!["inner".into()])
    );
}

/// What the Mac's own Compress writes: the folder, and a `__MACOSX` twin that only
/// holds its metadata. The twin is no second entry.
#[tokio::test]
async fn a_macs_hidden_metadata_folder_is_no_entry() {
    let sidecar = apple_double_sidecar(&[("com.example.test", b"1")]);
    let bytes = build_zip(&[stored("photos/a.jpg", "a"), stored("__MACOSX/photos/._a.jpg", sidecar)]);
    let archive = archive(&bytes, ArchiveFormat::Zip).await;
    let top = archive.top_level(archive.root()).await.expect("the archive reads");
    assert_eq!(names(&top.entries), ["photos"]);
}

#[tokio::test]
async fn an_archive_with_locked_names_asks_for_the_password() {
    let bytes = build_encrypted_7z(&[("photos/a.jpg", b"a")], "test-password", true);
    let archive = archive(&bytes, ArchiveFormat::SevenZ).await;
    assert!(matches!(
        archive.top_level(archive.root()).await.map(|top| top.entries.len()),
        Err(VolumeError::NeedsPassword {
            container: LockedContainer::Archive,
            wrong_attempt: false
        })
    ));
    archive.set_password("test-password".to_string());
    let top = archive.top_level(archive.root()).await.expect("unlocked");
    assert_eq!(names(&top.entries), ["photos"]);
}

/// Only a compressed tar spreads what it holds over the whole file, and an archive
/// inside another one on a server has to come down whole before it opens.
#[tokio::test]
async fn an_archive_is_only_fetched_whole_to_list_it_when_it_sits_on_a_server() {
    let tar_gz = build_tar_gz(&[("a.txt", b"a")]);
    let zip = build_zip(&[
        stored("a.txt", "a"),
        stored("inner.zip", build_zip(&[stored("b", "b")])),
    ]);
    let gzipped = ArchiveFormat::Tar(TarCodec::Gzip);
    let server = || InMemoryVolume::new("server");

    let tar = archive_on(server(), &tar_gz, gzipped).await;
    assert!(tar.listing_fetches_it_whole(|_| false));
    // A share the OS mounted: a path like any other, and a server behind it.
    for mounted in [false, true] {
        let tar = unread_archive_on_disk(gzipped);
        assert_eq!(tar.listing_fetches_it_whole(|_| mounted), mounted);
    }
    let on_server = archive_on(server(), &zip, ArchiveFormat::Zip).await;
    assert!(
        !on_server.listing_fetches_it_whole(|_| true),
        "a zip's list sits at its end"
    );

    for (outer, fetched) in [(on_server, true), (unread_archive_on_disk(ArchiveFormat::Zip), false)] {
        let path = at(outer.root(), "inner.zip");
        let inner = ArchiveVolume::new_at(Arc::new(outer), path, ArchiveFormat::Zip, VolumeHost::detached());
        assert_eq!(inner.listing_fetches_it_whole(|_| false), fetched);
    }
}

/// Asked before anything is written, so a locked file anywhere counts, a wrong password too,
/// and trouble that isn't about a password is left to the extract.
#[tokio::test]
async fn a_locked_file_asks_for_its_password_up_front() {
    let bytes = build_encrypted_7z(&[("photos/a.jpg", b"a"), ("b.txt", b"b")], "test-password", false);
    let archive = archive(&bytes, ArchiveFormat::SevenZ).await;
    let top = archive.top_level(archive.root()).await.expect("its names read");
    for (password, wrong) in [(None, false), (Some("a-wrong-password"), true)] {
        if let Some(text) = password {
            archive.set_password(str::to_string(text));
        }
        let asked = archive.check_password(&top.index).await;
        assert!(
            matches!(asked, Err(VolumeError::NeedsPassword { wrong_attempt, .. }) if wrong_attempt == wrong),
            "{password:?}: {asked:?}"
        );
    }
    archive.set_password("test-password".to_string());
    assert!(archive.check_password(&top.index).await.is_ok());
}

/// Nothing but its checksum tells a stored file decrypted with a wrong password from the real one,
/// so a small one is read to its end. Bigger than one chunk, or the first would say it anyway.
#[tokio::test]
async fn a_stored_locked_files_wrong_password_is_found_at_its_end() {
    let photo = vec![7u8; 3 << 20];
    let bytes = build_encrypted_stored_7z(&[("photos/a.raw", &photo)], "test-password");
    let archive = archive(&bytes, ArchiveFormat::SevenZ).await;
    let top = archive.top_level(archive.root()).await.expect("its names read");
    archive.set_password("a-wrong-password".to_string());
    let asked = archive.check_password(&top.index).await;
    assert!(
        matches!(
            asked,
            Err(VolumeError::NeedsPassword {
                wrong_attempt: true,
                ..
            })
        ),
        "{asked:?}"
    );
    archive.set_password("test-password".to_string());
    assert!(archive.check_password(&top.index).await.is_ok());
}
