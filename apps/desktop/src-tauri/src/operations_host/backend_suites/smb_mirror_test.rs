//! A mirror that swaps a folder and a file on a real SMB server (#2350; require Docker SMB
//! containers). The scenarios are backend-blind, in `network_mirror_test_support.rs`.

use super::network_mirror_test_support::{
    a_cancelled_mirror_brings_the_old_folder_back, a_mirror_swaps_a_folder_and_a_file,
};
use super::smb_test_support::fixture;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_mirror_swaps_a_folder_and_a_file() {
    let (remote, dir) = fixture().await;
    a_mirror_swaps_a_folder_and_a_file(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_cancelled_mirror_brings_the_old_folder_back() {
    let (remote, dir) = fixture().await;
    a_cancelled_mirror_brings_the_old_folder_back(remote, dir).await;
}
