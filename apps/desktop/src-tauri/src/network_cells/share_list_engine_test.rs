//! The `network` volume through this app's listing engine, its `refresh` command, and its restored tabs. What the
//! volume itself answers: `network/share_list_volume_test.rs`.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::NETWORK_VOLUME_ID;
use cmdr_listing::ListingId;
use cmdr_listing::testing::{read_to_end, request, unique_listing_id};
use cmdr_smb::ShareListResult;

use crate::network::NetworkHost;
use crate::network::servers_listing::ServerSources;
use crate::network::share_list_path::KnownHosts;
use crate::network::share_list_volume::{Freshness, Listed, ServerShares, SmbServerVolume};
use crate::network::testing::share_lists::{
    host, listed, servers, share, testnas, testnas_with_a_hidden_share, volume, with_servers,
};
use crate::volume_registry::get_volume_manager;

/// What a share list holds, read off the app's listing engine.
fn listed_rows(listing: &ListingId) -> Vec<(String, bool)> {
    crate::listing_host::listings()
        .entries(listing)
        .expect("the listing is open")
        .into_iter()
        .map(|entry| (entry.name.wire().into_owned(), entry.is_directory))
        .collect()
}

/// ❗ The listing engine serves a share list with no share-specific code: a pane's
/// open on `smb://<server>` completes with the shares as folder rows. Proves the engine
/// takes a path under a scheme root with an empty authority (`smb://`) as on the volume.
#[tokio::test]
async fn the_engine_lists_a_share_list_as_folder_rows() {
    let (volume, shares) = volume(testnas());
    let volume_id = cmdr_fs::testing::unique_test_id("share-list-engine");
    get_volume_manager().register(&test_volume_id(&volume_id), Arc::new(volume));
    let listing_id = unique_listing_id("share-list");

    let read = read_to_end(
        crate::listing_host::listings(),
        &request(&listing_id, &volume_id, "smb://testnas/"),
    )
    .await;
    let rows = listed_rows(&listing_id);
    crate::listing_host::listings().end(&listing_id);
    get_volume_manager().unregister(&volume_id);

    read.expect("the pane's open completes");
    assert_eq!(rows, vec![("archive".to_string(), true), ("public".to_string(), true)]);
    assert_eq!(shares.dials().len(), 1, "the pane's open dials once");
}

/// ❗ The engine serves the Servers list with no Servers-specific code: a pane's open on
/// `smb://` completes with every server as a folder row (one at another scheme's path
/// included), and a host appearing reaches the open listing through the re-list, with
/// ❌ no dial and ❌ no Keychain read on either path (#324).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_engine_lists_the_servers_list_and_a_host_found_relists_it() {
    use crate::network::servers_relist::{AppServersList, ServersList};
    let (volume, shares) = volume(with_servers(testnas(), servers()));
    let shares = Arc::clone(&shares);
    let volume_id = cmdr_fs::testing::unique_test_id("servers-engine");
    get_volume_manager().register(&test_volume_id(&volume_id), Arc::new(volume));
    let list = AppServersList {
        volume_id: test_volume_id(&volume_id),
        volumes: get_volume_manager(),
        host: crate::volume_host::host(),
    };
    let listing_id = unique_listing_id("share-list");
    assert!(!list.is_shown(), "no pane shows it yet");

    let read = read_to_end(
        crate::listing_host::listings(),
        &request(&listing_id, &volume_id, "smb:///"),
    )
    .await;
    let opened = listed_rows(&listing_id);
    let shown = list.is_shown();
    shares.servers.lock_ignore_poison().hosts.push(host("Attic", 445));
    list.relist();
    let relisted = listed_rows(&listing_id);
    crate::listing_host::listings().end(&listing_id);
    let shown_after_close = list.is_shown();
    get_volume_manager().unregister(&volume_id);

    read.expect("the pane's open completes");
    let names = |rows: &[(String, bool)]| rows.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&opened), ["Testhost", "Testnas"]);
    assert!(shown, "the open listing shows the Servers list");
    assert_eq!(names(&relisted), ["Attic", "Testhost", "Testnas"]);
    assert!(relisted.iter().all(|(_, is_dir)| *is_dir));
    assert!(!shown_after_close);
    assert!(shares.dials().is_empty(), "neither the open nor the re-list dials");
    assert_eq!(*shares.cache_reads.lock_ignore_poison(), 0);
}

/// The engine shows a hidden share only to a pane showing hidden files, and turning the
/// setting on or off re-filters the open share list with no dial.
#[tokio::test]
async fn the_engine_shows_a_hidden_share_only_while_hidden_files_are_shown() {
    use cmdr_listing::{PaneMarks, RowSpan};
    let (volume, shares) = volume(testnas_with_a_hidden_share());
    let volume_id = cmdr_fs::testing::unique_test_id("share-list-hidden");
    get_volume_manager().register(&test_volume_id(&volume_id), Arc::new(volume));
    let listing_id = unique_listing_id("share-list");
    read_to_end(
        crate::listing_host::listings(),
        &request(&listing_id, &volume_id, "smb://testnas/"),
    )
    .await
    .expect("the pane's open completes");

    let listings = crate::listing_host::listings();
    let names = |include_hidden: bool| -> Vec<String> {
        listings
            .file_range(&listing_id, RowSpan { start: 0, count: 10 }, include_hidden)
            .expect("the listing is open")
            .into_iter()
            .map(|entry| entry.name.wire().into_owned())
            .collect()
    };
    let without = names(false);
    let with = names(true);
    let marks = PaneMarks::default();
    let shown = listings.set_include_hidden(&listing_id, true, None, marks).map(|_| ());
    let hidden_again = listings.set_include_hidden(&listing_id, false, None, marks).map(|_| ());
    let dials = shares.dials().len();
    listings.end(&listing_id);
    get_volume_manager().unregister(&volume_id);

    assert_eq!(without, vec!["public".to_string()]);
    assert_eq!(with, vec!["C$".to_string(), "public".to_string()]);
    assert!(
        shown.is_ok() && hidden_again.is_ok(),
        "the setting toggles on the open list"
    );
    assert_eq!(dials, 1, "toggling re-filters, ❌ never dials");
}

/// ❗ #324 and the Keychain-once rule: the unforced refresh a delete or trash sends to
/// BOTH panes never dials a share list (a dial can read the stored password), while a
/// forced one (⌘R, MCP `refresh`) still re-reads past the cache.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_a_forced_refresh_dials_an_open_share_list() {
    let (volume, shares) = volume(testnas());
    let volume_id = cmdr_fs::testing::unique_test_id("share-list-refresh");
    get_volume_manager().register(&test_volume_id(&volume_id), Arc::new(volume));
    let listing_id = unique_listing_id("share-list");
    read_to_end(
        crate::listing_host::listings(),
        &request(&listing_id, &volume_id, "smb://testnas/"),
    )
    .await
    .expect("the pane's open completes");

    let unforced = crate::commands::file_system::refresh_listing(listing_id.to_string(), false).await;
    let after_unforced = shares.dials();
    let forced = crate::commands::file_system::refresh_listing(listing_id.to_string(), true).await;
    let after_forced = shares.dials();
    crate::listing_host::listings().end(&listing_id);
    get_volume_manager().unregister(&volume_id);

    assert!(!unforced.timed_out && !forced.timed_out);
    assert_eq!(
        after_unforced,
        vec![("id-testnas".to_string(), Freshness::Cached)],
        "the unforced refresh adds no dial"
    );
    assert_eq!(
        after_forced,
        vec![
            ("id-testnas".to_string(), Freshness::Cached),
            ("id-testnas".to_string(), Freshness::Fresh)
        ],
        "the forced refresh re-reads past the cache"
    );
}

/// ❗ The root stays `smb://` whichever server a pane lists, so a restored `smb://a` tab
/// is never "moved" onto `smb://b`: the root history would read a root that changed as
/// the volume moving.
#[tokio::test]
async fn a_restored_share_list_tab_keeps_its_server_after_two_were_listed() {
    let mut shares = testnas();
    shares.hosts.fresh.push(host("Attic", 445));
    shares
        .dialed
        .insert("id-attic".to_string(), Ok(listed(vec![share("music", None)])));
    let (volume, _) = volume(shares);
    get_volume_manager().register(&test_volume_id(NETWORK_VOLUME_ID), Arc::new(volume));

    for server in ["smb://testnas/", "smb://attic/"] {
        let listing_id = unique_listing_id("share-list");
        read_to_end(
            crate::listing_host::listings(),
            &request(&listing_id, NETWORK_VOLUME_ID, server),
        )
        .await
        .expect("the share list lists");
        crate::listing_host::listings().end(&listing_id);
        // What a volume-facts read records as each volume's live root.
        let _ = crate::location::facts::now().await;
    }
    let answer = crate::location::last_roots::restored_tab_path(NETWORK_VOLUME_ID, "smb://testnas");
    get_volume_manager().unregister(NETWORK_VOLUME_ID);

    assert_eq!(answer, crate::location::last_roots::RestoredTabPath::Keep);
}

/// The real thing, against the Docker SMB fixtures: a share list of the guest fixture
/// lists its shares through the engine.
#[tokio::test]
#[ignore = "Requires Docker SMB containers (./apps/desktop/test/smb-servers/start.sh)"]
async fn smb_integration_a_share_list_of_the_fixture_lists_through_the_engine() {
    /// The fixture's shares, dialed as guest, the way a listing with no account does.
    struct FixtureShares {
        port: u16,
    }

    impl ServerShares for FixtureShares {
        fn known_hosts(&self) -> KnownHosts {
            KnownHosts {
                saved: vec![crate::network::manual_servers::create_network_host(
                    "127.0.0.1",
                    self.port,
                )],
                ..KnownHosts::default()
            }
        }

        fn server_sources(&self) -> ServerSources {
            ServerSources::default()
        }

        fn cached(&self, _host: &NetworkHost) -> Option<ShareListResult> {
            None
        }

        fn drop_cached(&self, _host_id: &str) {}

        fn list<'a>(
            &'a self,
            host: &'a NetworkHost,
            _freshness: Freshness,
        ) -> Pin<Box<dyn Future<Output = Listed> + Send + 'a>> {
            Box::pin(async move {
                let result = crate::network::smb_client::list_shares(
                    &host.id,
                    "127.0.0.1",
                    None,
                    host.port,
                    None,
                    crate::network::smb_client::GuestAttempt::Try,
                    None,
                    Some(0),
                    &crate::network::testing::RecordedEvents::default(),
                )
                .await;
                Listed { result, account: None }
            })
        }
    }

    let port = std::env::var("SMB_CONSUMER_GUEST_PORT")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(10480);
    let volume_id = cmdr_fs::testing::unique_test_id("share-list-fixture");
    get_volume_manager().register(
        &test_volume_id(&volume_id),
        Arc::new(SmbServerVolume::new(Arc::new(FixtureShares { port }))),
    );
    let listing_id = unique_listing_id("share-list");

    let read = read_to_end(
        crate::listing_host::listings(),
        &request(&listing_id, &volume_id, &format!("smb://127.0.0.1:{port}/")),
    )
    .await;
    let rows = listed_rows(&listing_id);
    crate::listing_host::listings().end(&listing_id);
    get_volume_manager().unregister(&volume_id);

    read.expect("the fixture's share list lists");
    assert!(!rows.is_empty(), "the guest fixture has shares");
    assert!(
        rows.iter().all(|(_, is_dir)| *is_dir),
        "every share is a folder row: {rows:?}"
    );
}
