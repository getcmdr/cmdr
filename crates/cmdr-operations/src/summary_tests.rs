use std::path::{Path, PathBuf};

use cmdr_fs::app_path::PathFlavor;

use super::*;

fn paths(raw: &[&str]) -> Vec<PathBuf> {
    raw.iter().map(|text| crate::testing::start_native_text(text)).collect()
}

/// A location test's app path: POSIX on every host (a scheme path too), else as a row spells it
/// (a relative path a starter handed over).
fn p(text: &str) -> AppPathBuf {
    AppPathBuf::parse(text, PathFlavor::Posix)
        .unwrap_or_else(|_| AppPath::from_listed_row(text).expect("a row spelling").into_owned())
}

#[test]
fn a_path_under_home_reads_with_a_tilde() {
    let home = p("/Users/test_user_3");
    assert_eq!(tildify(&p("/Users/test_user_3/Dropbox"), Some(&*home)), "~/Dropbox");
    assert_eq!(tildify(&p("/Users/test_user_3"), Some(&*home)), "~");
    // A sibling whose name only starts with the home folder's isn't inside it.
    assert_eq!(
        tildify(&p("/Users/test_user_3son/x"), Some(&*home)),
        "/Users/test_user_3son/x"
    );
    assert_eq!(tildify(&p("/Volumes/USB"), Some(&*home)), "/Volumes/USB");
    assert_eq!(tildify(&p("/tmp"), None), "/tmp");
}

#[test]
fn a_path_on_a_volume_reads_as_its_name_then_the_path_inside_it() {
    let root = &p("s3://key@host:9000/cmdr-s3-test");
    assert_eq!(
        location_on(
            "cmdr-s3-test",
            root,
            &p("s3://key@host:9000/cmdr-s3-test/target/folder")
        ),
        "cmdr-s3-test/target/folder"
    );
    assert_eq!(location_on("cmdr-s3-test", root, root), "cmdr-s3-test");
    // A path the starter handed over relative to the volume's root.
    assert_eq!(location_on("Phone", &p("/"), &p("DCIM/Camera")), "Phone/DCIM/Camera");
    assert_eq!(location_on("Phone", &p("/"), &p("/DCIM")), "Phone/DCIM");
}

/// The browser demo's one volume is "Macintosh HD" without being backed by a disk;
/// its labels read as the desktop's own disk's, never `root/Users/you`.
#[test]
fn a_volume_standing_in_for_the_own_disk_reads_like_it() {
    use cmdr_fs::volume::InMemoryVolume;
    let disk = InMemoryVolume::new("Macintosh HD").standing_in_for_own_disk("/Users/you");
    assert_eq!(volume_location(&disk, &p("/Users/you")), "~");
    assert_eq!(volume_location(&disk, &p("/Users/you/Documents")), "~/Documents");
    assert_eq!(volume_location(&disk, &p("/Applications")), "/Applications");
    let phone = InMemoryVolume::new("Phone");
    assert_eq!(volume_location(&phone, &p("/DCIM")), "Phone/DCIM");
}

/// A location is app text, the wire spelling every typed carrier sends: on Windows a local
/// path reads `D:/Data/photos`, which the queue row shows through `shownPath`, ❌ never the
/// native `D:\Data\photos` its last-folder split can't cut.
#[test]
#[cfg(windows)]
fn a_windows_location_is_the_app_spelling() {
    assert_eq!(local_location(Path::new(r"D:\Data\photos")), "D:/Data/photos");
}

#[test]
fn items_name_the_first_sources_and_count_all_of_them() {
    let sources: Vec<PathBuf> = (0..25).map(|i| PathBuf::from(format!("/a/item-{i}"))).collect();

    let items = operation_items(&sources, None, Some("~/a".into()), Some("~/b".into()));

    assert_eq!(items.count, 25);
    assert_eq!(items.names.len(), ITEM_NAMES_SHOWN);
    assert_eq!(items.names.first().map(String::as_str), Some("item-0"));
    assert_eq!((items.from.as_deref(), items.to.as_deref()), (Some("~/a"), Some("~/b")));
}

#[test]
fn kinds_that_dont_add_up_to_the_sources_are_dropped() {
    let sources = paths(&["/a/x", "/a/y", "/a/z"]);
    let honest = ItemKinds { files: 1, folders: 2 };
    let off = ItemKinds { files: 1, folders: 1 };

    assert_eq!(operation_items(&sources, Some(honest), None, None).kinds, Some(honest));
    assert_eq!(
        operation_items(&sources, Some(off), None, None).kinds,
        None,
        "a split that miscounts would name the wrong things, so the row says \"3 items\" instead"
    );
}

#[test]
fn a_local_summary_comes_from_the_sources_parent_and_goes_to_the_destination() {
    let sources = paths(&["/Volumes/USB/photos/a.jpg", "/Volumes/USB/photos/b.jpg"]);

    let summary = path_summary(
        &sources,
        Some(Path::new("/Volumes/Backup/2026")),
        Some(ItemKinds { files: 2, folders: 0 }),
    );

    let items = summary.items.expect("a transfer names its items");
    assert_eq!(items.from.as_deref(), Some("/Volumes/USB/photos"));
    assert_eq!(items.to.as_deref(), Some("/Volumes/Backup/2026"));
    assert_eq!(items.kinds, Some(ItemKinds { files: 2, folders: 0 }));
}

#[test]
fn a_delete_summary_has_no_destination() {
    let summary = path_summary(&paths(&["/tmp/x"]), None, None);

    assert_eq!(summary.items.expect("a delete names its items").to, None);
}

/// A copy to a USB drive read "to /Volumes/USB", and a synchronize run to the same folder "to USB/sync".
#[cfg(unix)]
#[test]
fn a_copy_to_a_drive_names_the_drive_as_a_synchronize_run_does() {
    let side = |id: &str, name: &str, root: &str| {
        TransferSide::new(
            cmdr_fs::testing::test_volume_id(id),
            name.to_string(),
            PathBuf::from(root),
        )
    };
    let own = TransferSide::new(
        root_volume_id_ref().to_owned(),
        "Macintosh HD".to_string(),
        PathBuf::from("/"),
    );
    let sources = [PathBuf::from("/Applications/trip.mov")];
    let read = |sides: Option<&TransferSides>, to: &str| {
        let items = transfer_summary(&sources, Path::new(to), None, sides)
            .items
            .expect("items");
        (items.from.expect("from"), items.to.expect("to"))
    };
    let to_drive = TransferSides::new(own.clone(), side("usb", "USB", "/Volumes/USB"));
    for (to, reads) in [("/Volumes/USB", "USB"), ("/Volumes/USB/sync", "USB/sync")] {
        assert_eq!(
            read(Some(&to_drive), to),
            ("/Applications".to_string(), reads.to_string())
        );
    }
    // One that isn't on the side it was given reads as the path it is, and so does one with no sides.
    assert_eq!(read(Some(&to_drive), "/Volumes/Other").1, "/Volumes/Other");
    assert_eq!(read(None, "/Volumes/USB").1, "/Volumes/USB");
    let within = TransferSides::new(own.clone(), own);
    assert_eq!(read(Some(&within), "/opt").1, "/opt");
}
