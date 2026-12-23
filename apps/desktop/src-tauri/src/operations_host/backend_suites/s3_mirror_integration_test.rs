//! A mirror that swaps a folder and a file on a bucket (#2350), which renames no folder: the old
//! one goes aside and comes back object by object, with server-side copies. The scenarios are
//! backend-blind, in `network_mirror_test_support.rs`.

use cmdr_s3::volume::testing::{FixtureService, GARAGE, S3Target, VERSITYGW};

use super::network_mirror_test_support::{
    a_cancelled_mirror_brings_the_old_folder_back, a_mirror_swaps_a_folder_and_a_file,
};
use super::s3_transfer_integration_test::place;

async fn swaps(service: FixtureService) {
    let (remote, _, dir) = place(&S3Target::Fixture(service), "mirror-swap").await;
    a_mirror_swaps_a_folder_and_a_file(remote, dir).await;
}

async fn comes_back(service: FixtureService) {
    let (remote, _, dir) = place(&S3Target::Fixture(service), "mirror-cancel").await;
    a_cancelled_mirror_brings_the_old_folder_back(remote, dir).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_mirror_swaps_a_folder_and_a_file_on_versitygw() {
    swaps(VERSITYGW).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_mirror_swaps_a_folder_and_a_file_on_garage() {
    swaps(GARAGE).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancelled_mirror_brings_the_old_folder_back_on_versitygw() {
    comes_back(VERSITYGW).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs the S3 fixture stack: apps/desktop/test/s3-servers/start.sh (s3-fixture)"]
async fn s3_integration_a_cancelled_mirror_brings_the_old_folder_back_on_garage() {
    comes_back(GARAGE).await;
}
