//! A re-read of a folder that stopped being one ends the listing as gone, so the pane
//! lands on the nearest folder that's there: a deleted folder answers `NotFound`, and
//! one whose path now runs through a FILE answers "not a directory" (an archive whose
//! extension the person removed in Settings is a plain file again, getcmdr/cmdr#1736).

use std::sync::Arc;

use cmdr_fs::testing::unique_test_id;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use super::RefreshOutcome;
use super::testing::{TestEngine, TestListing};

#[tokio::test]
async fn a_folder_that_is_now_a_file_is_gone() {
    let volume_id = unique_test_id("gone-vol");
    let volume = Arc::new(InMemoryVolume::new("Disk").with_held_folders_only());
    volume
        .create_file(cmdr_fs::app_path!("/test/pack.ktmod"), b"plain fake bytes")
        .await
        .expect("seed the file");
    let engine = TestEngine::builder()
        .volume(&volume_id, Arc::clone(&volume) as Arc<dyn Volume>)
        .build();
    let listing = TestListing::new()
        .volume(&volume_id)
        .path("/test/pack.ktmod")
        .entries(Vec::new())
        .insert(&engine, "gone-through-a-file");

    assert_eq!(
        engine.refresh(listing.id()).await,
        RefreshOutcome::DirectoryGone(cmdr_fs::app_path!("/test/pack.ktmod").to_owned())
    );
}
