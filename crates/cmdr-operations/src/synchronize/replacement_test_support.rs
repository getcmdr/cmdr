//! The two type replacements a mirror makes (a folder for a file, a file for a folder), on the
//! local disk, a server, and an object store, for the cells that end a run partway.

use std::sync::Arc;

use cmdr_fs::volume::{Volume, VolumeError};

use super::staged_volume_test_support::StagedVolume;
use super::test_support::{Rig, in_memory, in_replacement};
use super::{SyncDeleteHow, SyncSide, SyncStep};
use crate::target_binding::TargetExpectation;
use crate::testing::TestOperationLog;
use crate::transfer::outage_volume_test_support::{ForwardingOutageVolume, OutageVolume};
use crate::types::{KeptAsideReason, RecoveredOriginal};

use SyncSide::{Left, Right};

/// Where the replaced entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum World {
    /// A folder on this machine's own disk.
    Local,
    /// A share that holds a session and renames in one call.
    Server,
    /// A store that renames one file by copying it, and no folder at all, as S3.
    ObjectStore,
}

/// Which kind replaces which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shape {
    FolderForAFile,
    FileForAFolder,
}

pub(super) const WORLDS: [World; 3] = [World::Local, World::Server, World::ObjectStore];

/// The name both sides hold.
pub(super) const PLACE: &str = "photos";

/// One replacement, set up and reviewed, not started.
pub(super) struct Swap {
    pub(super) rig: Rig,
    pub(super) shape: Shape,
    /// The side the new entry is on.
    pub(super) from: SyncSide,
    /// The side the old one is on.
    pub(super) to: SyncSide,
    pub(super) steps: Vec<SyncStep>,
    /// The old entry's side as a server, when it is one.
    pub(super) server: Option<Arc<ForwardingOutageVolume>>,
}

impl Swap {
    pub(super) async fn new(world: World, shape: Shape) -> Self {
        let log = Arc::new(TestOperationLog::opened("synchronize"));
        Self::with_log(world, shape, log).await
    }

    /// [`Self::new`], journaling into `log` (`Rig::with_log`), but for the local disk's own.
    pub(super) async fn with_log(world: World, shape: Shape, log: Arc<TestOperationLog>) -> Self {
        let mut server = None;
        let (mut rig, from, to) = match world {
            World::Local => (Rig::local_mem().await, Right, Left),
            World::Server | World::ObjectStore => {
                let rig = Rig::with_log(in_memory("Left"), in_memory("Right"), log).await;
                (rig, Left, Right)
            }
        };
        if world != World::Local {
            // Its own lane, so no other cell's outage is this one's.
            let lane = format!("swap-{}", uuid::Uuid::new_v4());
            let side = match world {
                World::ObjectStore => in_memory("Right").with_object_store_renames().with_copy_within(),
                _ => in_memory("Right"),
            };
            let share = OutageVolume::forwarding(Arc::new(side), &lane);
            rig.engine
                .volumes()
                .register("right", Arc::clone(&share) as Arc<dyn Volume>);
            rig.right = Arc::clone(&share) as Arc<dyn Volume>;
            rig.mkdir(Right, "").await;
            server = Some(share);
        }
        let mut deletes: Vec<&str> = vec![PLACE];
        let copies: &[&str] = match shape {
            Shape::FolderForAFile => {
                rig.file(from, "photos/a.jpg", b"new a").await;
                rig.file(from, "photos/deep/b.jpg", b"new b").await;
                rig.file(to, PLACE, b"the old file").await;
                &["photos/a.jpg", "photos/deep/b.jpg"]
            }
            Shape::FileForAFolder => {
                rig.file(from, PLACE, b"the new file").await;
                rig.file(to, "photos/one.jpg", b"old one").await;
                rig.file(to, "photos/deep/two.jpg", b"old two").await;
                deletes.extend(["photos/deep", "photos/deep/two.jpg", "photos/one.jpg"]);
                &[PLACE]
            }
        };
        let mut steps = Vec::new();
        for rel in deletes {
            steps.push(in_replacement(
                rig.delete(to, rel, SyncDeleteHow::Permanent).await,
                PLACE,
            ));
        }
        for rel in copies {
            steps.push(copy_into(&rig, from, rel).await);
        }
        Self {
            rig,
            shape,
            from,
            to,
            steps,
            server,
        }
    }

    /// The open that reads the replacement's last file for its copy. The run opens the first
    /// file twice before that, to see whether it can be read: at its start, and when the
    /// replacement's turn comes.
    pub(super) fn last_file(&self) -> (&'static str, usize) {
        match self.shape {
            Shape::FolderForAFile => ("photos/deep/b.jpg", 1),
            Shape::FileForAFolder => (PLACE, 3),
        }
    }

    /// Which write lands the replacement's last file.
    pub(super) fn last_write(&self) -> usize {
        match self.shape {
            Shape::FolderForAFile => 2,
            Shape::FileForAFolder => 1,
        }
    }

    /// Puts a double over `side`, armed by `arm`.
    pub(super) fn stage(
        &mut self,
        side: SyncSide,
        arm: impl FnOnce(StagedVolume, &Self) -> StagedVolume,
    ) -> Arc<StagedVolume> {
        let staged = Arc::new(arm(StagedVolume::over(Arc::clone(self.rig.volume(side))), self));
        let (id, slot) = match side {
            Left => (self.rig.left_id, &mut self.rig.left),
            Right => (self.rig.right_id, &mut self.rig.right),
        };
        *slot = Arc::clone(&staged) as Arc<dyn Volume>;
        self.rig.engine.volumes().register(id, Arc::clone(slot));
        staged
    }

    /// Holds the run at the open of the replacement's last file.
    pub(super) fn hold_the_last_file(&mut self) -> Arc<StagedVolume> {
        self.stage(self.from, |staged, swap| {
            let (rel, nth) = swap.last_file();
            staged.holding_open(swap.rig.path(swap.from, rel), nth)
        })
    }

    /// The old entry is under its name, whole.
    pub(super) async fn assert_old_is_there(&self, what: &str) {
        match self.shape {
            Shape::FolderForAFile => self.assert_reads(PLACE, b"the old file", what).await,
            Shape::FileForAFolder => {
                self.assert_reads("photos/one.jpg", b"old one", what).await;
                self.assert_reads("photos/deep/two.jpg", b"old two", what).await;
            }
        }
    }

    /// The replacement is under the name, whole.
    pub(super) async fn assert_new_is_there(&self, what: &str) {
        match self.shape {
            Shape::FolderForAFile => {
                self.assert_reads("photos/a.jpg", b"new a", what).await;
                self.assert_reads("photos/deep/b.jpg", b"new b", what).await;
            }
            Shape::FileForAFolder => self.assert_reads(PLACE, b"the new file", what).await,
        }
    }

    pub(super) async fn assert_reads(&self, rel: &str, bytes: &[u8], what: &str) {
        let read = self.rig.read(self.to, rel).await;
        assert_eq!(
            read.as_deref().map(String::from_utf8_lossy),
            Some(String::from_utf8_lossy(bytes)),
            "{what}: {rel}, beside {:?}",
            self.names().await
        );
    }

    /// Every name in the old entry's folder, sorted.
    pub(super) async fn names(&self) -> Vec<String> {
        let root = self.rig.path(self.to, "");
        let listed = self.rig.volume(self.to).list_directory(&root, None).await;
        let mut names: Vec<String> = listed
            .expect("listed")
            .iter()
            .map(|e| e.name.shown().into_owned())
            .collect();
        names.sort();
        names
    }

    /// Where the run's copies of an unfinished folder are, when there are any: a folder that
    /// landed in part is kept beside the old entry, and a file lands whole or not at all.
    pub(super) fn names_after_an_unfinished_run(&self) -> Vec<String> {
        match self.shape {
            Shape::FolderForAFile => vec![PLACE.into(), format!("{PLACE} (unfinished)")],
            Shape::FileForAFolder => vec![PLACE.into()],
        }
    }

    /// What a run that brought the old entry back says it kept: the part of a folder that landed.
    pub(super) fn unfinished(&self) -> Vec<RecoveredOriginal> {
        self.kept("photos (unfinished)", KeptAsideReason::ReplacementUnfinished)
            .into_iter()
            .filter(|_| self.shape == Shape::FolderForAFile)
            .collect()
    }

    /// The one entry a run kept, at `rel`.
    pub(super) fn kept(&self, rel: &str, reason: KeptAsideReason) -> Vec<RecoveredOriginal> {
        let (place, at) = (self.rig.path(self.to, PLACE), self.rig.path(self.to, rel));
        vec![RecoveredOriginal::at(&place, &at, reason)]
    }

    /// The old entry is back under its name, and nothing else is there but what landed.
    pub(super) async fn assert_put_back(&self, what: &str) {
        self.assert_old_is_there(what).await;
        assert_eq!(self.names().await, self.names_after_an_unfinished_run(), "{what}");
        if self.shape == Shape::FolderForAFile {
            self.assert_reads("photos (unfinished)/a.jpg", b"new a", what).await;
        }
    }
}

/// `rel` copied from `from` into the place the replacement clears.
pub(super) async fn copy_into(rig: &Rig, from: SyncSide, rel: &str) -> SyncStep {
    SyncStep::Copy {
        from,
        rel_path: rel.into(),
        landing_rel_path: None,
        overwrite: false,
        source: rig.fingerprint(from, rel).await,
        target: TargetExpectation::Absent,
        size_hint: Some(size_of(rig, from, rel).await),
        replacement: Some(PLACE.into()),
    }
}

async fn size_of(rig: &Rig, side: SyncSide, rel: &str) -> u64 {
    let path = rig.path(side, rel);
    let entry = rig.volume(side).get_metadata(&path).await.expect("a fixture");
    entry.size.unwrap_or(0)
}

/// What a file nobody may read answers.
pub(super) fn unreadable(path: &cmdr_fs::app_path::AppPath) -> VolumeError {
    VolumeError::PermissionDenied {
        path: path.wire().into_owned(),
        raw_os_error: None,
    }
}

/// What a drive with no room left answers.
pub(super) fn full() -> VolumeError {
    VolumeError::StorageFull {
        message: "No space left on device".into(),
    }
}
