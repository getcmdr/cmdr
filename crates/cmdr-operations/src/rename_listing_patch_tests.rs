//! A local rename hands the pane its two names as the app spells them, so the quick patch
//! re-stats the renamed file itself and lands its row, ❌ never a lossy or re-read spelling of
//! another file (the watcher would catch up later, but the pane would sit stale meanwhile).
//!
//! The name holds a literal U+10FEE9, which every OS can store (valid UTF-8 and UTF-16), so
//! the cell runs on macOS too: the app spells it as its four byte escapes, and a hand-off of
//! the native text read back as app spelling names the byte `E9`, another file.

#![cfg(unix)] // The local POSIX volume and its byte escapes

use std::sync::Arc;

use cmdr_fs::app_path::{AppNameBuf, AppPathBuf, PathArithmetic};
use cmdr_fs::testing::AppTestDir;
use cmdr_fs::volume::DirectoryChange;
use cmdr_fs::volume::Volume;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::host::listings::RecordingListings;
use cmdr_operation_log::types::Initiator;

use super::Operations;
use super::host::testing::{FakeVolumes, RecordingEngineEvents};

#[tokio::test(flavor = "multi_thread")]
async fn a_local_rename_patches_the_pane_with_the_renamed_files_own_row() {
    let dir = AppTestDir::new("rename_listing_patch");
    let listings = Arc::new(RecordingListings::new());
    let host = VolumeHost::builder().listings(listings.clone()).build();
    let volumes = Arc::new(FakeVolumes::default());
    volumes.register(
        "root",
        Arc::new(cmdr_local::LocalVolume::local_folder("Test root", "/", host)) as Arc<dyn Volume>,
    );
    let engine = Operations::builder(volumes as _, Arc::new(RecordingEngineEvents::default())).build();

    let old = AppNameBuf::from_native_os("x\u{10FEE9}.txt".as_ref()).expect("a name");
    let new = AppNameBuf::from_native_os("y\u{10FEE9}.txt".as_ref()).expect("a name");
    std::fs::write(dir.native().join("x\u{10FEE9}.txt"), b"bytes").expect("the source");
    let from: AppPathBuf = dir.app_path().join(&old).expect("joins");
    let to: AppPathBuf = dir.app_path().join(&new).expect("joins");

    engine
        .rename_managed(
            from,
            crate::testing::rename_target(&to),
            false,
            "root".to_string(),
            Initiator::User,
        )
        .await
        .expect("the rename");
    assert!(dir.native().join("y\u{10FEE9}.txt").exists(), "the premise: it renamed");

    let renamed: Vec<_> = listings
        .changes()
        .into_iter()
        .filter_map(|(_, folder, change)| match change {
            DirectoryChange::Renamed { old_name, new_entry } => Some((folder, old_name, new_entry)),
            _ => None,
        })
        .collect();
    assert_eq!(renamed.len(), 1, "the patch re-stats the renamed file: {renamed:?}");
    let (folder, old_name, entry) = &renamed[0];
    assert_eq!(&**folder, dir.app_path());
    assert_eq!(old_name.as_str(), &*old.wire(), "the old row by its own spelling");
    assert_eq!((&entry.name, &entry.path), (&new, &to), "the new row is the file's own");
}
