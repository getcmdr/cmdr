//! `live_server_edit`'s cells: what an edit to a connected place asks the
//! server, what it refuses, and what installing it changes.
//!
//! Protocol-free, like the module: `InMemoryVolume` stands in for the server,
//! keyed by app paths the way a real remote volume spells them. The Docker cells
//! that run the same flow over a real session are in `sftp_volume_wiring_test.rs`
//! and `webdav_volume_wiring_test.rs`.

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use super::{AcceptedEdit, ConnectedPlace, PlaceEdit, check};
use crate::network::from_app::FromApp;
use crate::network::live_volumes::EditedRoot;
use crate::network::testing::{OwnNetwork, Said};
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, Volume, VolumeError};
use cmdr_saved_servers::server_fields::SavedServerOutcome;
use cmdr_volumes::VolumeManager;

const PREFIX: &str = "sftp://test_user_1@testnas.local:22";

/// Roomy for an in-memory stat on a loaded machine.
const BUDGET: Duration = Duration::from_secs(2);

/// Short, for the cells where asking the server at all would be the bug: a stat
/// on a hanging session comes back `Unreachable` fast instead of passing.
const NO_TIME: Duration = Duration::from_millis(50);

fn app(remote: &str) -> String {
    format!("{PREFIX}{remote}")
}

/// `text` as the canonical app path it is, so a typo can't test another path.
fn canonical(text: &str) -> &AppPath {
    AppPath::from_normalized(text).unwrap_or_else(|why| panic!("{text:?} is no canonical app path: {why}"))
}

fn leaf(remote: &str) -> String {
    Path::new(remote)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// A server holding `/srv/data` with `tmp/` and `photos/` folders and a
/// `notes.txt` file, as a volume rooted at the server-side `root` sees it.
fn server_at(name: &str, root: &str) -> Arc<dyn Volume> {
    let dir = |remote: &str| FileEntry::test_row(leaf(remote), app(remote), true, false);
    Arc::new(
        InMemoryVolume::with_entries(
            name,
            vec![
                dir("/srv/data"),
                dir("/srv/data/tmp"),
                dir("/srv/data/photos"),
                FileEntry::test_row(leaf("/srv/data/notes.txt"), app("/srv/data/notes.txt"), false, false),
            ],
        )
        .with_root(app(root)),
    )
}

/// How the wiring builds a successor, over the same server.
fn over_the_same_server(name: &str, root: &Path) -> Arc<dyn Volume> {
    server_at(name, &root.to_string_lossy())
}

/// A volume whose session is gone: every stat answers `DeviceDisconnected`, or
/// never answers at all.
struct DeadSession {
    name: String,
    root: AppPathBuf,
    hangs: bool,
}

fn dead_session(name: &str, root: &str, hangs: bool) -> Arc<dyn Volume> {
    Arc::new(DeadSession {
        name: name.to_string(),
        root: canonical(&app(root)).to_owned(),
        hangs,
    })
}

impl Volume for DeadSession {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        &self.name
    }

    fn root(&self) -> &AppPath {
        &self.root
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn list_directory<'a>(
        &'a self,
        _path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::DeviceDisconnected("dead".into())) })
    }

    fn get_metadata<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async { Err(VolumeError::DeviceDisconnected("dead".into())) })
    }

    fn exists<'a>(&'a self, _path: &'a AppPath) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { false })
    }

    fn is_directory<'a>(
        &'a self,
        _path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<bool, VolumeError>> + Send + 'a>> {
        let hangs = self.hangs;
        Box::pin(async move {
            if hangs {
                std::future::pending::<()>().await;
            }
            Err(VolumeError::DeviceDisconnected("dead".into()))
        })
    }
}

fn place(id: &str, live: &Arc<dyn Volume>, saved_start_folder: Option<&str>) -> ConnectedPlace {
    ConnectedPlace {
        volume_id: cmdr_fs::testing::test_volume_id(id),
        live: Arc::clone(live),
        app_prefix: PREFIX.to_string(),
        saved_start_folder: saved_start_folder.map(str::to_string),
        home: None,
    }
}

fn registered(own: &FromApp, id: &str, live: &Arc<dyn Volume>) -> &'static VolumeManager {
    own.live
        .registry
        .register(&cmdr_fs::testing::test_volume_id(id), Arc::clone(live));
    own.live.registry
}

/// Every root or landing the panes were told moved.
fn roots_edited(own: &OwnNetwork) -> Vec<EditedRoot> {
    own.news
        .said()
        .into_iter()
        .filter_map(|said| match said {
            Said::RootEdited(edited) => Some(edited),
            _ => None,
        })
        .collect()
}

fn refusal(outcome: Result<AcceptedEdit, SavedServerOutcome>) -> Option<SavedServerOutcome> {
    outcome.err()
}

// ── Accepted ─────────────────────────────────────────────────────────

/// The reported bug's own shape: a place connected at `/srv/data/tmp` widened to
/// `/srv/data`. The live registry serves the wider root, the switcher is asked
/// to republish, and the panes hear where the root and the landing went.
#[tokio::test]
async fn a_wider_root_the_server_has_is_installed_and_announced() {
    let id = "live-edit-wider-root";
    let live = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET)
        .await
        .unwrap_or_else(|refusal| panic!("the server has /srv/data, refused with {refusal:?}"));
    accepted.install(&own.live);

    let installed = manager.get(id).expect("still registered");
    assert_eq!(installed.root(), canonical(&app("/srv/data")));
    assert!(
        own.news.said().contains(&Said::VolumesChanged),
        "the switcher hears about the new root"
    );
    assert_eq!(
        roots_edited(&own),
        vec![EditedRoot {
            volume_id: id.to_string(),
            old_root: app("/srv/data/tmp"),
            new_root: app("/srv/data"),
            old_landing: app("/srv/data/tmp"),
            new_landing: app("/srv/data"),
        }]
    );
}

/// A rename moves no folder, so ❗ nothing is asked of the server: the session
/// here never answers, and a stat would come back `Unreachable`.
#[tokio::test]
async fn a_rename_alone_swaps_the_instance_without_asking_the_server() {
    let id = "live-edit-rename";
    let live = dead_session("test_user_1@testnas.local", "/srv/data", true);
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "Testnas",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(
        &place(id, &live, None),
        &edit,
        |name: &str, root: &Path| dead_session(name, &root.to_string_lossy(), true),
        NO_TIME,
    )
    .await
    .unwrap_or_else(|refusal| panic!("a rename needs no folder confirmed, refused with {refusal:?}"));
    accepted.install(&own.live);

    let installed = manager.get(id).expect("still registered");
    assert_eq!(installed.name(), "Testnas");
    assert_eq!(installed.root(), canonical(&app("/srv/data")));
    assert!(roots_edited(&own).is_empty(), "neither the root nor the landing moved");
}

/// ❗ An edit that moves neither the root nor the landing asks the server
/// NOTHING and installs nothing, even with a start folder set. The
/// "reconnect automatically" switch is edited through this same save, and it's
/// most needed exactly when the session is down.
#[tokio::test]
async fn an_edit_that_moves_no_folder_asks_the_server_nothing() {
    let id = "live-edit-switch-only";
    let live = dead_session("test_user_1@testnas.local", "/srv/data", true);
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: Some("/srv/data/photos"),
    };

    let accepted = check(
        &place(id, &live, Some("/srv/data/photos")),
        &edit,
        |_: &str, _: &Path| panic!("nothing moved, so no successor is built"),
        NO_TIME,
    )
    .await
    .unwrap_or_else(|refusal| panic!("nothing needed confirming, refused with {refusal:?}"));
    accepted.install(&own.live);

    assert!(Arc::ptr_eq(&manager.get(id).expect("still registered"), &live));
    assert!(roots_edited(&own).is_empty());
}

/// A new start folder moves the landing and keeps the instance: the root is
/// the same, so the registry has nothing to swap.
#[tokio::test]
async fn a_start_folder_alone_moves_the_landing_and_keeps_the_instance() {
    let id = "live-edit-start-folder";
    let live = server_at("test_user_1@testnas.local", "/srv/data");
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: Some("/srv/data/photos"),
    };

    let accepted = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET)
        .await
        .unwrap_or_else(|refusal| panic!("the server has photos/, refused with {refusal:?}"));
    accepted.install(&own.live);

    assert!(Arc::ptr_eq(&manager.get(id).expect("still registered"), &live));
    assert_eq!(
        roots_edited(&own),
        vec![EditedRoot {
            volume_id: id.to_string(),
            old_root: app("/srv/data"),
            new_root: app("/srv/data"),
            old_landing: app("/srv/data"),
            new_landing: app("/srv/data/photos"),
        }]
    );
}

/// On SFTP a place with no start folder lands in the account's home, so clearing one moves
/// the landing there, and a root that doesn't hold home lands on itself.
#[tokio::test]
async fn with_a_home_folder_no_start_folder_lands_there() {
    let live = server_at("Testnas", "/srv/data");
    let place = ConnectedPlace {
        home: Some("/srv/data/photos".to_string()),
        ..place("sftp-edit-home", &live, Some("/srv/data/tmp"))
    };
    for (root, landing) in [("/srv/data", "/srv/data/photos"), ("/srv/data/tmp", "/srv/data/tmp")] {
        let edit = PlaceEdit {
            label: "Testnas",
            remote_root: root,
            start_folder: None,
        };
        let accepted = check(&place, &edit, over_the_same_server, BUDGET)
            .await
            .expect("accepted");
        let change = accepted.root_changed.expect("the landing moved");
        assert_eq!(change.old_landing, app("/srv/data/tmp"));
        assert_eq!(change.new_landing, app(landing));
    }
}

/// The old landing is the saved start folder, and clearing it lands the place
/// back on its root.
#[tokio::test]
async fn clearing_the_start_folder_lands_on_the_root() {
    let id = "live-edit-clear-start-folder";
    let live = server_at("test_user_1@testnas.local", "/srv/data");
    let own = OwnNetwork::new();
    registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(
        &place(id, &live, Some("/srv/data/photos")),
        &edit,
        over_the_same_server,
        BUDGET,
    )
    .await
    .unwrap_or_else(|refusal| panic!("clearing asks nothing of the server, refused with {refusal:?}"));
    accepted.install(&own.live);

    let changes = roots_edited(&own);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].old_landing, app("/srv/data/photos"));
    assert_eq!(changes[0].new_landing, app("/srv/data"));
}

/// A saved start folder the LIVE root doesn't hold (the store and the session
/// drifted apart) can't have been where the place landed, so the old landing is
/// the old root.
#[tokio::test]
async fn a_saved_start_folder_outside_the_live_root_isnt_the_old_landing() {
    let id = "live-edit-drifted-start-folder";
    let live = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    let own = OwnNetwork::new();
    registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(
        &place(id, &live, Some("/srv/data/photos")),
        &edit,
        over_the_same_server,
        BUDGET,
    )
    .await
    .unwrap_or_else(|refusal| panic!("the server has /srv/data, refused with {refusal:?}"));
    accepted.install(&own.live);

    let changes = roots_edited(&own);
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].old_landing, app("/srv/data/tmp"));
}

/// A place that disconnected between the check and the install has no live
/// root to move: the store already holds the edit, and nothing is announced.
#[tokio::test]
async fn a_place_that_disconnected_before_the_install_announces_nothing() {
    let id = "live-edit-gone-before-install";
    let live = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET)
        .await
        .unwrap_or_else(|refusal| panic!("the server has /srv/data, refused with {refusal:?}"));
    manager.unregister(id);
    accepted.install(&own.live);

    assert!(manager.get(id).is_none(), "an install never registers a place");
    assert!(roots_edited(&own).is_empty());
}

/// ❗ A place that disconnected and reconnected while the check ran is served by
/// a FRESH instance over a new connection. The successor was built over the
/// old, closed one, so swapping it in would leave the place answering
/// `DeviceDisconnected` for good: the fresh instance stays, and nothing is
/// announced. The store holds the edit, and the next connect dials it.
#[tokio::test]
async fn a_place_that_reconnected_before_the_install_keeps_its_fresh_connection() {
    let id = "live-edit-reconnected-before-install";
    let live = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let accepted = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET)
        .await
        .unwrap_or_else(|refusal| panic!("the server has /srv/data, refused with {refusal:?}"));
    let fresh = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    manager.register(&cmdr_fs::testing::test_volume_id(id), Arc::clone(&fresh));
    accepted.install(&own.live);

    assert!(
        Arc::ptr_eq(&manager.get(id).expect("still registered"), &fresh),
        "the reconnected instance keeps serving the place"
    );
    assert!(roots_edited(&own).is_empty());
}

// ── Refused, and nothing moves ───────────────────────────────────────

/// ❗ The live session is asked BEFORE anything moves: a root the server
/// doesn't have is refused, and the registry and the panes keep what they had.
#[tokio::test]
async fn a_root_the_server_doesnt_have_is_refused_and_nothing_moves() {
    let id = "live-edit-missing-root";
    let live = server_at("test_user_1@testnas.local", "/srv/data/tmp");
    let own = OwnNetwork::new();
    let manager = registered(&own, id, &live);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/elsewhere",
        start_folder: None,
    };

    let outcome = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET).await;

    assert_eq!(refusal(outcome), Some(SavedServerOutcome::RootNotFound));
    assert!(Arc::ptr_eq(&manager.get(id).expect("still registered"), &live));
    assert!(roots_edited(&own).is_empty());
}

/// A root that names a file is no root.
#[tokio::test]
async fn a_root_that_is_a_file_is_refused() {
    let id = "live-edit-file-root";
    let live = server_at("test_user_1@testnas.local", "/srv/data");
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data/notes.txt",
        start_folder: None,
    };

    let outcome = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET).await;

    assert_eq!(refusal(outcome), Some(SavedServerOutcome::RootNotFound));
}

#[tokio::test]
async fn a_start_folder_the_server_doesnt_have_is_refused() {
    let id = "live-edit-missing-start-folder";
    let live = server_at("test_user_1@testnas.local", "/srv/data");
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: Some("/srv/data/gone"),
    };

    let outcome = check(&place(id, &live, None), &edit, over_the_same_server, BUDGET).await;

    assert_eq!(refusal(outcome), Some(SavedServerOutcome::StartFolderNotFound));
}

/// A dropped session can confirm nothing, so the edit is refused as
/// `Unreachable` rather than saved unchecked.
#[tokio::test]
async fn a_session_that_dropped_confirms_nothing() {
    let id = "live-edit-dropped-session";
    let live = dead_session("test_user_1@testnas.local", "/srv/data/tmp", false);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let outcome = check(
        &place(id, &live, None),
        &edit,
        |name: &str, root: &Path| dead_session(name, &root.to_string_lossy(), false),
        BUDGET,
    )
    .await;

    assert_eq!(refusal(outcome), Some(SavedServerOutcome::Unreachable));
}

/// A session that never answers runs out of the budget instead of holding the
/// Save button forever.
#[tokio::test]
async fn a_session_that_never_answers_runs_out_of_budget() {
    let id = "live-edit-silent-session";
    let live = dead_session("test_user_1@testnas.local", "/srv/data/tmp", true);
    let edit = PlaceEdit {
        label: "test_user_1@testnas.local",
        remote_root: "/srv/data",
        start_folder: None,
    };

    let outcome = tokio::time::timeout(
        Duration::from_secs(10),
        check(
            &place(id, &live, None),
            &edit,
            |name: &str, root: &Path| dead_session(name, &root.to_string_lossy(), true),
            NO_TIME,
        ),
    )
    .await
    .expect("the check honors its budget");

    assert_eq!(refusal(outcome), Some(SavedServerOutcome::Unreachable));
}
