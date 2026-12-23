//! A pane inside an archive hears how many files the archive holds that no pane can show (#2240):
//! on every folder of it, and again when the archive changes under the open pane.

use std::sync::Arc;

use cmdr_archive::test_fixtures::{FixtureFile, build_zip, stored};
use cmdr_archive::{ArchiveFormat, ArchiveVolume};
use cmdr_fs::app_path::{AppPathBuf, RelativeAppPath};
use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::{AppTestDir, unique_test_id};
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, RoutedKind, Volume};

use super::testing::{TestEngine, TestListingGuard, read_to_end, request};

struct Rig {
    dir: AppTestDir,
    zip: AppPathBuf,
    engine: TestEngine,
}

impl Rig {
    fn new(files: &[FixtureFile]) -> Self {
        let dir = AppTestDir::new("unlisted_count");
        let zip = dir
            .app_path()
            .join_relative(RelativeAppPath::new("a.zip").expect("a relative name"))
            .expect("an app path");
        std::fs::write(dir.native().join("a.zip"), build_zip(files)).expect("write the zip");
        let drive: Arc<dyn Volume> = Arc::new(InMemoryVolume::new("Drive").with_local_fs_access());
        let archive: Arc<dyn Volume> = Arc::new(ArchiveVolume::new_at(
            Arc::clone(&drive),
            zip.clone(),
            ArchiveFormat::Zip,
            VolumeHost::detached(),
        ));
        let engine = TestEngine::builder()
            .volume("drive", drive)
            .routed("drive", &zip, archive, RoutedKind::Archive)
            .build();
        Self { dir, zip, engine }
    }

    /// Opens a pane on the folder `inner` of the zip, and answers the count it heard.
    async fn open(&self, inner: Option<&str>) -> (TestListingGuard, usize) {
        let path = match inner {
            Some(inner) => self
                .zip
                .join_relative(RelativeAppPath::new(inner).expect("relative"))
                .expect("an app path"),
            None => self.zip.clone(),
        };
        let listing = TestListingGuard::adopt(&self.engine, unique_test_id("unlisted"));
        read_to_end(&self.engine, &request(listing.id(), "drive", &path.wire()))
            .await
            .expect("the listing lands");
        let counts = self.engine.events.unlisted_counts.lock_ignore_poison();
        let (id, count) = counts.last().expect("a completed listing").clone();
        assert_eq!(id, listing.id());
        (listing, count)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_folder_of_an_archive_carries_the_archives_count() {
    let rig = Rig::new(&[
        stored("docs/a.txt", "a"),
        stored("../up.txt", "up"),
        stored("docs/a.txt/below.txt", "below"),
    ]);
    assert_eq!(rig.open(None).await.1, 2);
    assert_eq!(rig.open(Some("docs")).await.1, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_archive_that_shows_everything_carries_none() {
    let rig = Rig::new(&[stored("docs/a.txt", "a")]);
    assert_eq!(rig.open(None).await.1, 0);
}

/// Another app rewrites the zip: no row moves, and the pane's line would be wrong without a word.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_change_that_moves_only_the_count_reaches_an_open_pane() {
    let rig = Rig::new(&[stored("a.txt", "a")]);
    let (listing, count) = rig.open(None).await;
    assert_eq!(count, 0);
    let inner = &rig.engine.inner;
    inner.diffs.hold(listing.id());

    let rewritten = build_zip(&[stored("a.txt", "a"), stored("../up.txt", "up")]);
    std::fs::write(rig.dir.native().join("a.zip"), rewritten).expect("rewrite the zip");
    inner.refresh(&crate::listing_id::ListingId::new(listing.id())).await;

    let batches = inner.diffs.pending_batches(listing.id());
    assert_eq!(batches.len(), 1, "one batch for the count alone");
    assert_eq!((batches[0].changes.len(), batches[0].unlisted_count), (0, 1));

    inner.refresh(&crate::listing_id::ListingId::new(listing.id())).await;
    assert_eq!(
        inner.diffs.pending_batches(listing.id()).len(),
        1,
        "nothing new, nothing said"
    );
}
