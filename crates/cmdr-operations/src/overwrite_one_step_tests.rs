//! An Overwrite's one-step replace: the old file is whole at its name until one
//! rename makes it the new one, whatever goes wrong before, and a drive or a file
//! that can't be replaced so goes through the aside.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink, test_volume_id};

use super::super::in_flight_temps::Ledger;
use super::super::testing::TestOperations;
use super::*;

struct Rig {
    dir: TestDir,
    ledger: Ledger,
    state: Arc<WriteOperationState>,
    /// How many one-step replaces were tried.
    tried: Arc<AtomicUsize>,
}

impl Rig {
    /// A folder holding `notes.txt` with "old" in it.
    fn new(tag: &str) -> Self {
        let ledger = Ledger::for_test();
        let state = TestOperations::new()
            .new_operation_state(Duration::from_millis(50))
            .with_journal_volumes(test_volume_id("one-step-source"), test_volume_id("one-step-dest"))
            .with_in_flight_ledger(ledger.clone());
        let rig = Self {
            dir: TestDir::new(&format!("one-step-{tag}")),
            ledger,
            state: Arc::new(state),
            tried: Arc::default(),
        };
        std::fs::write(rig.dest(), "old").expect("write");
        rig.on_replace(|_, _| None);
        rig
    }

    fn dest(&self) -> PathBuf {
        self.dir.join("notes.txt")
    }

    /// Whether the temp folder's disk is one whose replace is trusted. A container's isn't.
    fn has_one_step(&self) -> bool {
        crate::local_disk::replaces_in_one_step(&self.dir)
    }

    fn on_replace(&self, mut hook: impl FnMut(&Path, &Path) -> Option<io::Error> + Send + 'static) {
        let tried = Arc::clone(&self.tried);
        self.state.scope().replace_hook().set(move |temp, dest| {
            tried.fetch_add(1, Ordering::SeqCst);
            hook(temp, dest)
        });
    }

    fn overwrite(&self, dest: &Path) -> Result<(), WriteOperationError> {
        stage_and_land_file(
            &self.state,
            Announced::assumed(dest),
            true,
            PostLanding::Apply,
            |temp| {
                std::fs::write(temp, "brand new").expect("write");
                Ok(Staged::bytes(9))
            },
        )
        .map(|_| ())
    }

    fn names(&self) -> Vec<String> {
        names_in(&self.dir)
    }

    /// `notes.txt` holds `text`, nothing of Cmdr's is beside it, and nothing is on record.
    fn assert_only(&self, text: &str) {
        assert_eq!(std::fs::read_to_string(self.dest()).expect("it's there"), text);
        assert_eq!(self.names(), ["notes.txt"]);
        assert_eq!(self.ledger.live_paths(), Vec::<PathBuf>::new());
    }
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = cmdr_fs::dir_read::read_dir(dir)
        .expect("list")
        .map(|entry| entry.expect("readable").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// A crash right before the rename leaves the old file whole at its name and the new one whole
/// at a recorded temp; right after it, the new file and nothing else. No aside in between.
#[test]
fn an_overwrite_replaces_the_file_in_one_step() {
    let rig = Rig::new("plain");
    if !rig.has_one_step() {
        return;
    }
    let ledger = rig.ledger.clone();
    rig.on_replace(move |temp, dest| {
        assert_eq!(std::fs::read_to_string(dest).expect("the old file"), "old");
        assert_eq!(std::fs::read_to_string(temp).expect("the new one"), "brand new");
        assert_eq!(names_in(dest.parent().expect("a folder")).len(), 2, "no third name");
        assert_eq!(ledger.live_paths(), [temp.to_path_buf()], "a sweep finds the temp");
        None
    });
    let park = rig.state.scope().aside_park().park_next_overwrite();

    rig.overwrite(&rig.dest()).expect("lands");

    assert_eq!(rig.tried.load(Ordering::SeqCst), 1);
    assert!(park.is_untouched(), "nothing was set aside");
    drop(park);
    rig.assert_only("brand new");
}

/// Refusals the two steps may still get past: another program's open file on Windows, a drive
/// that has no such rename.
#[test]
fn a_refused_replace_goes_through_the_aside() {
    use cmdr_fs::os_error::OsErrorClass;
    for class in [
        OsErrorClass::AccessDenied,
        OsErrorClass::NotPermitted,
        OsErrorClass::Busy,
        OsErrorClass::Unsupported,
        OsErrorClass::AlreadyExists,
    ] {
        let rig = Rig::new("refused");
        let Some(code) = class.host_code() else { continue };
        rig.on_replace(move |_, _| Some(io::Error::from_raw_os_error(code)));
        rig.overwrite(&rig.dest())
            .unwrap_or_else(|e| panic!("{class:?}: the two steps land it: {e:?}"));
        assert_eq!(rig.tried.load(Ordering::SeqCst) > 0, rig.has_one_step(), "{class:?}");
        rig.assert_only("brand new");
    }
}

/// A full disk or a drive that stopped answering: nothing else is tried, so the old file never
/// leaves its name.
#[test]
fn a_replace_the_disk_fails_leaves_the_old_file_at_its_name() {
    use cmdr_fs::os_error::OsErrorClass;
    for class in [OsErrorClass::NoSpace, OsErrorClass::Io] {
        let rig = Rig::new("disk");
        if !rig.has_one_step() {
            return;
        }
        let code = class.host_code().expect("every desktop OS has one");
        rig.on_replace(move |_, _| Some(io::Error::from_raw_os_error(code)));
        let park = rig.state.scope().aside_park().park_next_overwrite();
        rig.overwrite(&rig.dest()).expect_err("the disk refused");
        assert!(park.is_untouched(), "{class:?}: nothing was set aside");
        drop(park);
        rig.assert_only("old");
    }
}

/// A cancel, or any other stop of the write, comes before the rename.
#[test]
fn a_write_that_stops_never_reaches_the_replace() {
    let rig = Rig::new("stopped");
    let stopped = stage_and_land_file(
        &rig.state,
        Announced::assumed(&rig.dest()),
        true,
        PostLanding::Apply,
        |temp| {
            std::fs::write(temp, "bra").expect("write");
            Err(WriteOperationError::Cancelled { message: "".into() })
        },
    );
    assert!(matches!(stopped, Err(WriteOperationError::Cancelled { .. })));
    assert_eq!(rig.tried.load(Ordering::SeqCst), 0);
    rig.assert_only("old");
}

/// The temp vanished and the rename said no: nothing is left to land, so the old file stays put.
#[test]
fn a_replace_whose_temp_is_gone_sets_nothing_aside() {
    let rig = Rig::new("temp-gone");
    if !rig.has_one_step() {
        return;
    }
    rig.on_replace(|temp, _| {
        let _ = std::fs::remove_file(temp);
        Some(io::ErrorKind::PermissionDenied.into())
    });
    let park = rig.state.scope().aside_park().park_next_overwrite();
    rig.overwrite(&rig.dest()).expect_err("nothing to land");
    assert!(park.is_untouched());
    drop(park);
    rig.assert_only("old");
}

/// A folder in the way can't be replaced by a rename, so it's never tried.
#[test]
fn a_folder_in_the_way_goes_aside() {
    let rig = Rig::new("folder");
    std::fs::remove_file(rig.dest()).expect("remove");
    std::fs::create_dir(rig.dest()).expect("mkdir");
    std::fs::write(rig.dest().join("inside.txt"), "inside").expect("write");
    rig.overwrite(&rig.dest()).expect("lands");
    assert_eq!(rig.tried.load(Ordering::SeqCst), 0);
    rig.assert_only("brand new");
}

/// The other name of a hard-linked file keeps the old text.
#[test]
fn another_hard_link_keeps_the_old_file() {
    let rig = Rig::new("hard-link");
    let other = rig.dir.join("other.txt");
    std::fs::hard_link(rig.dest(), &other).expect("link");
    rig.overwrite(&rig.dest()).expect("lands");
    assert_eq!(std::fs::read_to_string(&other).expect("read"), "old");
    std::fs::remove_file(&other).expect("remove");
    rig.assert_only("brand new");
}

/// The link goes and what it leads to stays, a broken one too.
#[test]
fn a_link_is_replaced_and_its_target_stays() {
    if skip_without_symlinks() {
        return;
    }
    let rig = Rig::new("link");
    let target = rig.dir.join("target.txt");
    for broken in [false, true] {
        std::fs::write(&target, "target").expect("write");
        std::fs::remove_file(rig.dest()).expect("remove");
        symlink(&target, rig.dest()).expect("symlink");
        if broken {
            std::fs::remove_file(&target).expect("remove");
        }
        rig.overwrite(&rig.dest()).expect("lands");
        assert!(!std::fs::symlink_metadata(rig.dest()).expect("there").is_symlink());
        if !broken {
            assert_eq!(std::fs::read_to_string(&target).expect("read"), "target");
            std::fs::remove_file(&target).expect("remove");
        }
        rig.assert_only("brand new");
    }
}

/// A disk that ignores case takes the new file's capitals, which a replacing rename on APFS
/// drops for the old file's.
#[test]
fn the_new_files_capitals_win() {
    let rig = Rig::new("capitals");
    let shouted = rig.dir.join("Notes.txt");
    if !shouted.exists() {
        return; // A disk that tells them apart.
    }
    rig.overwrite(&shouted).expect("lands");
    assert_eq!(rig.names(), ["Notes.txt"]);
    assert_eq!(std::fs::read_to_string(&shouted).expect("read"), "brand new");
}
