//! One accented file on a share macOS mounted is one row, and a server's two look-alikes are two
//! (#2229), over the real thing: macOS's `smbfs`, `cmdr-local`'s reader, the app's composer, and
//! its OS watcher.
//!
//! ❗ HAND-RUN: only a Mac with a share mounted can answer it, and no lane mounts one. The logic's
//! own cells are `crates/cmdr-listing/src/look_alike_rows_test.rs`. Use a container of your own,
//! ❌ never a real server, and unmount after:
//!
//! ```sh
//! docker run -d --rm --name look-alikes -p 127.0.0.1:21229:445 smb-consumer-smb-consumer-guest
//! docker exec look-alikes sh -c 'umask 0; cd /shares/public && mkdir one twins apart &&
//!   echo a > "$(printf "twins/caf\303\251.txt")" && echo bb > "$(printf "twins/cafe\314\201.txt")" &&
//!   echo ccc > "$(printf "apart/cafe\314\201.txt")"'
//! mkdir /tmp/look-alikes && mount_smbfs -N -o nobrowse //guest@127.0.0.1:21229/public /tmp/look-alikes
//! CMDR_MOUNTED_SHARE=/private/tmp/look-alikes cargo nextest run -p cmdr --run-ignored ignored-only \
//!   -E 'test(mounted_share_look_alike_test::)'
//! umount /tmp/look-alikes && docker stop look-alikes
//! ```

use cmdr_fs::testing::test_volume_id;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPathBuf;
use cmdr_fs::testing::unique_test_id;
use cmdr_fs::volume::{MutationEvent, UnicodeForms, Volume};
use cmdr_listing::testing::{TestListingGuard, request, unique_listing_id};
use cmdr_local::LocalVolume;

use crate::file_system::volume::manager::get_volume_manager;
use crate::listing_host::listings;
use crate::test_support::wait_until_async;

const NFC: &str = "file 1 \u{2013} \u{e1}rv\u{ed}z.txt";
const NFD: &str = "file 1 \u{2013} a\u{301}rvi\u{301}z.txt";

/// A folder of the mounted share, open in a pane the way the app opens it.
struct Pane {
    volume: Arc<LocalVolume>,
    volume_id: String,
    dir: PathBuf,
    app: AppPathBuf,
    listing: TestListingGuard,
}

impl Pane {
    async fn open(folder: &str) -> Self {
        let share = std::env::var("CMDR_MOUNTED_SHARE").expect("CMDR_MOUNTED_SHARE names the mounted share");
        let dir = PathBuf::from(share).join(folder);
        let volume_id = unique_test_id("mounted-share");
        let volume = Arc::new(LocalVolume::local_folder("Share", &*dir, crate::volume_host::host()));
        get_volume_manager().register(&test_volume_id(&volume_id), Arc::clone(&volume) as Arc<dyn Volume>);
        let app = crate::test_support::native_app_path(&dir);
        assert_eq!(
            volume.unicode_forms(&app).await,
            UnicodeForms::FoundByEither,
            "an SMB mount"
        );
        let listing = TestListingGuard::adopt(listings(), unique_listing_id("mounted-share"));
        listings()
            .read_with(
                &listings().streaming_state(),
                &request(listing.id(), &volume_id, &app.wire()),
            )
            .await
            .expect("the folder lists");
        Self {
            volume,
            volume_id,
            dir,
            app,
            listing,
        }
    }

    /// What the copy engine does once a file landed: tells the volume, by the name it wrote.
    async fn report(&self, event: MutationEvent) {
        self.volume
            .notify_mutation(&test_volume_id(&self.volume_id), &self.app, event)
            .await;
    }

    /// The ⌘R every copy, move, and delete ends with.
    async fn refresh(&self) {
        listings().refresh(self.listing.id()).await;
    }

    /// The rows, without the `._` companions macOS writes beside a file on a share.
    fn rows(&self) -> Vec<String> {
        let mut rows = self.listing.entry_names();
        rows.retain(|row| !row.starts_with("._"));
        rows
    }

    /// The rows, once the watcher had time to add one.
    async fn settled_rows(&self) -> Vec<String> {
        // allowed-test-sleep: a second row would come from the OS watcher, so there's nothing to wait on
        tokio::time::sleep(Duration::from_millis(700)).await;
        self.rows()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_file_copied_onto_a_mounted_share_is_one_row_in_every_order() {
    let pane = Pane::open("one").await;
    let file = pane.dir.join(NFC);
    let _ = std::fs::remove_file(&file);
    pane.refresh().await;
    assert!(pane.settled_rows().await.is_empty());

    // The copy's report first, then the folder read.
    std::fs::write(&file, b"one").expect("the copy lands");
    pane.report(MutationEvent::Created(NFC.to_string())).await;
    assert_eq!(pane.settled_rows().await.len(), 1, "after the copy's report");
    pane.refresh().await;
    assert_eq!(pane.settled_rows().await.len(), 1, "after the folder read");
    assert_eq!(pane.rows(), [NFD], "in the spelling macOS lists");

    // The server's number for the file is the proof that a composed report is about this row, so
    // it lands at once, with no folder read to wait for.
    assert!(pane.listing.entries().iter().all(|row| row.node_id.is_some()));
    std::fs::write(&file, b"in place").expect("the same file, written again");
    pane.report(MutationEvent::Modified(NFC.to_string())).await;
    let sizes: Vec<_> = pane
        .listing
        .entries()
        .iter()
        .filter(|row| row.name == NFD)
        .map(|row| row.size)
        .collect();
    assert_eq!(sizes, [Some(8)], "patched in place");

    // The folder read first, then the copy's report: what put two rows in the pane.
    pane.report(MutationEvent::Created(NFC.to_string())).await;
    assert_eq!(pane.settled_rows().await.len(), 1, "a report after the read");

    // Overwritten the safe way, so the file is a new one under the same name.
    let staged = pane.dir.join("staged.tmp");
    std::fs::write(&staged, b"longer").expect("the new bytes land");
    std::fs::rename(&staged, &file).expect("and replace the old");
    pane.report(MutationEvent::Created(NFC.to_string())).await;
    wait_until_async(Duration::from_secs(5), "the new size", || {
        pane.listing.entries().iter().any(|row| row.size == Some(6))
    })
    .await;
    assert_eq!(pane.settled_rows().await.len(), 1, "after an overwrite");

    std::fs::remove_file(&file).expect("the delete");
    pane.report(MutationEvent::Deleted(NFC.to_string())).await;
    wait_until_async(Duration::from_secs(5), "the row to go", || pane.rows().is_empty()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_servers_two_look_alikes_stay_two_rows() {
    let pane = Pane::open("twins").await;
    assert_eq!(pane.settled_rows().await.len(), 2, "as listed");
    pane.report(MutationEvent::Created("caf\u{e9}.txt".to_string())).await;
    pane.refresh().await;
    assert_eq!(pane.settled_rows().await.len(), 2, "after a change to one of them");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs a share macOS mounted: CMDR_MOUNTED_SHARE (this file's header)"]
async fn a_copy_beside_a_file_only_the_server_can_tell_apart_gets_its_own_row() {
    // The server holds a decomposed name, which macOS lists and can't open. Writing the same
    // name makes a second file, and merging the two rows would hide it.
    let pane = Pane::open("apart").await;
    let name = "caf\u{e9}.txt";
    let _ = std::fs::remove_file(pane.dir.join(name));
    pane.refresh().await;
    assert_eq!(pane.settled_rows().await.len(), 1);
    std::fs::write(pane.dir.join(name), b"mine").expect("the copy lands");
    pane.report(MutationEvent::Created(name.to_string())).await;
    wait_until_async(Duration::from_secs(5), "the second row", || pane.rows().len() == 2).await;
    std::fs::remove_file(pane.dir.join(name)).expect("the clean-up");
}
