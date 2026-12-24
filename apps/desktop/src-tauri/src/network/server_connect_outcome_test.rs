//! Each wiring outcome's twin in the superset.

use super::{ServerConnectOutcome, outcome_from_s3};
use crate::network::s3_volume_wiring::S3Connection;

#[test]
fn every_s3_outcome_keeps_its_own_superset_twin() {
    let cases = [
        (S3Connection::KeysRejected, "authentication_rejected"),
        (S3Connection::AccessDenied, "access_denied"),
        (S3Connection::BucketListRefused, "bucket_list_refused"),
        (S3Connection::BucketNotFound, "bucket_not_found"),
        (S3Connection::ClockSkewed, "clock_skewed"),
        (S3Connection::NotAnS3Endpoint, "not_an_s3_endpoint"),
        (S3Connection::InvalidProvider, "invalid_url"),
        (S3Connection::NeedsCredentials, "needs_credentials"),
        (S3Connection::CertificateUntrusted, "certificate_untrusted"),
        (S3Connection::CertificateRejected, "certificate_rejected"),
    ];
    for (connection, wire) in cases {
        let outcome = outcome_from_s3(connection);
        let json = serde_json::to_value(&outcome).expect("serializes");
        assert_eq!(json["outcome"], wire, "{outcome:?}");
    }
    let region = outcome_from_s3(S3Connection::RegionMismatch {
        region: Some("us-west-2".to_string()),
    });
    assert!(matches!(region, ServerConnectOutcome::RegionMismatch { region: Some(ref r) } if r == "us-west-2"));
}
