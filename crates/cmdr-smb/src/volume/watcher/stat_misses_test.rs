//! A batch's stats that find nothing are tallied for ONE log line, never one each.
//!
//! A copy onto the share stages every file on a `.cmdr-tmp-*` name and renames it
//! in, so most `Added` and `Modified` events name a temp that's already gone by
//! the time the watcher stats it. Logged per file, that was 10,895 lines (3.5 MB)
//! in six minutes, and it rotated the evidence out of ERR-BGEKC's bundle.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, AppPathBuf, PathArithmetic};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::RecordingListings;
use smb2::FileNotifyAction;

use super::super::MountAnchor;
use super::process_event_batch_with;

const MOUNT: &str = "/Volumes/fixture-share";

#[tokio::test]
async fn stats_that_find_nothing_are_counted_once_per_batch() {
    let listings = Arc::new(RecordingListings::new());
    let host = VolumeHost::builder().listings(listings.clone()).build();
    let mut events: Vec<(FileNotifyAction, String)> = (0..20)
        .flat_map(|n| {
            [
                (FileNotifyAction::Added, format!(".cmdr-tmp-{n}")),
                (FileNotifyAction::Modified, format!(".cmdr-tmp-{n}")),
            ]
        })
        .collect();
    events.push((FileNotifyAction::Added, "landed.mov".to_string()));
    let batch = HashMap::from([(
        AppPath::from_normalized(MOUNT).expect("canonical app text").to_owned(),
        events,
    )]);
    // The temps were renamed away before their stat; the landed file is there.
    let stat = |path: AppPathBuf| async move {
        let name = path.file_name()?.wire().into_owned();
        (!name.starts_with(".cmdr-tmp-")).then(|| FileEntry::test_row(&name, &*path.wire(), false, false))
    };

    let misses = process_event_batch_with(
        &host,
        batch,
        &cmdr_fs::testing::test_volume_id("smb-stat-misses-test"),
        &MountAnchor::at_share_root(MOUNT),
        stat,
    )
    .await;

    assert_eq!(misses.count, 40);
    assert_eq!(
        misses.first.as_ref().map(|first| first.wire()),
        Some("/Volumes/fixture-share/.cmdr-tmp-0".into())
    );
    assert_eq!(listings.changes().len(), 1, "only the landed file reached the listing");
}
