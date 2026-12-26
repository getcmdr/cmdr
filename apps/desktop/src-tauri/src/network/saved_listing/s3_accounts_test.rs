//! An S3 account's places as the saved listing groups them: under one account row,
//! each with its own id and pin, and the account's id the one its root names.

use super::super::{ServerNameSource, ServerProtocol};
use super::s3_accounts;
use crate::network::from_app::FromApp;
use crate::network::s3_known_places;
use crate::network::testing::OwnNetwork;
use cmdr_saved_servers::server_fields::SavedServerOutcome;
use cmdr_saved_servers::{KnownS3Place, S3ProviderChoice};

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

fn listed(own: &FromApp, key: &str) -> Vec<super::SavedServer> {
    let manager = own.live.registry;
    let app_roots = crate::network::server_places::server_places(own.live.registry)
        .into_iter()
        .map(|place| (place.id, place.app_root))
        .collect();
    s3_accounts(manager, &app_roots)
        .into_iter()
        .filter(|account| account.username.as_deref() == Some(key))
        .collect()
}

#[test]
fn an_accounts_buckets_list_as_places_under_one_row() {
    let own = OwnNetwork::new();
    // A key no other cell uses: the store is process-global.
    let key = "AKIAGROUPED";
    s3_known_places::remember(place(key, Some("photos"), true));
    s3_known_places::remember(place(key, Some("backups"), false));

    let accounts = listed(&own, key);
    assert_eq!(accounts.len(), 1, "one row per account");
    let account = &accounts[0];
    assert_eq!(account.protocol, ServerProtocol::S3);
    assert_eq!(account.address, "s3.eu-central-1.wasabisys.com");
    assert!(!account.pinned, "the account row carries no pin; its places do");
    assert_eq!(account.name_source, ServerNameSource::Fallback);
    assert_eq!(
        account.display_name, "AKIAGROUPED@s3.eu-central-1.wasabisys.com",
        "an unnamed account reads as its key on its host"
    );
    let params = place(key, None, false).params().expect("valid");
    assert_eq!(account.id, cmdr_saved_servers::s3_account_id(&params).as_str());

    let mut places: Vec<(&str, bool)> = account
        .places
        .iter()
        .map(|place| (place.name.as_str(), place.pinned))
        .collect();
    places.sort_unstable();
    assert_eq!(
        places,
        vec![("backups", false), ("photos", true)],
        "each bucket reads as its own name, as the provider spells it"
    );
    assert!(
        account
            .places
            .iter()
            .all(|p| p.app_root.ends_with("/photos") || p.app_root.ends_with("/backups")),
        "each place is rooted at its bucket"
    );
}

#[test]
fn the_name_typed_with_an_add_names_the_account_row_and_its_buckets_keep_theirs() {
    let own = OwnNetwork::new();
    let key = "AKIANAMED";
    let photos = place(key, Some("cmdr-s3-test"), true);
    s3_known_places::remember(photos.clone());
    s3_known_places::remember(place(key, None, true));
    s3_known_places::adopt_typed_name(&photos, "Cloudflare R2 test3");

    let accounts = listed(&own, key);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].display_name, "Cloudflare R2 test3");
    assert_eq!(accounts[0].name_source, ServerNameSource::User);
    let mut names: Vec<&str> = accounts[0].places.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    // The root IS the account opened, so it reads as the account; the Servers list
    // opens it as the account's own row (`network/servers_listing.rs`).
    assert_eq!(names, vec!["Cloudflare R2 test3", "cmdr-s3-test"]);
}

#[tokio::test]
async fn renaming_the_account_relabels_its_row_and_an_empty_name_unnames_it() {
    let own = OwnNetwork::new();
    let key = "AKIARENAMED";
    s3_known_places::remember(place(key, Some("photos"), true));
    let id = listed(&own, key)[0].id.clone();

    let saved = crate::server_move::edit_s3_account(&id, "Studio", None).await;
    assert_eq!(saved, SavedServerOutcome::Saved);
    assert_eq!(listed(&own, key)[0].display_name, "Studio");

    let unnamed = crate::server_move::edit_s3_account(&id, "", None).await;
    assert_eq!(unnamed, SavedServerOutcome::Saved);
    let account = &listed(&own, key)[0];
    assert_eq!(account.display_name, "AKIARENAMED@s3.eu-central-1.wasabisys.com");
    assert_eq!(account.name_source, ServerNameSource::Fallback);

    let nobody = cmdr_saved_servers::s3_account_id(&place("AKIANOBODY", None, false).params().expect("valid"));
    assert_eq!(
        crate::server_move::edit_s3_account(nobody.as_str(), "Ghost", None).await,
        SavedServerOutcome::Unreachable,
        "an account nothing saved has nothing to name"
    );
}
