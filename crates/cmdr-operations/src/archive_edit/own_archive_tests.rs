//! `own_archive.rs`: which landings put something on the archive they're read
//! from. The source volume here is a plain double standing in for the
//! archive's reader: the guard asks it only whether an entry is there, and
//! compares its lane with the destination's.

use std::sync::Arc;

use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, PathArithmetic, PathFlavor};
use cmdr_fs::volume::{BackendKind, InMemoryVolume, RoutedKind, Volume};

use super::own_archive::refuse_landing_on_its_own_archive;
use crate::types::{TransferLeaves, WriteOperationError};

/// A fixture path on the in-memory doubles: a POSIX volume path on every host (`from_text`
/// reads this host's flavor, which refuses `/a` on Windows).
fn app(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix).expect("an app path")
}

async fn archive_reader(entries: &[&str]) -> (Arc<InMemoryVolume>, Arc<dyn Volume>) {
    let reader = Arc::new(InMemoryVolume::new("test_archive").with_lane_key("test_drive"));
    for entry in entries {
        let entry = app(entry);
        let folder = entry.parent().expect("an entry sits in a folder");
        reader.create_directory_all(folder).await.expect("its folder seeds");
        reader
            .import_file_at(&entry, b"test bytes".to_vec(), None)
            .await
            .expect("an entry seeds");
    }
    let volume: Arc<dyn Volume> = Arc::clone(&reader) as Arc<dyn Volume>;
    (reader, volume)
}

async fn refusal(
    source: &Arc<dyn Volume>,
    sources: &[&str],
    dest_volume: &Arc<dyn Volume>,
    dest: &str,
) -> Option<(String, String)> {
    let sources: Vec<AppPathBuf> = sources.iter().map(|source| app(source)).collect();
    let dest = app(dest);
    let leaves = TransferLeaves::default();
    match refuse_landing_on_its_own_archive(source, Some(RoutedKind::Archive), &sources, dest_volume, &dest, &leaves)
        .await
    {
        Ok(()) => None,
        Err(WriteOperationError::LandsOnItsOwnArchive { source, archive }) => Some((source, archive)),
        Err(other) => panic!("not this refusal: {other:?}"),
    }
}

#[tokio::test]
async fn an_entry_named_like_its_archive_is_refused_onto_the_archives_folder() {
    let (_, volume) = archive_reader(&["/docs/box.zip/box.zip"]).await;
    assert_eq!(
        refusal(&volume, &["/docs/box.zip/box.zip"], &volume, "/docs").await,
        Some(("/docs/box.zip/box.zip".to_owned(), "/docs/box.zip".to_owned()))
    );
    // A case variant lands on the same name where names fold.
    let (_, volume) = archive_reader(&["/docs/box.zip/BOX.ZIP"]).await;
    assert!(
        refusal(&volume, &["/docs/box.zip/BOX.ZIP"], &volume, "/docs")
            .await
            .is_some()
    );
}

#[tokio::test]
async fn a_folder_merged_over_the_archives_folder_is_refused_only_when_it_holds_the_archives_name() {
    let (reader, volume) = archive_reader(&["/test/docs/box.zip/docs/box.zip", "/test/docs/box.zip/docs/a.txt"]).await;
    assert_eq!(
        refusal(&volume, &["/test/docs/box.zip/docs"], &volume, "/test").await,
        Some(("/test/docs/box.zip/docs".to_owned(), "/test/docs/box.zip".to_owned()))
    );
    // The same folder without an entry at the archive's place merges harmlessly.
    reader
        .delete(cmdr_fs::app_path!("/test/docs/box.zip/docs/box.zip"))
        .await
        .expect("the entry goes");
    assert_eq!(
        refusal(&volume, &["/test/docs/box.zip/docs"], &volume, "/test").await,
        None
    );
}

#[tokio::test]
async fn an_ordinary_extract_passes() {
    let (_, volume) = archive_reader(&["/docs/box.zip/box.zip", "/docs/box.zip/a.txt"]).await;
    let other_drive: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("test_other").with_lane_key("test_other_drive"));
    // Another folder, another name, or another drive reaches nothing of the archive.
    assert_eq!(
        refusal(&volume, &["/docs/box.zip/box.zip"], &volume, "/elsewhere").await,
        None
    );
    assert_eq!(refusal(&volume, &["/docs/box.zip/a.txt"], &volume, "/docs").await, None);
    assert_eq!(
        refusal(&volume, &["/docs/box.zip/box.zip"], &other_drive, "/docs").await,
        None
    );
}

#[tokio::test]
async fn an_entry_of_a_nested_archive_is_refused_onto_the_outer_archive() {
    let (_, volume) = archive_reader(&["/docs/outer.zip/inner.zip/outer.zip"]).await;
    assert_eq!(
        refusal(&volume, &["/docs/outer.zip/inner.zip/outer.zip"], &volume, "/docs").await,
        Some((
            "/docs/outer.zip/inner.zip/outer.zip".to_owned(),
            "/docs/outer.zip".to_owned()
        ))
    );
}

/// A file that unpacks itself has no archive's name, whether it's the archive that's read or one
/// around it: the drive says what's a file.
#[tokio::test]
async fn an_entry_is_refused_onto_an_archive_with_any_name() {
    let drive = InMemoryVolume::new("test_drive").with_lane_key("test_drive");
    drive.create_directory(&app("/docs")).await.expect("a folder");
    drive
        .create_file(&app("/docs/setup.exe"), b"an archive")
        .await
        .expect("a file");
    let drive: Arc<dyn Volume> = Arc::new(drive);
    for source in [
        "/docs/setup.exe/setup.exe",
        "/docs/setup.exe/SETUP.EXE",
        "/docs/setup.exe/inner.zip/setup.exe",
    ] {
        let (_, reader) = archive_reader(&[source]).await;
        let refused = refusal(&reader, &[source], &drive, "/docs").await;
        assert_eq!(
            refused,
            Some((source.to_owned(), "/docs/setup.exe".to_owned())),
            "{source}"
        );
    }
    // A folder merged over the one the archive is in.
    let (_, reader) = archive_reader(&["/docs/setup.exe/docs/setup.exe"]).await;
    let refused = refusal(&reader, &["/docs/setup.exe/docs"], &drive, "/").await;
    assert!(refused.is_some());
    // A plain folder above it is no archive.
    let (_, reader) = archive_reader(&["/docs/setup.exe/docs/a.txt"]).await;
    assert_eq!(refusal(&reader, &["/docs/setup.exe/docs"], &drive, "/").await, None);
}

/// A drive that can't say where a path really is (an SMB share) may still call `Docs` and `docs`
/// one folder, whichever of the names on the way is spelled another way.
#[tokio::test]
async fn an_entry_is_refused_onto_its_archive_in_any_case() {
    for (entry, source, dest) in [
        ("/docs/box.zip/box.zip", "/docs/box.zip/box.zip", "/Docs"),
        ("/docs/box.zip/Docs/box.zip", "/docs/box.zip/Docs", "/"),
        ("/docs/box.zip/docs/BOX.zip", "/docs/box.zip/docs", "/"),
    ] {
        let (_, volume) = archive_reader(&[entry]).await;
        assert!(
            refusal(&volume, &[source], &volume, dest).await.is_some(),
            "{entry} into {dest}"
        );
    }
}

/// A zip names its entries in bytes and a share its files in UTF-16 units (a 7z on a Linux disk
/// is the reverse), so an entry and the archive it's in spell one name two ways (#1244). The
/// extract lands on the archive all the same, so it's refused all the same: the archive's own
/// name, its folder's, and its name inside a folder that merges over its own.
#[tokio::test]
async fn an_entry_that_spells_its_archives_name_in_the_other_alphabet_is_refused() {
    let name = "x\u{10FEFF}.zip";
    let folder = "d\u{10FEFF}";
    // The archive's names under `/docs`, which are the entry's inside it too: the entry's first
    // name is selected and extracted into `/docs`.
    let cells: [&[&str]; 3] = [&[name], &[folder, "box.zip"], &["sub", name]];
    for (drive_kind, reader_kind) in [
        (BackendKind::Smb, BackendKind::Archive),
        // A double of a 7z's reader: only its alphabet is asked about.
        (BackendKind::Sftp, BackendKind::Smb),
    ] {
        for names in cells {
            let spelled = |names: &[&str], kind: BackendKind, dir: AppPathBuf| {
                names.iter().fold(dir, |dir, text| {
                    let name = AppNameBuf::from_native_text(text, kind.namer()).expect("a plain name");
                    dir.join(&name).expect("joins")
                })
            };
            let dest = app("/docs");
            let archive = spelled(names, drive_kind, dest.clone());
            let entry = spelled(names, reader_kind, archive.clone());
            let source = spelled(&names[..1], reader_kind, archive);
            let reader = InMemoryVolume::new("test_archive")
                .with_lane_key("test_drive")
                .with_backend_kind(reader_kind);
            let folder = entry.parent().expect("an entry sits in a folder");
            reader.create_directory_all(folder).await.expect("its folder seeds");
            reader
                .import_file_at(&entry, b"test bytes".to_vec(), None)
                .await
                .expect("an entry seeds");
            let reader: Arc<dyn Volume> = Arc::new(reader);
            let drive = InMemoryVolume::new("test_drive").with_lane_key("test_drive");
            let drive: Arc<dyn Volume> = Arc::new(drive.with_backend_kind(drive_kind));

            let refused = refuse_landing_on_its_own_archive(
                &reader,
                Some(RoutedKind::Archive),
                &[source],
                &drive,
                &dest,
                &TransferLeaves::default(),
            )
            .await;

            assert!(
                matches!(refused, Err(WriteOperationError::LandsOnItsOwnArchive { .. })),
                "{names:?} on {drive_kind:?}: {refused:?}"
            );
        }
    }
}
