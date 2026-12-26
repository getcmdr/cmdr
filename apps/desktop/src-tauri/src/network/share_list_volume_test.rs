//! The `network` volume: a server's share list as folder rows, who may dial, and the
//! answers a read-only, unwatched, unindexed volume owes.

use cmdr_fs::testing::test_volume_id;

use super::*;
use crate::ignore_poison::IgnorePoison;
use crate::network::testing::share_lists::{
    FakeShares, app, hidden_share, host, listed, servers, share, testnas, testnas_with_a_hidden_share, volume,
    with_servers,
};

/// The Servers list's date is a LAST USE, so sorting by "Last used" ranks the never-used
/// last and isn't held in name order by "Folders always by name"; a share list has no dates.
#[tokio::test]
async fn the_servers_list_dates_are_last_uses_and_a_share_list_has_none() {
    let (volume, _) = volume(testnas());
    assert_eq!(volume.supported_dates(&app("smb://")).await, SupportedDates::LAST_USE);
    assert_eq!(
        volume.supported_dates(&app("smb://testnas")).await,
        SupportedDates::NONE
    );
}

/// ❗ A pane opening a share list gets one folder per share, each under the share
/// list's path, with the server's description as a fact.
#[tokio::test]
async fn a_pane_lists_a_servers_shares_as_folders() {
    let (volume, shares) = volume(testnas());

    let entries = volume
        .list_directory_for_pane(&app("smb://testnas"), None, None)
        .await
        .expect("the share list lists");

    let rows: Vec<(String, String, bool)> = entries
        .iter()
        .map(|entry| {
            (
                entry.name.wire().into_owned(),
                entry.path.wire().into_owned(),
                entry.is_directory,
            )
        })
        .collect();
    let rows: Vec<(&str, &str, bool)> = rows
        .iter()
        .map(|(name, path, is_dir)| (name.as_str(), path.as_str(), *is_dir))
        .collect();
    assert_eq!(
        rows,
        vec![
            ("archive", "smb://testnas/archive", true),
            ("public", "smb://testnas/public", true)
        ]
    );
    assert_eq!(
        entries[0].share_meta,
        Some(ShareMeta {
            description: Some("Old photos".to_string()),
            saved: None,
        })
    );
    assert_eq!(
        entries[1].share_meta,
        Some(ShareMeta {
            description: None,
            saved: None
        })
    );
    // A share draws as stacked folders, ❌ not the plain `dir` folder.
    assert!(entries.iter().all(|entry| entry.icon_id == SHARE_ICON_ID));
    assert_eq!(shares.dials(), vec![("id-testnas".to_string(), Freshness::Cached)]);
}

/// A hidden share (`C$`) is a hidden row, so the pane's show-hidden setting decides whether
/// it shows (and dims it when it does), as for a dotfile. Its metadata row says so too.
#[tokio::test]
async fn a_hidden_share_is_a_hidden_row() {
    let mut fake = testnas_with_a_hidden_share();
    fake.cache.insert(
        "id-testnas".to_string(),
        listed(vec![hidden_share("C$"), share("public", None)]),
    );
    let (volume, _) = volume(fake);

    let entries = volume
        .list_directory_for_pane(&app("smb://testnas"), None, None)
        .await
        .expect("the share list lists");
    let rows: Vec<(String, bool)> = entries
        .iter()
        .map(|entry| (entry.name.wire().into_owned(), entry.is_hidden))
        .collect();
    let rows: Vec<(&str, bool)> = rows
        .iter()
        .map(|(name, is_hidden)| (name.as_str(), *is_hidden))
        .collect();
    assert_eq!(rows, vec![("C$", true), ("public", false)]);

    let row = volume.metadata(&app("smb://testnas/C$")).expect("the share's row");
    assert!(row.is_hidden);
}

/// ⌘R on a share list re-reads past the cache.
#[tokio::test]
async fn a_refresh_lists_past_the_cache() {
    let (volume, shares) = volume(testnas());

    volume
        .list_directory_for_refresh(&app("smb://testnas"))
        .await
        .expect("the refresh lists");

    assert_eq!(shares.dials(), vec![("id-testnas".to_string(), Freshness::Fresh)]);
}

/// ❗ #324: nothing but a pane the person pointed at a server dials it. An agent's
/// `list_dir` (and any other plain read) gets `NotConnected` while nothing is cached.
/// ❗ Also the Keychain pin: `ServerShares::list` is the only way to the stored-password
/// read (`share_list_sign_in::list_for_pane`), so no `list` means no read.
#[tokio::test]
async fn a_read_that_is_no_pane_never_dials() {
    let (volume, shares) = volume(testnas());

    let plain = volume.list_directory(&app("smb://testnas"), None).await;
    let agent = cmdr_listing::entries_as_stored(&volume, &app("smb://testnas"), None).await;

    assert!(matches!(plain, Err(VolumeError::NotConnected(_))), "got {plain:?}");
    assert!(matches!(agent, Err(VolumeError::NotConnected(_))), "got {agent:?}");
    assert!(shares.dials().is_empty(), "no dial: {:?}", shares.dials());
}

/// What a pane already listed is fair to share: the
/// cache answers a plain read, still with no dial.
#[tokio::test]
async fn a_read_that_is_no_pane_answers_from_the_cache() {
    let mut shares = testnas();
    shares
        .cache
        .insert("id-testnas".to_string(), listed(vec![share("archive", None)]));
    let (volume, shares) = volume(shares);

    let entries = volume
        .list_directory(&app("smb://testnas"), None)
        .await
        .expect("the cache answers");

    assert_eq!(entries.len(), 1);
    assert!(shares.dials().is_empty());
}

/// `Testnas` saved with two shares, `archive` (mounted as `test_user_1`, pinned) and
/// `media` (saved as `test_user_2`, not mounted), beside the discovered host.
fn testnas_saved_with_shares() -> ServerSources {
    use crate::volumes::SmbMountInfo;
    use cmdr_fs::server_meta::ServerProtocol;
    use cmdr_saved_servers::{SavedPlace, SavedServer, ServerNameSource};
    let place = |name: &str, user: &str, pinned: bool| SavedPlace {
        volume_id: test_volume_id(&format!("smb-testnas-{name}")),
        name: name.to_string(),
        pinned,
        connected: false,
        app_root: format!("smb://testnas.local/{name}"),
        username: Some(user.to_string()),
        auto_reconnect: None,
    };
    ServerSources {
        saved: vec![SavedServer {
            id: "manual-testnas".to_string(),
            protocol: ServerProtocol::Smb,
            display_name: "Testnas".to_string(),
            name_source: ServerNameSource::User,
            address: "testnas.local".to_string(),
            username: None,
            pinned: false,
            last_connected_at: None,
            auto_reconnect: None,
            places: vec![
                place("archive", "test_user_9", true),
                place("media", "test_user_2", false),
            ],
            awaiting_first_connect: false,
            saved_from_mount: false,
        }],
        hosts: vec![host("Testnas", 445)],
        smb_mounts: vec![SmbMountInfo {
            server: "testnas.local".to_string(),
            share: "archive".to_string(),
            subpath: None,
            username: Some("test_user_1".to_string()),
            port: 445,
        }],
        ..ServerSources::default()
    }
}

/// ❗ A saved share's row carries its place: connected as the LIVE mount's account while
/// mounted (❌ not the saved one), saved as its saved account otherwise, its pin, and the
/// volume id Enter, Pin, and Forget share act on. A share nobody saved carries none.
#[tokio::test]
async fn a_saved_share_carries_its_place_on_the_share_list() {
    use cmdr_fs::server_meta::ServerStatus;
    let mut shares = testnas();
    shares.dialed.insert(
        "id-testnas".to_string(),
        Ok(listed(vec![
            share("archive", None),
            share("media", None),
            share("public", None),
        ])),
    );
    let (volume, _) = volume(with_servers(shares, testnas_saved_with_shares()));

    let entries = volume
        .list_directory_for_pane(&app("smb://testnas"), None, None)
        .await
        .expect("the share list lists");
    let saved: Vec<Option<SavedShareMeta>> = entries
        .iter()
        .map(|entry| entry.share_meta.as_ref().and_then(|meta| meta.saved.clone()))
        .collect();

    assert_eq!(
        saved,
        vec![
            Some(SavedShareMeta {
                volume_id: test_volume_id("smb-testnas-archive"),
                status: ServerStatus::Connected,
                account: Some(ShareListAccount::User {
                    username: "test_user_1".to_string()
                }),
                pinned: true,
            }),
            Some(SavedShareMeta {
                volume_id: test_volume_id("smb-testnas-media"),
                status: ServerStatus::Saved,
                account: Some(ShareListAccount::User {
                    username: "test_user_2".to_string()
                }),
                pinned: false,
            }),
            None,
        ]
    );
}

/// A re-list of an open share list reads its saved facts afresh off the share cache, with
/// no dial; with nothing cached it hands nothing (the rows on screen stay).
#[test]
fn a_share_list_relists_from_the_cache_with_fresh_saved_facts() {
    let mut shares = testnas();
    shares
        .cache
        .insert("id-testnas".to_string(), listed(vec![share("media", None)]));
    let (volume, shares) = volume(with_servers(shares, testnas_saved_with_shares()));

    let entries = volume
        .cached_share_list_entries("smb://testnas")
        .expect("the cache holds the list");
    let empty = volume.cached_share_list_entries("smb://othernas");

    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]
            .share_meta
            .as_ref()
            .and_then(|meta| meta.saved.as_ref())
            .map(|saved| saved.volume_id.as_str()),
        Some("smb-testnas-media")
    );
    assert!(empty.is_none());
    assert!(volume.cached_share_list_entries("smb://").is_none());
    assert!(shares.dials().is_empty());
}

/// `(name, path, is_directory, icon_id)` per entry.
fn server_rows_of(entries: &[FileEntry]) -> Vec<(String, String, bool, String)> {
    entries
        .iter()
        .map(|entry| {
            (
                entry.name.wire().into_owned(),
                entry.path.wire().into_owned(),
                entry.is_directory,
                entry.icon_id.clone(),
            )
        })
        .collect()
}

/// ❗ `smb://` lists every known server as a folder, the same for EVERY reader (a pane,
/// ⌘R, Ask Cmdr's `list_dir`): the rows come from memory, the stores, and the mount
/// table, so there's nothing to gate. ❌ No dial and ❌ no Keychain read for any of them
/// (#324): the share cache and the one call that dials stay untouched.
#[tokio::test]
async fn the_servers_list_is_every_known_server_as_a_folder_for_every_reader() {
    let (volume, shares) = volume(with_servers(testnas(), servers()));
    let servers_list = app("smb://");

    let pane = volume
        .list_directory_for_pane(&servers_list, None, None)
        .await
        .expect("lists");
    let refresh = volume.list_directory_for_refresh(&servers_list).await.expect("lists");
    let other = volume.list_directory(&servers_list, None).await.expect("lists");

    let expected = vec![
        (
            "Testhost".to_string(),
            "sftp://test_user_1@testhost:22".to_string(),
            true,
            crate::network::servers_listing::SERVER_ICON_ID.to_string(),
        ),
        (
            "Testnas".to_string(),
            "smb://testnas".to_string(),
            true,
            crate::network::servers_listing::SMB_SERVER_ICON_ID.to_string(),
        ),
    ];
    assert_eq!(server_rows_of(&pane), expected);
    assert_eq!(server_rows_of(&refresh), expected);
    assert_eq!(server_rows_of(&other), expected);
    assert!(shares.dials().is_empty(), "listing servers dials none of them");
    assert_eq!(*shares.cache_reads.lock_ignore_poison(), 0, "nor reads a share cache");
}

/// Each row carries its server's facts for the cells, and its last use as the date.
#[tokio::test]
async fn a_server_row_carries_its_facts_and_its_last_use() {
    use cmdr_fs::server_meta::{ServerProtocol, ServerStatus};
    let (volume, _) = volume(with_servers(testnas(), servers()));

    let entries = volume.list_directory(&app("smb://"), None).await.expect("lists");

    let sftp = &entries[0];
    let meta = sftp.server_meta.as_ref().expect("a server row carries its facts");
    assert_eq!(meta.protocol, ServerProtocol::Sftp);
    assert_eq!(meta.row_id, "sftp-testhost-22-test_user_1");
    assert_eq!(meta.status, ServerStatus::Saved);
    // 2026-09-01T10:00:00Z.
    assert_eq!(sftp.modified_at, Some(1_788_256_800));
    let nearby = entries[1].server_meta.as_ref().expect("facts");
    assert_eq!(nearby.status, ServerStatus::FoundNearby);
    assert_eq!(entries[1].modified_at, None, "never used: no date");
}

/// ❗ A row's path answers `get_metadata` with that row, whatever scheme it's on (a
/// one-place server's row sits at its place), from memory: ❌ never a dial.
#[tokio::test]
async fn metadata_on_a_server_rows_path_is_that_row() {
    let (volume, shares) = volume(with_servers(testnas(), servers()));

    let sftp = volume
        .get_metadata(&app("sftp://test_user_1@testhost:22"))
        .await
        .expect("a row's path is a folder");
    let smb = volume.get_metadata(&app("smb://testnas")).await.expect("a server");

    assert_eq!(sftp.name, "Testhost");
    assert!(sftp.is_directory && sftp.server_meta.is_some());
    assert_eq!(smb.name, "Testnas");
    assert!(smb.server_meta.is_some(), "a server's share-list path is its row");
    assert!(shares.dials().is_empty());
}

/// A share list's account changing changes its server's row, so the volume says so.
#[tokio::test]
async fn a_share_list_listing_says_the_servers_rows_may_have_changed() {
    let (volume, shares) = volume(testnas());

    volume
        .list_directory_for_pane(&app("smb://testnas"), None, None)
        .await
        .expect("lists");

    assert_eq!(*shares.rows_changes.lock_ignore_poison(), 1);
}

/// A share is mounted, ❌ never listed as a path on this volume.
#[tokio::test]
async fn a_share_is_never_listed_here() {
    let (volume, shares) = volume(testnas());

    let listed = volume
        .list_directory_for_pane(&app("smb://testnas/archive"), None, None)
        .await;

    assert!(matches!(listed, Err(VolumeError::NotConnected(_))), "got {listed:?}");
    assert!(shares.dials().is_empty());
}

/// A server nothing knows by that name is no folder, and nothing is dialed for it.
#[tokio::test]
async fn an_unknown_server_is_not_found_and_never_dialed() {
    let (volume, shares) = volume(testnas());

    let listed = volume.list_directory_for_pane(&app("smb://nobody"), None, None).await;

    assert!(matches!(listed, Err(VolumeError::NotFound(_))), "got {listed:?}");
    assert!(shares.dials().is_empty());
}

/// A server that wants an account answers the typed share-list refusal, naming the
/// server, ❌ never an empty list and ❌ never a folder's `PermissionDenied`.
#[tokio::test]
async fn a_refused_listing_is_the_typed_share_list_refusal() {
    let mut shares = testnas();
    shares.dialed.insert(
        "id-testnas".to_string(),
        Err(ShareListError::AuthRequired {
            message: "guest refused".to_string(),
        }),
    );
    let (volume, _) = volume(shares);

    let listed = volume.list_directory_for_pane(&app("smb://testnas"), None, None).await;

    let Err(VolumeError::ShareListRefused(refusal)) = listed else {
        panic!("not the share-list refusal: {listed:?}");
    };
    assert_eq!(refusal.server, "Testnas");
    assert!(matches!(refusal.error, ShareListError::AuthRequired { .. }));
}

/// `auth_required` and `auth_failed` stay apart: someone who never typed a password
/// isn't told theirs is wrong.
#[tokio::test]
async fn a_rejected_account_stays_a_rejected_account() {
    let mut shares = testnas();
    shares.dialed.insert(
        "id-testnas".to_string(),
        Err(ShareListError::AuthFailed {
            message: "rejected".to_string(),
        }),
    );
    let (volume, _) = volume(shares);

    let listed = volume.list_directory_for_pane(&app("smb://testnas"), None, None).await;

    assert!(
        matches!(&listed, Err(VolumeError::ShareListRefused(refusal)) if matches!(refusal.error, ShareListError::AuthFailed { .. })),
        "got {listed:?}"
    );
}

/// The account a pane listing used is what its `listing-complete` reports, and a refusal
/// drops it (nobody is signed in any more).
#[tokio::test]
async fn the_listed_account_is_remembered_per_server() {
    let shares = testnas();
    shares.accounts.lock_ignore_poison().insert(
        "id-testnas".to_string(),
        ShareListAccount::User {
            username: "testuser".to_string(),
        },
    );
    let (volume, _) = volume(shares);
    let path = app("smb://testnas");
    assert_eq!(volume.listed_account(&path), None, "nothing listed yet");

    volume.list_directory_for_pane(&path, None, None).await.expect("lists");

    assert_eq!(
        volume.listed_account(&path),
        Some(ShareListAccount::User {
            username: "testuser".to_string()
        })
    );
    assert_eq!(
        volume.listed_account(&app("smb://")),
        None,
        "the Servers list has no account"
    );
}

/// A fresh listing nobody can name the account of (one that rode a session macOS had open)
/// drops the last listing's answer: "as guest" from before would describe a list only an
/// account could see. A cached list still says nothing and changes nothing.
#[tokio::test]
async fn a_fresh_listing_with_no_known_account_drops_the_old_one() {
    let shares = testnas();
    shares
        .accounts
        .lock_ignore_poison()
        .insert("id-testnas".to_string(), ShareListAccount::Guest);
    let (volume, shares) = volume(shares);
    let path = app("smb://testnas");
    volume.list_directory_for_pane(&path, None, None).await.expect("lists");
    assert_eq!(volume.listed_account(&path), Some(ShareListAccount::Guest));

    shares.accounts.lock_ignore_poison().clear();
    volume.list_directory_for_refresh(&path).await.expect("lists");

    assert_eq!(volume.listed_account(&path), None);
}

/// The host a share list signs in to is the one its listing resolved, by the same id: a
/// server saved without contact (discovery never lists it) included, its address's own
/// case kept in the id. Memory only: no dial, no cache read.
#[test]
fn the_share_list_host_is_the_one_its_listing_resolves() {
    let saved = crate::network::manual_servers::create_network_host("TestNAS.local", 445);
    let shares = FakeShares {
        hosts: KnownHosts {
            saved: vec![saved.clone()],
            ..KnownHosts::default()
        },
        ..FakeShares::default()
    };
    let (volume, shares) = volume(shares);

    let id_of = |path: &str| volume.share_list_host(path).map(|host| host.id);
    assert_eq!(
        id_of("smb://testnas.local").as_deref(),
        Some("manual-TestNAS-local-445")
    );
    assert_eq!(id_of("smb://testnas.local/"), Some(saved.id));
    let host = volume.share_list_host("smb://testnas.local").expect("resolves");
    assert_eq!(
        (host.name.as_str(), host.hostname.as_deref()),
        ("TestNAS.local", Some("TestNAS.local"))
    );
    assert_eq!(id_of("smb://gone-nas"), None, "nothing known goes by it");
    assert_eq!(id_of("smb://"), None, "the Servers list names no server");
    assert!(shares.dials().is_empty());
    assert_eq!(*shares.cache_reads.lock_ignore_poison(), 0);
}

/// A server saved by its Bonjour name: its row's id is the store's, but its share list
/// resolves to (and caches and notes its account under) the DISCOVERED host's id.
fn saved_by_name() -> ServerSources {
    use cmdr_fs::server_meta::ServerProtocol;
    use cmdr_saved_servers::{SavedServer, ServerNameSource};
    ServerSources {
        saved: vec![SavedServer {
            id: "manual-testnas-445".to_string(),
            protocol: ServerProtocol::Smb,
            display_name: "Testnas".to_string(),
            name_source: ServerNameSource::Fallback,
            address: "Testnas".to_string(),
            username: None,
            pinned: false,
            last_connected_at: None,
            auto_reconnect: None,
            places: Vec::new(),
            awaiting_first_connect: false,
            saved_from_mount: false,
        }],
        hosts: vec![host("Testnas", 445)],
        ..ServerSources::default()
    }
}

/// ❗ Forget drops what the server's share list signed in as and cached under EVERY host
/// its row stands for, the discovered host its share list resolves to included: keyed by
/// the row's id alone, the row read "Found nearby … as testuser" after Forget and a share
/// list reopened inside 30 s listed from the cache without asking for an account.
#[tokio::test]
async fn forgetting_a_server_drops_its_share_lists_account_and_cache_under_the_host_it_resolves_to() {
    let shares = with_servers(testnas(), saved_by_name());
    shares.accounts.lock_ignore_poison().insert(
        "id-testnas".to_string(),
        ShareListAccount::User {
            username: "testuser".to_string(),
        },
    );
    let (volume, shares) = volume(shares);
    let path = app("smb://testnas");
    volume.list_directory_for_pane(&path, None, None).await.expect("lists");
    assert!(volume.listed_account(&path).is_some(), "the sign-in is noted");

    volume.forget_server_share_lists("manual-testnas-445");

    assert_eq!(volume.listed_account(&path), None);
    let dropped = shares.dropped.lock_ignore_poison().clone();
    assert!(dropped.contains(&"id-testnas".to_string()), "dropped {dropped:?}");
    assert!(
        dropped.contains(&"manual-testnas-445".to_string()),
        "dropped {dropped:?}"
    );
    // Once the store row is gone, the host mDNS still sees reads as nobody's.
    shares.servers.lock_ignore_poison().saved.clear();
    let entries = volume.server_entries();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0].server_meta.as_ref().and_then(|meta| meta.account.clone()),
        None
    );
    assert!(shares.dials().len() == 1, "Forget dials nothing");
}

/// A server saved by IP and shown under its Bonjour twin, the twin at `10.0.0.4`.
fn saved_by_ip_with_twin() -> ServerSources {
    use cmdr_fs::server_meta::ServerProtocol;
    use cmdr_saved_servers::{SavedServer, ServerNameSource};
    ServerSources {
        saved: vec![SavedServer {
            id: "manual-10-0-0-4-445".to_string(),
            protocol: ServerProtocol::Smb,
            display_name: "10.0.0.4".to_string(),
            name_source: ServerNameSource::Fallback,
            address: "10.0.0.4".to_string(),
            username: None,
            pinned: false,
            last_connected_at: None,
            auto_reconnect: None,
            places: Vec::new(),
            awaiting_first_connect: false,
            saved_from_mount: false,
        }],
        hosts: vec![NetworkHost {
            ip_address: Some("10.0.0.4".to_string()),
            ..host("Testnas", 445)
        }],
        ..ServerSources::default()
    }
}

/// ❗ Going up from a share list opened at a Bonjour twin's path lands on the row that
/// stands for that host, found by identity: the IP-saved row lists under the IP's path,
/// so a lookup by path alone found nothing and the cursor fell to the first row.
#[test]
fn a_share_list_at_a_twins_path_lands_on_the_row_that_stands_for_that_host() {
    let mut shares = with_servers(testnas(), saved_by_ip_with_twin());
    shares.hosts.fresh = vec![NetworkHost {
        ip_address: Some("10.0.0.4".to_string()),
        ..host("Testnas", 445)
    }];
    shares.hosts.saved = vec![crate::network::manual_servers::create_network_host("10.0.0.4", 445)];
    let (volume, shares) = volume(shares);

    assert_eq!(
        volume.servers_row_path("smb://testnas").as_deref(),
        Some("smb://10.0.0.4"),
        "the twin's share list maps to the saved row"
    );
    assert_eq!(
        volume.servers_row_path("smb://10.0.0.4").as_deref(),
        Some("smb://10.0.0.4")
    );
    assert_eq!(volume.servers_row_path("smb://gone-nas"), None);
    assert_eq!(volume.servers_row_path("smb://"), None);
    assert!(shares.dials().is_empty());
}

/// A non-pane read (Ask Cmdr's `list_dir`) answers from the cache and changes no
/// account: only the person's own listing says who the pane is signed in as.
#[tokio::test]
async fn a_read_that_is_no_pane_leaves_the_account_alone() {
    let mut shares = testnas();
    shares
        .cache
        .insert("id-testnas".to_string(), listed(vec![share("public", None)]));
    let (volume, _) = volume(shares);
    let path = app("smb://testnas");

    volume.list_directory(&path, None).await.expect("cached");

    assert_eq!(volume.listed_account(&path), None);
}

/// About, a size walk, or a presence check asks `get_metadata`: memory and the cache
/// only, ❌ never a dial.
#[tokio::test]
async fn metadata_never_dials() {
    let mut shares = testnas();
    shares.cache.insert(
        "id-testnas".to_string(),
        listed(vec![share("archive", Some("Old photos"))]),
    );
    let (volume, shares) = volume(shares);

    let servers_list = volume
        .get_metadata(&app("smb://"))
        .await
        .expect("the Servers list is a folder");
    let server = volume
        .get_metadata(&app("smb://testnas"))
        .await
        .expect("a known server is a folder");
    let cached_share = volume
        .get_metadata(&app("smb://testnas/archive"))
        .await
        .expect("a cached share is a folder");
    let uncached_share = volume.get_metadata(&app("smb://testnas/other")).await;
    let inside = volume.get_metadata(&app("smb://testnas/archive/photos")).await;
    let unknown = volume.get_metadata(&app("smb://nobody")).await;

    assert!(servers_list.is_directory && server.is_directory && cached_share.is_directory);
    assert_eq!(server.name, "Testnas");
    assert_eq!(cached_share.icon_id, SHARE_ICON_ID);
    assert_eq!(
        cached_share.share_meta,
        Some(ShareMeta {
            description: Some("Old photos".to_string()),
            saved: None,
        })
    );
    assert!(
        matches!(uncached_share, Err(VolumeError::NotConnected(_))),
        "got {uncached_share:?}"
    );
    assert!(matches!(inside, Err(VolumeError::NotConnected(_))), "got {inside:?}");
    assert!(matches!(unknown, Err(VolumeError::NotFound(_))), "got {unknown:?}");
    assert!(shares.dials().is_empty());
}

/// A typed `smb://testnas/C%24` names the `C$` share; a share whose real name holds a
/// `%` (`a%41`, with no `aA` beside it) still answers by its name as written, and an
/// escape that doesn't read (`50%ZZ`) stays raw.
#[tokio::test]
async fn a_share_answers_by_its_decoded_name_else_as_typed() {
    let mut shares = testnas();
    shares.cache.insert(
        "id-testnas".to_string(),
        listed(vec![share("C$", None), share("a%41", None), share("50%ZZ", None)]),
    );
    let (volume, _) = volume(shares);

    for (path, name) in [
        ("smb://testnas/C%24", "C$"),
        ("smb://testnas/a%41", "a%41"),
        ("smb://testnas/50%ZZ", "50%ZZ"),
    ] {
        let entry = volume.get_metadata(&app(path)).await.expect(path);
        assert_eq!(entry.name, name, "{path}");
    }
}

/// ❗ Every answer a read-only, unwatched, unindexed, non-exporting volume owes. The
/// trait's defaults aren't all "no": `supports_local_fs_access` defaults to `true`,
/// which would hand `smb://<server>/<share>` to Quick Look and `std::fs` as a local path.
#[tokio::test]
async fn it_answers_as_a_read_only_unwatched_unindexed_volume() {
    let (volume, _) = volume(testnas());
    let path = &app("smb://testnas");

    let capabilities = volume.capabilities();
    assert!(!capabilities.backend_can_write);
    assert!(!capabilities.can_export);
    assert!(!capabilities.can_share_links);
    assert!(!capabilities.can_be_indexed, "no drive index arms on it");
    assert!(!capabilities.renames_can_copy);
    assert!(!capabilities.has_os_mount_fallback);
    assert!(!capabilities.can_store_xattrs);
    assert!(!volume.supports_local_fs_access());
    assert!(!volume.paths_are_os_visible());
    assert!(!volume.can_watch_listings(), "no change watch arms on it");
    assert!(volume.watch_listing(path).is_none());
    assert_eq!(
        volume.listing_watch_coverage(path),
        WatchCoverage::EveryWriter,
        "nothing writes a share list, so an unforced refresh may skip the dial"
    );
    assert!(!volume.has_trash());
    assert!(!volume.supports_streaming());
    assert!(!volume.routes_over_a_parent());
    assert!(volume.connection_state().is_none());
    assert_eq!(
        volume.root().wire(),
        "smb:///",
        "the Servers list, as the app-path grammar spells it"
    );
    assert_eq!(volume.name(), cmdr_fs::volume::SERVERS_VOLUME_NAME);
    assert!(matches!(
        volume.create_directory(&app("smb://testnas/new")).await,
        Err(VolumeError::NotSupported)
    ));
    assert!(matches!(
        volume.delete(&app("smb://testnas/archive")).await,
        Err(VolumeError::NotSupported)
    ));
}
