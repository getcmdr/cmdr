//! Routing an archive whose extension the person added in Settings › Opening files
//! (`.ktmod`): its bytes decide the format, which is registered and drives
//! writability; no format means it stays a plain file. A built-in they removed is a
//! plain file too, and an edit to the table drops the routes it no longer names.
//! The byte detection itself is `cmdr-archive`'s (`detect_test.rs`).

use cmdr_fs::testing::test_volume_id;
use std::sync::Arc;

use cmdr_archive::ArchiveFormat;
use cmdr_archive::test_fixtures::{build_solid_7z, build_stored_rar, build_zip, stored};
use cmdr_fs::app_path::{AppPath, AppPathBuf, RelativeAppPath};
use cmdr_fs::archive_format::{ArchiveExtensionOverrides, ArchiveExtensions};
use cmdr_fs::testing::AppTestDir;

use super::{ArchiveFile, ArchiveWritability, VolumeManager};
use crate::file_system::volume::{InMemoryVolume, RoutedKind, Volume};
use crate::ignore_poison::IgnorePoison;

fn at(root: &AppPath, inner: &str) -> AppPathBuf {
    root.join_relative(RelativeAppPath::new(inner).expect("a relative inner path"))
        .expect("joins under the root")
}

/// The person's edits, by row: what the Settings fields fold into.
struct Edits<'a> {
    archives: &'a [&'a str],
    documents: &'a [&'a str],
    removed: &'a [&'a str],
}

/// `.ktmod` added to the Archives row.
const KTMOD: Edits<'static> = Edits {
    archives: &["ktmod"],
    documents: &[],
    removed: &[],
};

fn table(edits: &Edits<'_>) -> ArchiveExtensions {
    let strings = |list: &[&str]| list.iter().map(|x| (*x).to_owned()).collect();
    ArchiveExtensions::from_overrides(&ArchiveExtensionOverrides {
        added_archives: strings(edits.archives),
        added_documents: strings(edits.documents),
        removed: strings(edits.removed),
    })
}

/// A local test folder holding `name` with `bytes`, and a manager whose `root` is it,
/// routing by `edits` (its own table: no test edits the process-wide one).
fn on_disk(edits: Edits<'_>, name: &str, bytes: &[u8]) -> (AppTestDir, AppPathBuf, VolumeManager) {
    let dir = AppTestDir::new("added-extension-routing");
    std::fs::write(dir.native().join(name), bytes).expect("write the file");
    let path = at(dir.app_path(), name);
    let manager = VolumeManager::with_archive_extensions(table(&edits));
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );
    (dir, path, manager)
}

async fn names_in(volume: &dyn Volume, path: &AppPath) -> Vec<String> {
    let mut names: Vec<String> = volume
        .list_directory(path, None)
        .await
        .expect("lists")
        .iter()
        .map(|entry| entry.name.wire().into_owned())
        .collect();
    names.sort();
    names
}

fn format_of(volume: &Arc<dyn Volume>) -> ArchiveFormat {
    volume
        .as_any()
        .downcast_ref::<cmdr_archive::ArchiveVolume>()
        .expect("an archive volume")
        .format()
}

#[tokio::test]
async fn an_added_name_whose_bytes_are_a_zip_browses_and_is_writable() {
    let (_dir, ktmod, manager) = on_disk(KTMOD, "mod.ktmod", &build_zip(&[stored("textures/a.png", "fake")]));

    let resolved = manager.resolve_to_list("root", &ktmod).await;
    assert_eq!(resolved.routed, Some(RoutedKind::Archive));
    let volume = resolved.volume.expect("the archive volume");
    assert_eq!(
        format_of(&volume),
        ArchiveFormat::Zip,
        "registered with the bytes' format"
    );
    assert_eq!(names_in(volume.as_ref(), &ktmod).await, ["textures"]);
    assert!(
        manager
            .path_is_inside_archive("root", &at(&ktmod, "textures/a.png"))
            .await
    );
    assert_eq!(
        manager.archive_writability("root", &ktmod).await,
        ArchiveWritability::Writable
    );
    assert_eq!(
        manager.archive_writability("root", &at(&ktmod, "textures")).await,
        ArchiveWritability::Writable,
        "a path inside it asks about the archive"
    );
}

#[tokio::test]
async fn an_added_name_whose_bytes_are_a_7z_browses_read_only() {
    let (_dir, ktmod, manager) = on_disk(
        KTMOD,
        "packed.ktmod",
        &build_solid_7z(&[("readme.txt", b"fake readme")]),
    );

    let resolved = manager.resolve_to_list("root", &ktmod).await;
    assert_eq!(resolved.routed, Some(RoutedKind::Archive));
    let volume = resolved.volume.expect("the archive volume");
    assert_eq!(format_of(&volume), ArchiveFormat::SevenZ);
    assert_eq!(names_in(volume.as_ref(), &ktmod).await, ["readme.txt"]);
    assert_eq!(
        manager.archive_writability("root", &ktmod).await,
        ArchiveWritability::ReadOnly
    );
}

#[tokio::test]
async fn an_added_name_whose_bytes_are_text_stays_a_plain_file() {
    let (_dir, ktmod, manager) = on_disk(KTMOD, "notes.ktmod", b"plain fake notes, no archive here");

    assert!(!manager.resolve_to_list("root", &ktmod).await.is_routed());
    assert!(!manager.resolve("root", &at(&ktmod, "inner")).await.is_routed());
    assert!(!manager.path_crosses_archive_boundary("root", &ktmod).await);
    assert_eq!(
        manager.archive_writability("root", &ktmod).await,
        ArchiveWritability::NotAnArchive
    );
}

#[tokio::test]
async fn a_removed_built_in_is_a_plain_file() {
    let (_dir, comic, manager) = on_disk(
        Edits {
            archives: &[],
            documents: &[],
            removed: &["cbr"],
        },
        "issue_1.cbr",
        &build_stored_rar(&[("page1.jpg", b"fake page")]),
    );

    assert!(!manager.resolve_to_list("root", &comic).await.is_routed());
    assert_eq!(
        manager.archive_writability("root", &comic).await,
        ArchiveWritability::NotAnArchive
    );
}

#[tokio::test]
async fn an_added_name_inside_an_archive_routes_by_its_bytes_too() {
    let inner = build_zip(&[stored("a.txt", "fake")]);
    let (_dir, outer, manager) = on_disk(
        KTMOD,
        "outer.zip",
        &build_zip(&[stored("mod.ktmod", inner), stored("notes.ktmod", "plain fake notes")]),
    );

    let nested = manager.resolve_to_list("root", &at(&outer, "mod.ktmod")).await;
    assert_eq!(nested.routed, Some(RoutedKind::NestedArchive));
    assert_eq!(
        format_of(&nested.volume.expect("the nested archive")),
        ArchiveFormat::Zip
    );
    let plain = manager.resolve_to_list("root", &at(&outer, "notes.ktmod")).await;
    assert_eq!(
        plain.routed,
        Some(RoutedKind::Archive),
        "a text file stays a file of the outer zip"
    );
}

#[tokio::test]
async fn removing_an_added_extension_drops_the_route_it_registered() {
    let (_dir, ktmod, manager) = on_disk(KTMOD, "mod.ktmod", &build_zip(&[stored("a.txt", "fake")]));
    let routed = manager.resolve_to_list("root", &ktmod).await;
    let archive = routed.volume.expect("the archive volume");
    let registered = |manager: &VolumeManager| {
        manager
            .archive_lru
            .lock_ignore_poison()
            .iter()
            .filter(|id| {
                manager
                    .get(id.as_str())
                    .is_some_and(|volume| Arc::ptr_eq(&volume, &archive))
            })
            .count()
    };
    assert_eq!(registered(&manager), 1);

    // The person takes `.ktmod` off the list.
    manager.set_archive_extensions_for_test(ArchiveExtensions::BUILT_IN);
    assert_eq!(
        manager.unregister_archives_no_longer_named(),
        std::slice::from_ref(&ktmod)
    );
    assert_eq!(registered(&manager), 0, "no route keeps serving it as a folder");
    assert!(!manager.resolve_to_list("root", &ktmod).await.is_routed());
}

#[tokio::test]
async fn a_zip_added_to_the_docs_row_registers_as_a_writable_document() {
    let (_dir, odt, manager) = on_disk(
        Edits {
            archives: &[],
            documents: &["odt"],
            removed: &[],
        },
        "letter.odt",
        &build_zip(&[stored("content.xml", "fake")]),
    );
    let resolved = manager.resolve_to_list("root", &odt).await;
    assert_eq!(
        format_of(&resolved.volume.expect("the archive volume")),
        ArchiveFormat::Ooxml
    );
    assert_eq!(
        manager.archive_writability("root", &odt).await,
        ArchiveWritability::WritableDocument
    );

    // Moved to the Archives row: the route is swept and comes back as a plain zip.
    manager.set_archive_extensions_for_test(table(&Edits {
        archives: &["odt"],
        documents: &[],
        removed: &[],
    }));
    assert_eq!(
        manager.unregister_archives_no_longer_named(),
        std::slice::from_ref(&odt)
    );
    let resolved = manager.resolve_to_list("root", &odt).await;
    assert_eq!(
        format_of(&resolved.volume.expect("the archive volume")),
        ArchiveFormat::Zip
    );
}

#[tokio::test]
async fn a_file_replaced_under_its_added_name_reregisters_as_its_new_format() {
    let (dir, ktmod, manager) = on_disk(KTMOD, "mod.ktmod", &build_zip(&[stored("a.txt", "fake")]));
    assert_eq!(
        manager.archive_writability("root", &ktmod).await,
        ArchiveWritability::Writable
    );

    // The same name, now a 7z: a new identity, so the bytes are read again, and the
    // route registered as a zip is replaced.
    std::fs::write(
        dir.native().join("mod.ktmod"),
        build_solid_7z(&[("readme.txt", b"a fake readme, longer than the zip was")]),
    )
    .expect("replace the file");
    let resolved = manager.resolve_to_list("root", &ktmod).await;
    assert_eq!(
        format_of(&resolved.volume.expect("the archive volume")),
        ArchiveFormat::SevenZ
    );
    assert_eq!(
        manager.archive_writability("root", &ktmod).await,
        ArchiveWritability::ReadOnly
    );
}

#[tokio::test]
async fn a_route_confirmed_on_the_old_table_does_not_land_after_the_table_changed() {
    let (_dir, ktmod, manager) = on_disk(KTMOD, "mod.ktmod", &build_zip(&[stored("a.txt", "fake")]));
    let (zip_path, _inner, format) = manager
        .archive_confirmer()
        .confirm_on_disk(&ktmod)
        .expect("confirmed on the old table");

    // The person removes `.ktmod` while that confirm was in flight; it lands only now.
    manager.set_archive_extensions_for_test(ArchiveExtensions::BUILT_IN);
    let parent = manager.get("root").expect("the parent");
    let landed = manager.register_archive(
        test_volume_id("archive-late"),
        "root",
        parent,
        ArchiveFile::plain(zip_path, format),
        &ktmod,
        RoutedKind::Archive,
    );
    assert!(landed.is_none(), "a stale confirm registers nothing");
    assert!(manager.get("archive-late").is_none());
}

#[tokio::test]
async fn a_folder_named_like_an_added_extension_hands_over_to_the_archive_inside_it() {
    let dir = AppTestDir::new("added-extension-routing");
    std::fs::create_dir(dir.native().join("mods.ktmod")).expect("a folder named like an archive");
    std::fs::write(
        dir.native().join("mods.ktmod").join("pack.ktmod"),
        build_zip(&[stored("a.txt", "fake")]),
    )
    .expect("the archive");
    let manager = VolumeManager::with_archive_extensions(table(&KTMOD));
    manager.register(
        &test_volume_id("root"),
        Arc::new(InMemoryVolume::new("Root").with_local_fs_access()),
    );
    let pack = at(dir.app_path(), "mods.ktmod/pack.ktmod");

    let resolved = manager.resolve_to_list("root", &pack).await;
    assert_eq!(resolved.routed, Some(RoutedKind::Archive));
    assert_eq!(*resolved.volume.expect("the archive volume").root(), *pack);
    assert_eq!(
        manager
            .archive_writability("root", &at(dir.app_path(), "mods.ktmod"))
            .await,
        ArchiveWritability::NotAnArchive,
        "the folder itself is no archive"
    );
}
