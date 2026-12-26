//! Naming an S3 account through the command behind the edit sheet.

use cmdr_saved_servers::server_fields::SavedServerOutcome;
use cmdr_saved_servers::{KnownS3Place, S3ProviderChoice, SavedServer, ServerNameSource};

use super::beside_the_app;
use crate::network::from_app::FromApp;
use crate::network::s3_known_places;

fn place(key: &str, bucket: Option<&str>) -> KnownS3Place {
    KnownS3Place {
        provider: S3ProviderChoice::Wasabi {
            region: "eu-central-1".to_string(),
        },
        access_key_id: key.to_string(),
        bucket: bucket.map(str::to_string),
        auto_reconnect: true,
        pinned: true,
        last_connected_at: "2026-10-01T00:00:00Z".to_string(),
    }
}

/// The account rows the Servers list shows for `key`.
fn listed(own: &FromApp, key: &str) -> Vec<SavedServer> {
    crate::network::saved_listing::listing(own.live.registry, Vec::new(), Vec::new(), &[])
        .into_iter()
        .filter(|server| server.username.as_deref() == Some(key))
        .collect()
}

#[tokio::test]
async fn renaming_the_account_relabels_its_row_and_an_empty_name_unnames_it() {
    let own = beside_the_app();
    let key = "AKIARENAMED";
    s3_known_places::remember(place(key, Some("photos")));
    let id = listed(&own, key)[0].id.clone();

    let saved = crate::server_move::edit_s3_account(&id, "Studio", None).await;
    assert_eq!(saved, SavedServerOutcome::Saved);
    assert_eq!(listed(&own, key)[0].display_name, "Studio");

    let unnamed = crate::server_move::edit_s3_account(&id, "", None).await;
    assert_eq!(unnamed, SavedServerOutcome::Saved);
    let account = &listed(&own, key)[0];
    assert_eq!(account.display_name, "AKIARENAMED@s3.eu-central-1.wasabisys.com");
    assert_eq!(account.name_source, ServerNameSource::Fallback);

    let nobody = cmdr_saved_servers::s3_account_id(&place("AKIANOBODY", None).params().expect("valid"));
    assert_eq!(
        crate::server_move::edit_s3_account(nobody.as_str(), "Ghost", None).await,
        SavedServerOutcome::Unreachable,
        "an account nothing saved has nothing to name"
    );
}
