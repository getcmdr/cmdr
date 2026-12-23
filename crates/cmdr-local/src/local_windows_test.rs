//! `LocalWindowsVolume`'s own cells, run on real NTFS: the hostile cases the data-safety rule
//! asks of a rename that only Windows has (a name another program holds open, a read-only
//! file, a path past `MAX_PATH`), the hidden attribute, junctions and file vs folder symlinks,
//! and a relative row path spelled with `\`.
//! The cells every OS shares are in `local_volume_test.rs`.

#![cfg(target_os = "windows")] // Win32 share modes, attributes, `MAX_PATH`, and junctions

use std::fs::OpenOptions;
use std::os::windows::fs::OpenOptionsExt as _;

use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::{Volume, VolumeError};

use crate::local_conformance_test::junction;
use crate::test_support::{at, volume_at};

/// `FILE_SHARE_READ` alone: another program reading the file, refusing writers and deleters,
/// which is how Office and most editors hold a document open.
const FILE_SHARE_READ: u32 = 0x1;

/// A name another program holds open (no `FILE_SHARE_DELETE`): the exclusive rename refuses
/// because the name is taken, and the forced one refuses because Windows won't replace an
/// open file. Neither may touch its bytes.
#[tokio::test]
async fn a_rename_onto_a_file_another_program_holds_open_leaves_it_whole() {
    let test_dir = AppTestDir::new("win_rename_held_open");
    let volume = volume_at(&test_dir);
    volume
        .create_file(&at(&volume, "new.txt"), b"replacement")
        .await
        .expect("create");
    volume
        .create_file(&at(&volume, "doc.txt"), b"the open document")
        .await
        .expect("create");
    let _held = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(test_dir.native().join("doc.txt"))
        .expect("hold the document open");

    let exclusive = volume
        .rename(&at(&volume, "new.txt"), &at(&volume, "doc.txt"), false)
        .await
        .expect_err("the name is taken");
    assert!(matches!(exclusive, VolumeError::AlreadyExists(_)), "got {exclusive:?}");

    let forced = volume
        .rename(&at(&volume, "new.txt"), &at(&volume, "doc.txt"), true)
        .await
        .expect_err("Windows refuses to replace a file another program holds open");
    assert!(
        !matches!(forced, VolumeError::NotFound(_) | VolumeError::AlreadyExists(_)),
        "a held file is neither missing nor a name clash, got {forced:?}"
    );

    assert_eq!(
        std::fs::read(test_dir.native().join("doc.txt")).expect("read"),
        b"the open document"
    );
    assert_eq!(
        std::fs::read(test_dir.native().join("new.txt")).expect("read"),
        b"replacement"
    );
}

/// A read-only destination: the exclusive rename refuses it as taken; the forced one either
/// replaces it whole or refuses and leaves it whole, never anything in between.
#[tokio::test]
async fn a_forced_rename_onto_a_read_only_file_is_all_or_nothing() {
    let test_dir = AppTestDir::new("win_rename_read_only");
    let volume = volume_at(&test_dir);
    volume
        .create_file(&at(&volume, "new.txt"), b"replacement")
        .await
        .expect("create");
    volume
        .create_file(&at(&volume, "locked.txt"), b"read-only")
        .await
        .expect("create");
    let locked = test_dir.native().join("locked.txt");
    let mut permissions = std::fs::metadata(&locked).expect("stat").permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&locked, permissions).expect("set read-only");

    let exclusive = volume
        .rename(&at(&volume, "new.txt"), &at(&volume, "locked.txt"), false)
        .await
        .expect_err("the name is taken");
    assert!(matches!(exclusive, VolumeError::AlreadyExists(_)), "got {exclusive:?}");

    match volume
        .rename(&at(&volume, "new.txt"), &at(&volume, "locked.txt"), true)
        .await
    {
        Ok(()) => {
            assert_eq!(std::fs::read(&locked).expect("read"), b"replacement");
            assert!(
                !test_dir.native().join("new.txt").exists(),
                "a replace moves the source"
            );
        }
        Err(_) => {
            assert_eq!(std::fs::read(&locked).expect("read"), b"read-only");
            assert_eq!(
                std::fs::read(test_dir.native().join("new.txt")).expect("read"),
                b"replacement"
            );
        }
    }
    let mut permissions = std::fs::metadata(&locked).expect("stat").permissions();
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "Windows has one read-only bit; clearing it lets TestDir clean up"
    )]
    permissions.set_readonly(false);
    let _ = std::fs::set_permissions(&locked, permissions);
}

fn icacls(path: &std::path::Path, args: &[&str]) {
    let status = std::process::Command::new("icacls")
        .arg(path)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("run icacls");
    assert!(status.success(), "icacls {} {args:?}", path.display());
}

fn set_read_only(path: &std::path::Path, read_only: bool) {
    let mut permissions = std::fs::metadata(path).expect("stat").permissions();
    #[allow(
        clippy::permissions_set_readonly_false,
        reason = "Windows has one read-only bit; clearing it lets TestDir clean up"
    )]
    permissions.set_readonly(read_only);
    std::fs::set_permissions(path, permissions).expect("set the attribute");
}

/// A read-only file is Windows' Locked: `delete` refuses it the way macOS's `unlink` refuses
/// a Locked file, where `std::fs::remove_file` alone would delete it. `clear_blockers` (a
/// consented move's unlock, a reversal's retry) clears it, and the retry deletes. A folder's
/// read-only bit is Explorer's customization marker, so there's nothing to clear on one.
#[tokio::test]
async fn a_delete_refuses_a_read_only_file_until_its_blockers_are_cleared() {
    let test_dir = AppTestDir::new("win_delete_read_only");
    let volume = volume_at(&test_dir);
    volume
        .create_file(&at(&volume, "frozen.txt"), b"keep me")
        .await
        .expect("create");
    volume
        .create_directory(&at(&volume, "customized"))
        .await
        .expect("mkdir");
    let frozen = test_dir.native().join("frozen.txt");
    set_read_only(&frozen, true);
    set_read_only(&test_dir.native().join("customized"), true);

    let refused = volume
        .delete(&at(&volume, "frozen.txt"))
        .await
        .expect_err("a read-only file refuses its delete");
    assert!(
        matches!(refused, VolumeError::PermissionDenied { .. }),
        "got {refused:?}"
    );
    assert_eq!(std::fs::read(&frozen).expect("read"), b"keep me");

    assert!(matches!(
        volume.clear_blockers(&at(&volume, "frozen.txt")).await,
        cmdr_fs::metadata::Unblock::Cleared(_)
    ));
    volume
        .delete(&at(&volume, "frozen.txt"))
        .await
        .expect("cleared, it goes");
    assert!(!frozen.exists());
    assert_eq!(
        volume.clear_blockers(&at(&volume, "customized")).await,
        cmdr_fs::metadata::Unblock::NothingToClear,
        "a folder's marker isn't a lock"
    );
    set_read_only(&test_dir.native().join("customized"), false);
}

/// A tree whose paths pass `MAX_PATH` (260): creating, listing, stat'ing, renaming, and
/// deleting all reach it through the `\\?\` form.
#[tokio::test]
async fn a_path_past_max_path_lists_renames_and_deletes() {
    let test_dir = AppTestDir::new("win_long_path");
    let volume = volume_at(&test_dir);
    let segment = "a_folder_name_of_fifty_characters_for_long_paths__";
    let mut deep = String::new();
    for _ in 0..6 {
        deep = if deep.is_empty() {
            segment.to_string()
        } else {
            format!("{deep}/{segment}")
        };
        volume
            .create_directory(&at(&volume, &deep))
            .await
            .expect("mkdir under a long path");
    }
    let file = format!("{deep}/file.txt");
    let full = format!("{}/{file}", volume.root().wire());
    assert!(
        full.len() > 300,
        "the cell must pass MAX_PATH, got {} chars",
        full.len()
    );

    volume
        .create_file(&at(&volume, &file), b"deep bytes")
        .await
        .expect("create a long-path file");
    let listed = volume
        .list_directory(&at(&volume, &deep), None)
        .await
        .expect("list a long-path folder");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, "file.txt");
    assert_eq!(listed[0].path, full, "a listed entry carries its app path");
    assert_eq!(listed[0].size, Some(10));

    let entry = volume
        .get_metadata(&at(&volume, &file))
        .await
        .expect("stat a long-path file");
    assert_eq!(entry.path, full);

    let renamed = format!("{deep}/renamed.txt");
    volume
        .rename(&at(&volume, &file), &at(&volume, &renamed), false)
        .await
        .expect("rename under a long path");
    volume
        .delete(&at(&volume, &renamed))
        .await
        .expect("delete a long-path file");
    assert!(
        volume
            .list_directory(&at(&volume, &deep), None)
            .await
            .expect("list")
            .is_empty()
    );
}

#[tokio::test]
async fn a_listing_reads_the_hidden_attribute() {
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    let test_dir = AppTestDir::new("win_hidden_attribute");
    let volume = volume_at(&test_dir);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .attributes(FILE_ATTRIBUTE_HIDDEN)
        .open(test_dir.native().join("secret.txt"))
        .expect("create a hidden file");
    volume
        .create_file(&at(&volume, "plain.txt"), b"x")
        .await
        .expect("create");

    let listed = volume.list_directory(&at(&volume, ""), None).await.expect("list");
    let hidden = |name: &str| listed.iter().find(|e| e.name == name).expect(name).is_hidden;
    assert!(hidden("secret.txt"));
    assert!(!hidden("plain.txt"));
}

#[tokio::test]
async fn a_folder_symlink_deletes_as_the_link_and_keeps_the_target() {
    let test_dir = AppTestDir::new("win_delete_dir_link");
    let volume = volume_at(&test_dir);
    volume.create_directory(&at(&volume, "real")).await.expect("mkdir");
    volume
        .create_file(&at(&volume, "real/keep.txt"), b"keep")
        .await
        .expect("create");
    junction(test_dir.native(), "link", "real");

    volume.delete(&at(&volume, "link")).await.expect("delete the junction");

    assert!(!test_dir.native().join("link").exists());
    assert_eq!(
        std::fs::read(test_dir.native().join("real/keep.txt")).expect("read"),
        b"keep"
    );
}

/// A folder whose DACL denies everyone `FILE_ADD_FILE` (`icacls /deny *S-1-1-0:(WD)`, which binds
/// an administrator too) answers `NoPermission`; a folder wearing the read-only attribute (Explorer's
/// customization marker) stays writable.
#[tokio::test]
async fn write_access_reads_the_dacl_and_ignores_a_folders_read_only_bit() {
    use cmdr_fs::volume::{UnwritableReason, WriteAccess};
    let test_dir = AppTestDir::new("win_write_access");
    let volume = volume_at(&test_dir);
    volume.create_directory(&at(&volume, "denied")).await.expect("mkdir");
    volume
        .create_directory(&at(&volume, "customized"))
        .await
        .expect("mkdir");
    let denied = test_dir.native().join("denied");
    icacls(&denied, &["/deny", "*S-1-1-0:(WD)"]);
    set_read_only(&test_dir.native().join("customized"), true);

    let denied_access = volume.write_access_at(&at(&volume, "denied")).await;
    let customized_access = volume.write_access_at(&at(&volume, "customized")).await;
    icacls(&denied, &["/remove:d", "*S-1-1-0"]);
    set_read_only(&test_dir.native().join("customized"), false);

    assert_eq!(
        denied_access,
        WriteAccess::Unwritable {
            reason: UnwritableReason::NoPermission
        }
    );
    assert_eq!(customized_access, WriteAccess::Writable);
}

/// A copy into a folder link lands in the target, so the target answers, ❌ never the link's own
/// DACL.
#[tokio::test]
async fn write_access_of_a_folder_link_is_its_targets() {
    use cmdr_fs::volume::{UnwritableReason, WriteAccess};
    let test_dir = AppTestDir::new("win_write_access_link");
    let volume = volume_at(&test_dir);
    for folder in ["denied", "open"] {
        volume.create_directory(&at(&volume, folder)).await.expect("mkdir");
    }
    junction(test_dir.native(), "to_denied", "denied");
    junction(test_dir.native(), "to_open", "open");
    icacls(&test_dir.native().join("denied"), &["/deny", "*S-1-1-0:(WD)"]);
    icacls(&test_dir.native().join("to_open"), &["/deny", "*S-1-1-0:(WD)", "/L"]);

    let refused = volume.write_access_at(&at(&volume, "to_denied")).await;
    let allowed = volume.write_access_at(&at(&volume, "to_open")).await;
    let target = volume.write_access_at(&at(&volume, "open")).await;
    icacls(&test_dir.native().join("denied"), &["/remove:d", "*S-1-1-0"]);

    assert_eq!(target, WriteAccess::Writable, "`/L` denies the link alone");
    let no_permission = WriteAccess::Unwritable {
        reason: UnwritableReason::NoPermission,
    };
    assert_eq!(refused, no_permission, "to the denied folder: {refused:?}");
    assert_eq!(allowed, WriteAccess::Writable, "to the open folder: {allowed:?}");
}

/// A folder `open.` answers for itself, ❌ never for the `open` a plain Win32 path reaches.
#[test]
fn write_access_of_a_folder_with_a_trailing_period_is_its_own() {
    use cmdr_fs::volume::{UnwritableReason, WriteAccess};
    let test_dir = AppTestDir::new("win_write_access_period");
    let plain = test_dir.native();
    // `std` makes `open.` only through the verbatim spelling: plainly, both names are `open`.
    let verbatim = test_dir.app_path().to_native().expect("a drive path");
    for folder in ["open", "open."] {
        std::fs::create_dir(verbatim.join(folder)).expect("mkdir");
    }
    icacls(&plain.join("open"), &["/deny", "*S-1-1-0:(WD)"]);

    let odd = crate::write_access_of(&plain.join("open."));
    let neighbor = crate::write_access_of(&plain.join("open"));
    icacls(&plain.join("open"), &["/remove:d", "*S-1-1-0"]);

    assert_eq!(odd, WriteAccess::Writable);
    assert_eq!(
        neighbor,
        WriteAccess::Unwritable {
            reason: UnwritableReason::NoPermission
        }
    );
}

/// A share's DACL names the server's accounts, so a local `AccessCheck` can't refuse there, however
/// the path reaches the share: its UNC name, or a local symlink to it. This PC's own admin share
/// stands in for a NAS.
#[tokio::test]
async fn a_dacl_refusal_on_a_share_is_unknown_through_a_local_link_too() {
    use cmdr_fs::volume::WriteAccess;
    let test_dir = AppTestDir::new("win_write_access_share");
    let denied = test_dir.native().join("denied");
    std::fs::create_dir(&denied).expect("mkdir");
    let local = denied.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let (drive, below) = local.split_once(':').expect("a drive path");
    let share = std::path::PathBuf::from(format!(r"\\localhost\{drive}$\{}", below.trim_start_matches('\\')));
    assert!(share.is_dir(), "no admin share at {}", share.display());
    std::os::windows::fs::symlink_dir(&share, test_dir.native().join("to_share")).expect("link to the share");
    icacls(&denied, &["/deny", "*S-1-1-0:(WD)"]);

    let by_name = crate::write_access_of(&share);
    let by_link = crate::write_access_of(&test_dir.native().join("to_share"));
    icacls(&denied, &["/remove:d", "*S-1-1-0"]);

    assert_eq!(by_name, WriteAccess::Unknown, "by its UNC name: {by_name:?}");
    assert_eq!(by_link, WriteAccess::Unknown, "through the link: {by_link:?}");
}

/// A junction is a link to the volume: its target reads back (absolute, `std`'s spelling), it
/// kinds as a link, and a plain file and folder read as no link.
#[tokio::test]
async fn a_junction_reads_its_target_and_kinds_as_a_link() {
    let test_dir = AppTestDir::new("win_junction_target");
    let volume = volume_at(&test_dir);
    volume.create_directory(&at(&volume, "real")).await.expect("mkdir");
    volume
        .create_file(&at(&volume, "plain.txt"), b"x")
        .await
        .expect("create");
    junction(test_dir.native(), "link", "real");

    let target = volume
        .read_link_target(&at(&volume, "link"))
        .await
        .expect("a junction reads")
        .expect("a junction is a link");
    assert_eq!(
        std::fs::canonicalize(&target).expect("the target resolves"),
        std::fs::canonicalize(test_dir.native().join("real")).expect("the folder resolves"),
        "{target:?}"
    );
    assert_eq!(
        volume.entry_kind(&at(&volume, "link")).await.expect("kind"),
        cmdr_fs::volume::EntryKind::Symlink
    );
    for plain in ["real", "plain.txt"] {
        assert_eq!(
            volume.read_link_target(&at(&volume, plain)).await.expect("answers"),
            None,
            "{plain} is no link"
        );
    }
}

/// The volume makes a FOLDER link for a target that's a folder (so Explorer and `cd` enter
/// it) and a file link otherwise, and a delete takes the folder link alone.
#[tokio::test]
async fn a_symlink_is_a_folder_link_exactly_when_its_target_is_a_folder() {
    if cmdr_fs::testing::skip_without_symlinks() {
        return;
    }
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
    let test_dir = AppTestDir::new("win_symlink_kinds");
    let volume = volume_at(&test_dir);
    volume.create_directory(&at(&volume, "real")).await.expect("mkdir");
    volume
        .create_file(&at(&volume, "real/keep.txt"), b"keep")
        .await
        .expect("create");
    let link_is_folder = |name: &str| {
        let meta = std::fs::symlink_metadata(test_dir.native().join(name)).expect("the link is there");
        assert!(meta.is_symlink(), "{name} is a link");
        meta.file_attributes() & FILE_ATTRIBUTE_DIRECTORY != 0
    };

    for (link, target, folder) in [
        ("to-folder", "real", true),
        // A relative target carried from macOS or Linux spells its separators `/`.
        ("to-file", "real/keep.txt", false),
        ("to-file-native", "real\\keep.txt", false),
        ("to-nothing", "gone", false),
    ] {
        volume
            .create_symlink(&at(&volume, link), std::path::Path::new(target))
            .await
            .unwrap_or_else(|e| panic!("{link}: {e:?}"));
        assert_eq!(link_is_folder(link), folder, "{link}");
        let read = volume
            .read_link_target(&at(&volume, link))
            .await
            .expect("reads")
            .expect("a link");
        assert_eq!(
            read.as_os_str(),
            target.replace('\\', "/").as_str(),
            "{link}'s relative target reads back with `/`, so it resolves on macOS and Linux too"
        );
    }
    for link in ["to-file", "to-file-native"] {
        assert_eq!(
            std::fs::read(test_dir.native().join(link)).unwrap_or_else(|e| panic!("the link {link} must open: {e}")),
            b"keep"
        );
    }

    volume.delete(&at(&volume, "to-folder")).await.expect("delete the link");
    assert!(std::fs::symlink_metadata(test_dir.native().join("to-folder")).is_err());
    assert_eq!(
        std::fs::read(test_dir.native().join("real/keep.txt")).expect("read"),
        b"keep",
        "the target folder keeps its contents"
    );
}

/// A relative row path (spelled with `/` or with `Path::join`'s `\`) lands under the root; a
/// `..` is refused typed at the row door, ❌ never resolved by text, and creates nothing.
#[tokio::test]
async fn a_relative_row_path_lands_under_the_root_and_a_dot_dot_is_refused() {
    use cmdr_fs::app_path::AppPath;

    let test_dir = AppTestDir::new("win_relative");
    let volume = volume_at(&test_dir);
    std::fs::create_dir(test_dir.native().join("a")).expect("a");
    volume
        .create_file(&AppPath::from_listed_row("a/one.txt").expect("a row path"), b"1")
        .await
        .expect("a slashed relative path");
    volume
        .create_file(&AppPath::from_listed_row(r"a\two.txt").expect("a row path"), b"2")
        .await
        .expect("a backslashed relative path");
    assert_eq!(std::fs::read(test_dir.native().join("a/one.txt")).expect("read"), b"1");
    assert_eq!(std::fs::read(test_dir.native().join("a/two.txt")).expect("read"), b"2");

    let refused = AppPath::from_listed_row("a/../three.txt");
    assert!(refused.is_err(), "{refused:?}");
    assert!(!test_dir.native().join("three.txt").exists());
}

/// A case-only rename's old spelling reads as gone to the watcher's stat, though NTFS's own stat
/// still answers for it, and the new one as the entry under its own name.
#[test]
fn a_case_only_rename_leaves_the_old_spelling_gone_for_the_watcher() {
    use crate::reading::get_single_entry;

    let test_dir = AppTestDir::new("win_case_rename");
    std::fs::write(test_dir.native().join("a.txt"), b"x").expect("write");
    std::fs::rename(test_dir.native().join("a.txt"), test_dir.native().join("A.txt")).expect("case-only rename");

    let root = test_dir.app_path().wire();
    let old = std::path::PathBuf::from(format!("{root}/a.txt"));
    let new = std::path::PathBuf::from(format!("{root}/A.txt"));
    assert!(std::fs::metadata(&old).is_ok(), "NTFS answers case-insensitively");
    let err = get_single_entry(&old, cmdr_fs::volume::host::VolumeHost::detached().listings())
        .expect_err("the old spelling isn't on disk");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    let entry =
        get_single_entry(&new, cmdr_fs::volume::host::VolumeHost::detached().listings()).expect("the new spelling is");
    assert_eq!(entry.name, "A.txt");
    assert_eq!(
        get_single_entry(
            &test_dir.native().join("gone.txt"),
            cmdr_fs::volume::host::VolumeHost::detached().listings()
        )
        .expect_err("nothing there")
        .kind(),
        std::io::ErrorKind::NotFound
    );
}

/// A watch opens the folder's verbatim form, so a path past `MAX_PATH` arms, and its event
/// paths come back in the app spelling the listing and its rows carry.
#[test]
fn a_watch_opens_the_verbatim_path_and_its_events_read_back_in_the_app_spelling() {
    use crate::reading::{listing_spelling_of, watch_os_path};
    use std::path::{Path, PathBuf};

    assert_eq!(
        watch_os_path(Path::new("C:/Users/test_user_1")).expect("an app path"),
        PathBuf::from(r"\\?\C:\Users\test_user_1")
    );
    assert_eq!(
        listing_spelling_of(Path::new(r"\\?\C:\Users\test_user_1\a.txt")),
        PathBuf::from("C:/Users/test_user_1/a.txt")
    );
    assert_eq!(
        listing_spelling_of(Path::new(r"\\?\UNC\testnas.local\share\x\a.txt")),
        PathBuf::from("//testnas.local/share/x/a.txt")
    );

    let test_dir = AppTestDir::new("win_watch_long");
    let mut long = test_dir.app_path().wire().into_owned();
    while long.len() < 300 {
        long.push_str("/a-folder-name-of-forty-characters-123456");
    }
    let os = watch_os_path(Path::new(&long)).expect("a long app path");
    std::fs::create_dir_all(&os).expect("the verbatim form makes a long path");
    assert!(os.is_dir());
    assert_eq!(
        listing_spelling_of(&os.join("x.txt")),
        PathBuf::from(format!("{long}/x.txt"))
    );
}

/// A local drive carries a listing watch (#1330), and its coverage is the host's answer for the
/// folder in the app spelling the listing cache keys on (`C:/…`, never `\\?\C:\…`): the
/// watcher decided it at arm time from the drive kind.
#[test]
fn a_local_drive_watches_its_listings_and_asks_the_host_in_the_app_spelling() {
    use cmdr_fs::volume::WatchCoverage;
    use cmdr_fs::volume::host::VolumeHost;
    use cmdr_fs::volume::host::listings::RecordingListings;
    use std::sync::Arc;

    let test_dir = AppTestDir::new("win_watch_coverage");
    let shown = cmdr_fs::app_path::AppPath::from_normalized(&format!("{}/shown", test_dir.app_path().wire()))
        .expect("the test dir's app path")
        .to_owned();
    let listings = RecordingListings::new().with_local_watch_coverage(&shown, WatchCoverage::EveryWriter);
    let host = VolumeHost::builder().listings(Arc::new(listings)).build();
    let volume = crate::LocalWindowsVolume::local_folder_at("Test", test_dir.app_path().to_owned(), host);

    assert!(volume.can_watch_listings());
    assert_eq!(
        volume.listing_watch_coverage(&at(&volume, "shown")),
        WatchCoverage::EveryWriter
    );
    assert_eq!(
        volume.listing_watch_coverage(&at(&volume, "elsewhere")),
        WatchCoverage::None
    );
}

/// A folder handed over the way `TEMP` spells it (`C:\Users\RUNNER~1\…` on the hosted CI
/// runner): the volume roots at its long spelling, the one its own listing answers. Test
/// scratch space is spelled long everywhere else (`cmdr_fs::testing::scratch_root`), so this
/// is the cell that keeps a real short root reaching `short_names::long_root` on a real disk.
/// On a `TEMP` with no short name, both spellings are one and it holds trivially.
#[tokio::test]
async fn a_root_handed_over_as_temp_spells_it_roots_at_the_long_spelling() {
    use cmdr_fs::volume::host::VolumeHost;

    let test_dir = AppTestDir::new("win_short_temp_root");
    std::fs::write(test_dir.native().join("inside.txt"), b"x").expect("write");
    let rest = test_dir
        .native()
        .strip_prefix(cmdr_fs::testing::scratch_root())
        .expect("a scratch dir sits under the scratch root");
    // allowed-fixed-temp-dir: no fixture here, only the OS's own spelling of the scratch root
    let as_temp_spells_it = std::env::temp_dir().join(rest);

    let volume = crate::LocalWindowsVolume::local_folder("Test", as_temp_spells_it, VolumeHost::detached());

    assert_eq!(volume.root(), test_dir.app_path());
    let listed = volume.list_directory(&at(&volume, ""), None).await.expect("list");
    assert!(listed.iter().any(|e| e.name == "inside.txt"), "got {listed:?}");
}

/// "Change attributes" sends the whole settable word, so it must send back the bits it
/// doesn't name: `NOT_CONTENT_INDEXED` (`attrib +I`) rides through a Hidden and Read-only
/// change.
#[tokio::test]
async fn a_dos_change_keeps_the_attribute_bits_it_doesnt_name() {
    use cmdr_fs::metadata::{AttributeChange, BitChange, DosAttributes};
    use std::os::windows::fs::MetadataExt as _;
    const NOT_CONTENT_INDEXED: u32 = 0x2000;

    let test_dir = AppTestDir::new("win_dos_change_keeps_bits");
    let volume = volume_at(&test_dir);
    volume.create_file(&at(&volume, "a.txt"), b"a").await.unwrap();
    let native = test_dir.native().join("a.txt");
    let status = std::process::Command::new("attrib")
        .arg("+I")
        .arg(&native)
        .status()
        .expect("run attrib");
    assert!(status.success());
    assert_ne!(
        std::fs::metadata(&native).unwrap().file_attributes() & NOT_CONTENT_INDEXED,
        0
    );

    let path = at(&volume, "a.txt");
    let current = volume.read_attributes(&path).await.unwrap();
    let change = AttributeChange::NONE.with_dos(DosAttributes::HIDDEN | DosAttributes::READ_ONLY, BitChange::On);
    let landed = volume.write_attributes(&path, &change.target(&current)).await.unwrap();

    assert!(landed.dos.contains(DosAttributes::HIDDEN | DosAttributes::READ_ONLY));
    assert_ne!(
        std::fs::metadata(&native).unwrap().file_attributes() & NOT_CONTENT_INDEXED,
        0,
        "the bit it doesn't name survives"
    );
    let cleared = AttributeChange::NONE.with_dos(DosAttributes::READ_ONLY, BitChange::Off);
    volume.write_attributes(&path, &cleared.target(&landed)).await.unwrap();
}
