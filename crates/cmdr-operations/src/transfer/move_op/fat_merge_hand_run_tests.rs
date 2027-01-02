//! A folder moved into one of the same name on a real FAT32 and a real exFAT image (macOS), where
//! the kernel keeps `name`'s tags in `._name` and moves that file along with `name`.
//!
//! ❗ HAND-RUN, never in a lane: an FSKit `msdos` unmount kernel-panicked a Mac
//! (`crates/cmdr-index/src/indexing/tests/CLAUDE.md`), so each test attaches its image once, runs
//! every cell on it, and detaches it once, and `pnpm check disk-images` subtracts this module
//! (`diskImageHandRunTestAtoms`). Run it with
//! `cargo nextest run -p cmdr-operations --run-ignored only -E 'test(fat_merge_hand_run::)'`.
//! What needs no such drive is in `merge_sidecars_tests.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::disk_images::{CreateFs, DiskImage, DiskImageSession};
use cmdr_fs::testing::{TestDir, wait_until};
use cmdr_operation_log::types::OperationId;

use super::test_support::{OnAnnounce, make_state, run_cross_fs_move, run_cross_fs_move_on, run_same_fs_move};
use crate::event_sinks::CollectorEventSink;
use crate::state::OperationIntent;
use crate::testing::TestOperations;
use crate::types::{ConflictResolution, WriteOperationConfig, WriteOperationError};

const TAG: &str = "user.cmdr-test";

/// The drive, and a folder on the Mac's own disk.
pub(super) struct Rig {
    pub(super) drive: PathBuf,
    mac: TestDir,
}

impl Rig {
    /// A folder of its own on each side for the cell `name`: the Mac's, the drive's.
    pub(super) fn cell(&self, name: &str) -> (PathBuf, PathBuf) {
        let sides = (self.mac.join(name), self.drive.join(name));
        std::fs::create_dir(&sides.0).expect("mkdir");
        std::fs::create_dir(&sides.1).expect("mkdir");
        sides
    }
}

pub(super) fn on_a_drive(fs: CreateFs, label: &str, cells: impl FnOnce(&Rig)) {
    let session = DiskImageSession::acquire();
    let image = DiskImage::attach_legacy_fat_fixture(&session, fs, label).expect("attach");
    let rig = Rig {
        drive: image.volumes()[0].mount_point.clone(),
        mac: TestDir::new("fat-merge"),
    };
    assert!(cmdr_fs::apple_double::volume_keeps_sidecars(&rig.drive));
    assert!(!cmdr_fs::apple_double::volume_keeps_sidecars(&rig.mac));
    cells(&rig);
}

/// `rel` in `folder`, holding `text`, tagged with it too.
pub(super) fn tagged(folder: &Path, rel: &str, text: &str) {
    let at = folder.join(rel);
    std::fs::create_dir_all(at.parent().expect("a parent")).expect("mkdir");
    std::fs::write(&at, text).expect("write");
    xattr::set(&at, TAG, text.as_bytes()).expect("tag");
}

/// The file `rel` in `folder` as `text|tag`.
fn read(folder: &Path, rel: &str) -> String {
    let at = folder.join(rel);
    let text = std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{rel}: {e}"));
    let tag = xattr::get(&at, TAG).expect("reads the tag").unwrap_or_default();
    format!("{text}|{}", String::from_utf8_lossy(&tag))
}

/// Every name in `folder`, as the drive lists them.
pub(super) fn listed(folder: &Path) -> Vec<String> {
    cmdr_fs::dir_read::read_dir(folder)
        .expect("lists")
        .map(|entry| entry.expect("an entry").file_name().into_string().expect("UTF-8"))
        .collect()
}

/// The names in `folder` but for `._name` files, sorted.
pub(super) fn names(folder: &Path) -> Vec<String> {
    let mut names = listed(folder);
    names.retain(|name| !name.starts_with("._"));
    names.sort();
    names
}

/// Every `._name` in `folder` with no `name` beside it.
fn lone_sidecars(folder: &Path) -> Vec<String> {
    let all = listed(folder);
    let is_lone = |name: &&String| {
        name.strip_prefix("._")
            .is_some_and(|item| !all.iter().any(|n| n == item))
    };
    all.iter().filter(is_lone).cloned().collect()
}

fn moved(from: &Path, to: &Path, answer: ConflictResolution, what: &str) -> Arc<CollectorEventSink> {
    run_cross_fs_move(&TestOperations::new(), &[from.join("album")], to, answer, what)
        .unwrap_or_else(|e| panic!("{what}: {e:?}, left {:?}", listed(to)))
}

fn everything_arrives(rig: &Rig, answer: ConflictResolution) {
    let what = format!("arrives-{answer:?}");
    let (from, to) = rig.cell(&what);
    for name in ["a.txt", "b.txt", "sub/c.txt", "sub/deep/d.txt", "new/e.txt"] {
        tagged(&from, &format!("album/{name}"), name);
    }
    for name in BOTH_ORDERS {
        tagged(&from, &format!("album/many/{name}"), name);
    }
    tagged(&to, "album/many/theirs.txt", "theirs");
    // Nobody's tags, so a file like any other, of which the kernel knows nothing.
    std::fs::write(from.join("album/._lone"), "a file of its own").expect("write");
    xattr::set(from.join("album/new"), TAG, b"new folder").expect("tag");
    tagged(&to, "album/theirs.txt", "theirs");
    tagged(&to, "album/sub/theirs.txt", "theirs");
    xattr::set(to.join("album/sub"), TAG, b"their folder").expect("tag");

    let events = moved(&from, &to, answer, &what);

    let album = to.join("album");
    for name in ["a.txt", "b.txt", "sub/c.txt", "sub/deep/d.txt", "new/e.txt"] {
        assert_eq!(read(&album, name), format!("{name}|{name}"));
    }
    for name in BOTH_ORDERS {
        assert_eq!(read(&album, &format!("many/{name}")), format!("{name}|{name}"));
    }
    for name in ["theirs.txt", "sub/theirs.txt", "many/theirs.txt"] {
        assert_eq!(read(&album, name), "theirs|theirs");
    }
    assert_eq!(
        std::fs::read_to_string(album.join("._lone")).expect("it moved"),
        "a file of its own"
    );
    assert_eq!(
        xattr::get(album.join("sub"), TAG).expect("reads").as_deref(),
        Some(&b"their folder"[..])
    );
    assert_eq!(
        xattr::get(album.join("new"), TAG).expect("reads").as_deref(),
        Some(&b"new folder"[..])
    );
    assert_eq!(names(&to), ["album"], "no staging folder stays");
    assert_eq!(listed(&from), Vec::<String>::new(), "the originals went");
    let complete = events.complete.lock_ignore_poison();
    assert_eq!(
        (complete[0].files_processed, complete[0].files_skipped),
        (12, 0),
        "nothing met anything"
    );
}

fn a_clash_keeps_to_its_answer(rig: &Rig) {
    for (answer, theirs, aside) in [
        (ConflictResolution::Skip, "theirs|theirs", None),
        (ConflictResolution::Overwrite, "mine|mine", None),
        (ConflictResolution::Rename, "theirs|theirs", Some("mine|mine")),
    ] {
        let what = format!("clash-{answer:?}");
        let (from, to) = rig.cell(&what);
        tagged(&from, "album/x.txt", "mine");
        tagged(&from, "album/y.txt", "y");
        tagged(&to, "album/x.txt", "theirs");

        let events = moved(&from, &to, answer, &what);

        let album = to.join("album");
        assert_eq!(read(&album, "x.txt"), theirs, "{what}");
        assert_eq!(read(&album, "y.txt"), "y|y", "{what}");
        match aside {
            Some(aside) => assert_eq!(read(&album, "x (1).txt"), aside, "{what}"),
            None => assert_eq!(names(&album), ["x.txt", "y.txt"], "{what}"),
        }
        assert_eq!(lone_sidecars(&album), Vec::<String>::new(), "{what}");
        assert_eq!(names(&to), ["album"], "{what}: no staging folder stays");
        let skipped = usize::from(answer == ConflictResolution::Skip);
        assert_eq!(from.join("album/x.txt").exists(), skipped == 1, "{what}");
        let complete = events.complete.lock_ignore_poison();
        assert_eq!(complete[0].files_skipped, skipped, "{what}: a `._` file is no item");
    }
}

/// An untagged file replaces a tagged one, or is kept out by it: no tag of one ends up on the other.
fn tags_never_change_files(rig: &Rig) {
    for answer in [ConflictResolution::Skip, ConflictResolution::Overwrite] {
        let what = format!("untagged-{answer:?}");
        let (from, to) = rig.cell(&what);
        std::fs::create_dir(from.join("album")).expect("mkdir");
        std::fs::write(from.join("album/x.txt"), "mine").expect("write");
        tagged(&to, "album/x.txt", "theirs");

        moved(&from, &to, answer, &what);

        let now = if answer == ConflictResolution::Skip {
            "theirs|theirs"
        } else {
            "mine|"
        };
        assert_eq!(read(&to.join("album"), "x.txt"), now, "{what}");
    }
}

/// A folder where a file is, and a file where a folder is.
fn a_clash_across_types(rig: &Rig) {
    for answer in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ] {
        let what = format!("types-{answer:?}");
        let (from, to) = rig.cell(&what);
        tagged(&from, "album/box/in.txt", "mine");
        tagged(&from, "album/paper", "mine");
        tagged(&to, "album/box", "theirs");
        tagged(&to, "album/paper/in.txt", "theirs");

        moved(&from, &to, answer, &what);

        let album = to.join("album");
        // Crossing kinds takes the person's own answer, so a blanket Overwrite keeps both too.
        let has = |rel: &str| (album.join(rel).exists() || from.join("album").join(rel).exists()).then_some(());
        has("box/in.txt").or(has("box (1)/in.txt")).expect("mine is somewhere");
        if answer != ConflictResolution::Overwrite {
            assert_eq!(read(&album, "box"), "theirs|theirs", "{what}");
            assert_eq!(read(&album, "paper/in.txt"), "theirs|theirs", "{what}");
        }
        if answer == ConflictResolution::Rename {
            assert_eq!(read(&album, "box (1)/in.txt"), "mine|mine", "{what}");
            assert_eq!(read(&album, "paper (1)"), "mine|mine", "{what}");
        }
        assert_eq!(names(&to), ["album"], "{what}: no staging folder stays");
        assert_eq!(lone_sidecars(&album), Vec::<String>::new(), "{what}");
    }
}

/// The Mac's folder holds a `._x` file beside `x`, as a folder that came off such a drive does.
/// Where `x` stays, its original `._x` does too.
fn a_picked_folder_with_sidecar_files_of_its_own(rig: &Rig) {
    for answer in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ] {
        let what = format!("own-{answer:?}");
        let (from, to) = rig.cell(&what);
        for (rel, text) in [
            ("x", "mine"),
            ("y", "y"),
            ("._x", "raw x"),
            ("._y", "raw y"),
            ("._sub", "raw sub"),
        ] {
            tagged(&from, &format!("album/{rel}"), text);
        }
        tagged(&from, "album/sub/in", "in");
        tagged(&to, "album/x", "theirs");
        tagged(&to, "album/sub/theirs", "theirs");

        moved(&from, &to, answer, &what);

        let album = to.join("album");
        for rel in ["x", "y", "sub/in"] {
            assert!(
                album.join(rel).exists() || from.join("album").join(rel).exists(),
                "{what}: {rel}"
            );
        }
        assert_eq!(read(&album, "sub/theirs"), "theirs|theirs", "{what}");
        assert_eq!(names(&to), ["album"], "{what}: no staging folder stays");
        if answer != ConflictResolution::Overwrite {
            assert_eq!(read(&album, "x"), "theirs|theirs", "{what}");
        }
        if answer == ConflictResolution::Skip {
            assert_eq!(read(&from.join("album"), "x"), "mine|mine", "{what}");
            assert_eq!(
                read(&from.join("album"), "._x"),
                "raw x|raw x",
                "{what}: its original never landed"
            );
        }
        // `y` took its own tags along, over the staged copy of this one.
        assert_eq!(read(&album, "y"), "y|y", "{what}");
        assert_eq!(read(&from.join("album"), "._y"), "raw y|raw y", "{what}");
    }
}

/// Two folders of one name from two places: the second is staged apart.
fn two_folders_of_one_name(rig: &Rig) {
    let (from, to) = rig.cell("apart");
    tagged(&from, "one/album/a.txt", "a");
    tagged(&from, "two/album/b.txt", "b");
    tagged(&to, "album/theirs.txt", "theirs");
    let picked = [from.join("one/album"), from.join("two/album")];

    run_cross_fs_move(&TestOperations::new(), &picked, &to, ConflictResolution::Skip, "apart").expect("moves");

    assert_eq!(read(&to, "album/a.txt"), "a|a");
    assert_eq!(read(&to, "album/b.txt"), "b|b");
    assert_eq!(read(&to, "album/theirs.txt"), "theirs|theirs");
    assert_eq!(names(&to), ["album"], "no staging folder stays");
}

/// A merge that stops halfway, cancelled or because a staged item went missing: every original
/// stays whole, what was there stays, and the staged copies go.
fn a_merge_that_stops_halfway(rig: &Rig) {
    for cancel in [true, false] {
        let what = format!("stops-{cancel}");
        let (from, to) = rig.cell(&what);
        for at in 0..6 {
            tagged(&from, &format!("album/{at}.txt"), "mine");
        }
        tagged(&to, "album/theirs.txt", "theirs");
        let hook = OnAnnounce::new();
        let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
        let state = make_state(&engine, 0);
        let (album, intent) = (to.join("album"), Arc::clone(&state));
        let staged = to.join(format!(".cmdr-staging-{what}/album"));
        hook.set(move |path| {
            if path.parent() != Some(&album) {
                return;
            }
            match cancel {
                true => intent.intent().set_for_test(OperationIntent::Stopped),
                // Every one but the one at hand.
                false => listed(&staged)
                    .iter()
                    .filter(|name| !name.starts_with("._") && Some(name.as_ref()) != path.file_name())
                    .for_each(|name| std::fs::remove_file(staged.join(name)).expect("removes")),
            }
        });

        let result = run_cross_fs_move_on(&state, &[from.join("album")], &to, ConflictResolution::Skip, &what);

        match (cancel, result.map(drop)) {
            (true, Err(WriteOperationError::Cancelled { .. })) => {}
            (false, Err(WriteOperationError::SourceNotFound { .. })) => {}
            (_, other) => panic!("{what}: {other:?}"),
        }
        for at in 0..6 {
            assert_eq!(read(&from, &format!("album/{at}.txt")), "mine|mine", "{what}");
        }
        assert_eq!(read(&to, "album/theirs.txt"), "theirs|theirs", "{what}");
        assert_eq!(names(&to.join("album")).len(), 2, "{what}: one landed");
        assert_eq!(lone_sidecars(&to.join("album")), Vec::<String>::new(), "{what}");
        wait_until(Duration::from_secs(10), "the staged copies to go", || {
            names(&to) == ["album"]
        });
    }
}

/// The items of [`seed_both_orders`], short names and ones too long for a slot another file freed.
pub(super) const BOTH_ORDERS: [&str; 6] = [
    "a",
    "b",
    "c",
    "a name too long for the slot a temp file left free, so it lists before its tags do 1",
    "a name too long for the slot a temp file left free, so it lists before its tags do 2",
    "a name too long for the slot a temp file left free, so it lists before its tags do 3",
];

/// Whether `folder` lists some `._name` before its `name`, and some after.
fn lists_both_orders(folder: &Path) -> (bool, bool) {
    let all = listed(folder);
    let at = |wanted: &str| all.iter().position(|name| name == wanted);
    let firsts = all
        .iter()
        .filter_map(|name| Some(at(&format!("._{name}"))? < at(name)?));
    firsts.fold((false, false), |(first, after), is_first| {
        (first || is_first, after || !is_first)
    })
}

/// [`BOTH_ORDERS`] in `folder`, each written beside its name and renamed onto it, as a copy does.
pub(super) fn seed_both_orders(folder: &Path) {
    for (at, name) in BOTH_ORDERS.iter().enumerate() {
        let temp = format!(".a-temp-file-with-a-name-of-some-length-{at}");
        tagged(folder, &temp, name);
        std::fs::rename(folder.join(&temp), folder.join(name)).expect("renames");
        assert_eq!(read(folder, name), format!("{name}|{name}"));
    }
    assert_eq!(lists_both_orders(folder), (true, true), "{:?}", listed(folder));
}

/// The merge within the drive, by renames of the originals themselves.
fn within_the_drive(rig: &Rig) {
    for answer in [
        ConflictResolution::Skip,
        ConflictResolution::Overwrite,
        ConflictResolution::Rename,
    ] {
        let what = format!("within-{answer:?}");
        let (_, cell) = rig.cell(&what);
        let (from, to) = (cell.join("from"), cell.join("to"));
        seed_both_orders(&from.join("album"));
        tagged(&from, "album/sub/in", "in");
        tagged(&from, "album/x", "mine");
        std::fs::write(from.join("album/._lone"), "a file of its own").expect("write");
        tagged(&to, "album/x", "theirs");
        tagged(&to, "album/sub/theirs", "theirs");

        run_same_fs_move(&TestOperations::new(), &[from.join("album")], &to, answer, &what)
            .unwrap_or_else(|e| panic!("{what}: {e:?}"));

        let album = to.join("album");
        for name in BOTH_ORDERS {
            assert_eq!(read(&album, name), format!("{name}|{name}"), "{what}");
        }
        for (rel, text) in [("sub/in", "in"), ("sub/theirs", "theirs")] {
            assert_eq!(read(&album, rel), format!("{text}|{text}"), "{what}");
        }
        assert_eq!(
            std::fs::read_to_string(album.join("._lone")).expect("it moved"),
            "a file of its own"
        );
        let x = if answer == ConflictResolution::Overwrite {
            "mine|mine"
        } else {
            "theirs|theirs"
        };
        assert_eq!(read(&album, "x"), x, "{what}");
        match answer {
            ConflictResolution::Skip => {
                assert_eq!(names(&from.join("album")), ["x"], "{what}");
                assert_eq!(read(&from, "album/x"), "mine|mine", "{what}");
            }
            _ => assert_eq!(listed(&from), Vec::<String>::new(), "{what}"),
        }
        if answer == ConflictResolution::Rename {
            assert_eq!(read(&album, "x (1)"), "mine|mine", "{what}");
        }
    }
}

/// Cancel with rollback halfway: each item is home with its tags, and nothing of them stays.
fn a_rollback_within_the_drive(rig: &Rig) {
    let (_, cell) = rig.cell("rollback");
    let (from, to) = (cell.join("from"), cell.join("to"));
    seed_both_orders(&from.join("album"));
    tagged(&to, "album/theirs", "theirs");
    let hook = OnAnnounce::new();
    let engine = TestOperations::with(|b| b.own_writes(hook.clone()));
    let state = make_state(&engine, 0);
    let (album, intent) = (to.join("album"), Arc::clone(&state));
    hook.set(move |path| {
        // Some are across by then.
        if path.parent() == Some(&album) && names(&album).len() == 4 {
            intent.intent().set_for_test(OperationIntent::RollingBack);
        }
    });

    let result = super::move_files_with_progress_inner(
        &CollectorEventSink::new(),
        &OperationId::from_wire("rollback"),
        &state,
        &[from.join("album")],
        &to,
        &WriteOperationConfig::default(),
    );

    assert!(
        matches!(result, Err(WriteOperationError::Cancelled { .. })),
        "{result:?}"
    );
    for name in BOTH_ORDERS {
        assert_eq!(read(&from, &format!("album/{name}")), format!("{name}|{name}"));
    }
    assert_eq!(names(&to.join("album")), ["theirs"]);
    assert_eq!(read(&to, "album/theirs"), "theirs|theirs");
    assert_eq!(lone_sidecars(&to.join("album")), Vec::<String>::new());
}

/// What the engine goes by: renaming takes the tags, in any order but the sidecar's own first.
fn what_the_kernel_does(rig: &Rig) {
    let (_, cell) = rig.cell("kernel");
    let (from, to) = (cell.join("from"), cell.join("to"));
    std::fs::create_dir(&to).expect("mkdir");
    tagged(&from, "x", "x");
    tagged(&from, "y", "y");
    std::fs::rename(from.join("x"), to.join("x")).expect("renames");
    assert_eq!(read(&to, "x"), "x|x");
    assert!(!from.join("._x").exists());
    std::fs::rename(from.join("._y"), to.join("._y")).expect("renames");
    std::fs::rename(from.join("y"), to.join("y")).expect("renames");
    assert_eq!(read(&to, "y"), "y|", "a `._y` moved ahead of `y` is lost");

    // ❌ Never the bare `rmdir` here, which would sweep the `._alone`: a FAT32 run
    // hung in the kernel there (`crates/cmdr-fs/DETAILS.md` § "`testing::disk_images`").
    std::fs::write(from.join("._alone"), "the only copy").expect("write");
    assert!(cmdr_fs::dir_read::remove_empty_dir(&from).is_err());
    assert!(from.join("._alone").exists(), "ours looks first");
}

fn from_the_mac(rig: &Rig) {
    what_the_kernel_does(rig);
    everything_arrives(rig, ConflictResolution::Overwrite);
    everything_arrives(rig, ConflictResolution::Skip);
    a_clash_keeps_to_its_answer(rig);
    tags_never_change_files(rig);
    a_clash_across_types(rig);
    a_picked_folder_with_sidecar_files_of_its_own(rig);
    two_folders_of_one_name(rig);
    a_merge_that_stops_halfway(rig);
}

fn on_the_drive_itself(rig: &Rig) {
    within_the_drive(rig);
    a_rollback_within_the_drive(rig);
}

#[test]
#[ignore = "hand-run: attaches a real FAT32 image, whose FSKit unmount no lane may drive"]
fn a_merge_onto_fat32_brings_everything_with_its_tags() {
    on_a_drive(CreateFs::LegacyFat32, "CMDRMRGF", from_the_mac);
}

#[test]
#[ignore = "hand-run: attaches a real exFAT image, whose FSKit unmount no lane may drive"]
fn a_merge_onto_exfat_brings_everything_with_its_tags() {
    on_a_drive(CreateFs::LegacyExFat, "CMDRMRGX", from_the_mac);
}

#[test]
#[ignore = "hand-run: attaches a real FAT32 image, whose FSKit unmount no lane may drive"]
fn a_merge_within_fat32_brings_everything_with_its_tags() {
    on_a_drive(CreateFs::LegacyFat32, "CMDRINF", on_the_drive_itself);
}

#[test]
#[ignore = "hand-run: attaches a real exFAT image, whose FSKit unmount no lane may drive"]
fn a_merge_within_exfat_brings_everything_with_its_tags() {
    on_a_drive(CreateFs::LegacyExFat, "CMDRINX", on_the_drive_itself);
}
