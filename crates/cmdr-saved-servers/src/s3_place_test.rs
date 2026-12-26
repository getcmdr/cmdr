//! The saved entry an S3 target describes, held against the one the store keys.

use super::*;

fn place(key: &str, bucket: Option<&str>, pinned: bool) -> KnownS3Place {
    KnownS3Place {
        provider: S3ProviderChoice::Wasabi {
            region: "eu-central-1".to_string(),
        },
        access_key_id: key.to_string(),
        bucket: bucket.map(str::to_string),
        auto_reconnect: true,
        pinned,
        last_connected_at: "2026-10-01T00:00:00Z".to_string(),
    }
}

#[test]
fn a_target_and_its_saved_entry_derive_one_id() {
    // The add form sends what the person typed; the store keys what a dial
    // trims. ❗ Both must land on one id, or "Add" saves a row "Add and open"
    // can't find.
    let typed = s3_place(
        S3ProviderChoice::Aws {
            region: "eu-west-1".to_string(),
        },
        " AKIATRIM ".to_string(),
        Some(" photos ".to_string()),
        true,
    );
    let clean = place("AKIATRIM", Some("photos"), false);
    let clean = KnownS3Place {
        provider: S3ProviderChoice::Aws {
            region: "eu-west-1".to_string(),
        },
        ..clean
    };
    assert_eq!(typed.volume_id(), clean.volume_id());
}

/// The wire names match the crate's `kind_name`, which the price table and the
/// `s3_connected` counter key on.
#[test]
fn gcs_and_spaces_travel_by_their_kind_names() {
    let gcs = serde_json::to_value(S3ProviderChoice::Gcs).unwrap();
    assert_eq!(gcs, serde_json::json!({ "kind": "gcs" }));
    let spaces: S3ProviderChoice =
        serde_json::from_value(serde_json::json!({ "kind": "digitalocean", "region": " fra1 " })).unwrap();
    let provider = spaces.to_provider().unwrap();
    assert_eq!(provider, S3Provider::DigitalOcean { region: "fra1".into() });
    assert_eq!(provider.kind_name(), "digitalocean");
    assert_eq!(S3ProviderChoice::Gcs.to_provider().unwrap().kind_name(), "gcs");
}
