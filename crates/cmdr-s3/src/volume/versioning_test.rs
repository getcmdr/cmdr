//! `S3Volume::bucket_versioning` against the in-process fake: the state it
//! reads, and that each bucket costs one request per volume, a refusal too.

use std::time::Duration;

use super::BucketVersioning;
use super::fake_s3::FakeS3;
use super::test_support::at;

const ENABLED: &str = "<VersioningConfiguration><Status>Enabled</Status></VersioningConfiguration>";

#[tokio::test(flavor = "multi_thread")]
async fn a_versioned_bucket_is_asked_once_whatever_path_in_it_the_dialog_names() {
    let s3 = FakeS3::start(Duration::ZERO).await;
    s3.answer_versioning(ENABLED);
    let volume = s3.volume();

    assert_eq!(
        volume.bucket_versioning(&at(&volume, "photos/a.jpg")).await,
        Some(BucketVersioning::Enabled)
    );
    assert_eq!(
        volume.bucket_versioning(&at(&volume, "")).await,
        Some(BucketVersioning::Enabled)
    );
    assert_eq!(s3.versioning_asks(), 1, "the second dialog reads the cached answer");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bucket_never_versioned_reads_as_off() {
    let s3 = FakeS3::start(Duration::ZERO).await;
    s3.answer_versioning("<VersioningConfiguration/>");
    let volume = s3.volume();

    assert_eq!(
        volume.bucket_versioning(&at(&volume, "a.txt")).await,
        Some(BucketVersioning::Off)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_ask_is_unknown_and_never_paid_for_twice() {
    // The fake answers `501` while no configuration is set: a server (or a key)
    // that won't say.
    let s3 = FakeS3::start(Duration::ZERO).await;
    let volume = s3.volume();

    assert_eq!(volume.bucket_versioning(&at(&volume, "a.txt")).await, None);
    assert_eq!(volume.bucket_versioning(&at(&volume, "b.txt")).await, None);
    assert_eq!(s3.versioning_asks(), 1, "the refusal is cached too");
}
