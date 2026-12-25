//! A link to a folder in the way of a landing, or left by one that stopped: it goes as the link, and
//! nothing stays set aside. A broken one looks like no folder, and Windows still removes it only as
//! one.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::testing::{TestDir, skip_without_symlinks, symlink};

use super::super::ledger::CopyTransaction;
use super::super::testing::TestOperations;
use super::*;

/// `folder/` with a file in it, and `thing`, a link: to `folder`, or to a folder that's gone.
struct Rig {
    dir: TestDir,
    state: Arc<WriteOperationState>,
    broken: bool,
}

impl Rig {
    fn new(name: &str, broken: bool) -> Self {
        let rig = Self {
            dir: TestDir::new(&format!("overwrite-folder-link-{name}-{broken}")),
            state: Arc::new(TestOperations::new().new_operation_state(Duration::ZERO)),
            broken,
        };
        fs::create_dir(rig.dir.join("folder")).expect("mkdir");
        fs::write(rig.dir.join("folder").join("keep.txt"), b"keep").expect("write");
        rig.link(&rig.thing());
        rig
    }

    fn thing(&self) -> PathBuf {
        self.dir.join("thing")
    }

    fn link(&self, at: &Path) {
        let to = self.dir.join(if self.broken { "gone" } else { "folder" });
        if self.broken {
            fs::create_dir(&to).expect("mkdir");
        }
        symlink(&to, at).expect("symlink");
        if self.broken {
            fs::remove_dir(&to).expect("the target goes");
        }
    }

    /// The folder kept its file, and beside it there's `thing` alone.
    fn assert_nothing_left(&self, what: &str) {
        let what = format!("{what}, broken: {}", self.broken);
        let kept = fs::read(self.dir.join("folder").join("keep.txt")).expect("the link's target keeps its file");
        assert_eq!(kept, b"keep", "{what}");
        let mut names: Vec<_> = cmdr_fs::dir_read::read_dir(&*self.dir)
            .expect("list")
            .map(|entry| entry.expect("readable").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["folder", "thing"], "{what}: nothing set aside stays behind");
    }
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

#[test]
fn a_file_over_a_folder_link_leaves_nothing_set_aside() {
    if skip_without_symlinks() {
        return;
    }
    for broken in [false, true] {
        let rig = Rig::new("file", broken);
        let written = |temp: &Path| {
            fs::write(temp, b"new").expect("write");
            Ok(Staged::bytes(3))
        };
        let dest = rig.thing();
        stage_and_land_file(&rig.state, Announced::assumed(&dest), true, PostLanding::Apply, written).expect("lands");
        assert_eq!(fs::read(&dest).expect("read"), b"new");
        rig.assert_nothing_left("a file over a link");
    }
}

#[test]
fn a_folder_over_a_folder_link_leaves_nothing_set_aside() {
    if skip_without_symlinks() {
        return;
    }
    for broken in [false, true] {
        let rig = Rig::new("folder", broken);
        safe_overwrite_dir(&rig.state, &rig.thing(), |target| {
            fs::create_dir(target).expect("mkdir");
            Ok(())
        })
        .expect("lands");
        assert!(rig.thing().is_dir() && !is_link(&rig.thing()));
        rig.assert_nothing_left("a folder over a link");

        let rig = Rig::new("displaced", broken);
        let mut transaction = CopyTransaction::new();
        transaction.record_displaced(displace_with_directory(&rig.state, &rig.thing()).expect("displace"));
        transaction.commit();
        assert!(rig.thing().is_dir() && !is_link(&rig.thing()));
        rig.assert_nothing_left("a folder that filled leaf by leaf");
    }
}

/// The landing put a link down and then stopped: the link goes, and the original has its name back.
#[test]
fn a_link_a_stopped_landing_left_makes_way_for_the_original() {
    if skip_without_symlinks() {
        return;
    }
    for broken in [false, true] {
        let rig = Rig::new("stopped", broken);
        cmdr_fs::disk::rename(rig.thing(), rig.dir.join("spare")).expect("the link is the incoming one here");
        fs::write(rig.thing(), b"original").expect("write");
        safe_overwrite_dir(&rig.state, &rig.thing(), |target| {
            fs::rename(rig.dir.join("spare"), target).expect("the link lands");
            Err(WriteOperationError::Cancelled {
                message: "stopped".into(),
            })
        })
        .expect_err("it stopped");
        assert_eq!(
            fs::read(rig.thing()).expect("it's back"),
            b"original",
            "broken: {broken}"
        );
        rig.assert_nothing_left("a stopped landing");
    }
}
