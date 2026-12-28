//! Which opens go through a working copy, asked at the doors the app opens files by: `open_path`, F4,
//! "Open with", and Enter on a selection. What a door asks for is caught before any session starts, so
//! no app is launched here. MCP's open tools press the frontend's own Enter and F4
//! (`entry-activation.ts`), which end at these doors.
//!
//! [`Door`] sets process-wide state (the volumes, which `default_app` asks too, and the open rules): one test per process,
//! as nextest runs them.

use std::sync::Arc;

use cmdr_fs::ignore_poison::IgnorePoison;
use cmdr_fs::testing::test_volume_id;
use cmdr_fs::volume::{InMemoryVolume, Volume, VolumeId, root_volume_id};
use cmdr_remote_edit::{Originals, SessionStore};
use tokio::sync::mpsc;

use super::super::host::Host;
use super::super::outside::Outside;
use super::super::put_back::PutBacks;
use super::super::sessions::OpenRequest;
use super::super::wire::{OpenPathOutcome, RemoteEditNotOpened};
use super::super::{RemoteEditing, Running, not_opened_of};
use super::rig::Rig;
use crate::commands::file_actions::open_in_editor_through;
use crate::file_system::default_app::OpenPathError;
use crate::file_system::open_selection::StayedClosed;
use crate::file_system::text_editor::EditorOpenOutcome;
use crate::volume_registry::get_volume_manager;

const SFTP: &str = "sftp-routing";
const ROOT: &str = "sftp://test_user_1@testnas.local:22";
const CONF: &str = "sftp://test_user_1@testnas.local:22/etc/site.conf";

/// The other servers whose files open this way: each a volume's id, its root, and a file on it.
const OTHER_SERVERS: [(&str, &str, &str); 3] = [
    (
        "webdav-routing",
        "webdav://test_user_1@testnas.local:443",
        "webdav://test_user_1@testnas.local:443/etc/site.conf",
    ),
    (
        "nfs-routing",
        "nfs://testnas.local:2049/export",
        "nfs://testnas.local:2049/export/etc/site.conf",
    ),
    (
        "s3-routing",
        "s3://12345678@testnas.local:443/bucket",
        "s3://12345678@testnas.local:443/bucket/etc/site.conf",
    ),
];

/// Every place no other app reaches by path that has no working copies: each a volume's id and a file on it.
/// MTP is here for a camera that takes no renames.
const ELSEWHERE: [(&str, &str); 1] = [("mtp-routing", "mtp://12345678/65537/notes.txt")];

struct Door {
    asked: mpsc::UnboundedReceiver<OpenRequest>,
    editing: Arc<RemoteEditing>,
    rig: Rig,
}

impl Door {
    async fn new() -> Self {
        crate::host_wiring::file_tools::connect();
        let volumes = get_volume_manager();
        let server = InMemoryVolume::new("testnas").with_root(ROOT).with_working_copies();
        volumes.register(&test_volume_id(SFTP), Arc::new(server) as Arc<dyn Volume>);
        for (id, root, _) in OTHER_SERVERS {
            let server = InMemoryVolume::new(id).with_root(root).with_working_copies();
            volumes.register(&test_volume_id(id), Arc::new(server) as Arc<dyn Volume>);
        }
        for (id, _) in ELSEWHERE {
            volumes.register(
                &test_volume_id(id),
                Arc::new(InMemoryVolume::new(id)) as Arc<dyn Volume>,
            );
        }
        let rig = Rig::new().await;
        let (again, asked) = mpsc::unbounded_channel();
        let host = Host::new(
            Arc::clone(&rig.world) as Arc<dyn Outside>,
            SessionStore::new(rig.dir.join("door")).expect("a store"),
            Originals::new(rig.dir.join("door-originals")),
            again,
        );
        let running = Running {
            host,
            unseen: Arc::default(),
            put_backs: PutBacks::default(),
        };
        let editing = Arc::new(RemoteEditing {
            volumes,
            running: Some(running),
        });
        Self { asked, editing, rig }
    }

    /// What was asked for since the last look: volume, path, and whether the list shows it right away.
    fn asked(&mut self) -> Vec<(String, String, bool)> {
        std::iter::from_fn(|| self.asked.try_recv().ok())
            .map(|request| {
                let path = request.path.wire().into_owned();
                (request.volume_id.to_string(), path, request.listed)
            })
            .collect()
    }
}

fn sftp() -> Option<VolumeId> {
    Some(test_volume_id(SFTP))
}

fn row(path: &str, listed: bool) -> (String, String, bool) {
    (SFTP.to_owned(), path.to_owned(), listed)
}

fn at(name: &str) -> String {
    format!("{ROOT}/etc/{name}")
}

#[tokio::test]
async fn enter_and_f4_on_a_servers_file_ask_for_a_working_copy() {
    let mut door = Door::new().await;
    let opened = door.editing.open_path(CONF.to_owned(), sftp(), false).await;
    assert_eq!(opened, Ok(OpenPathOutcome::WorkingCopyOnItsWay));
    assert_eq!(door.asked(), [row(CONF, false)], "shown from its first save");

    let report = open_in_editor_through(&door.editing, CONF.to_owned(), "system".to_owned(), true, false, sftp()).await;
    let report = report.expect("on its way");
    assert_eq!(report.outcome, EditorOpenOutcome::WorkingCopyOnItsWay);
    assert_eq!(door.asked(), [row(CONF, true)], "shown right away");
}

/// By its volume, and from search results, which know a file by its path alone.
#[tokio::test]
async fn a_file_on_any_server_asks_for_a_working_copy() {
    let mut door = Door::new().await;
    for (volume, _, path) in OTHER_SERVERS {
        let opened = door
            .editing
            .open_path(path.to_owned(), Some(test_volume_id(volume)), false)
            .await;
        assert_eq!(opened, Ok(OpenPathOutcome::WorkingCopyOnItsWay), "{path}");
        assert_eq!(door.asked(), [(volume.to_owned(), path.to_owned(), false)]);
        let found = door.editing.server_file_at(path).map(|file| file.volume_id.to_string());
        assert_eq!(found.as_deref(), Some(volume), "{path}");
        let in_a_zip = path.replace("site.conf", "site.zip/index.html");
        let found = door
            .editing
            .server_file(Some(&test_volume_id(volume)), &in_a_zip)
            .map(|file| file.is_in_a_zip());
        assert_eq!(found, Some(true), "{in_a_zip}");
    }
}

#[tokio::test]
async fn places_without_working_copies_answer_as_before() {
    let mut door = Door::new().await;
    for (volume, path) in ELSEWHERE {
        for ignore_rules in [false, true] {
            let opened = door
                .editing
                .open_path(path.to_owned(), Some(test_volume_id(volume)), ignore_rules)
                .await;
            assert_eq!(opened, Err(OpenPathError::NotOnThisMac), "{path}");
        }
        assert!(door.editing.server_file_at(path).is_none(), "{path}");
    }
    // Inside an archive Cmdr can't write, or one inside another archive: nothing could go back.
    for inside in [
        "site.tar.gz/index.html",
        "site.7z/a.txt",
        "site.zip/more.zip/a.txt",
        "a.zip/b.tar/c.txt",
    ] {
        let opened = door.editing.open_path(at(inside), sftp(), false).await;
        assert_eq!(opened, Err(OpenPathError::NotOnThisMac), "{inside}");
    }
    // A zip on a place that has no working copies, or in what the `.git` portal serves.
    for (volume, path) in [
        (ELSEWHERE[0].0, "mtp://12345678/65537/site.zip/index.html"),
        ("root", "/projects/demo/.git/branches/main/site.zip/index.html"),
    ] {
        assert!(
            door.editing.server_file(Some(&test_volume_id(volume)), path).is_none(),
            "{path}"
        );
    }
    // What the `.git` portal serves is no file on any disk, and a row here needs no copy.
    for path in ["/projects/demo/.git/branches/main/notes.txt", "/etc/hosts"] {
        assert!(
            door.editing.server_file(Some(&root_volume_id()), path).is_none(),
            "{path}"
        );
        assert!(door.editing.server_file(None, path).is_none(), "{path}");
        assert!(door.editing.server_file_at(path).is_none(), "{path}");
    }
    assert_eq!(door.asked(), []);
}

/// On the server, and on the local disk, whose own files need no copy. The zip file itself is one file.
#[tokio::test]
async fn a_file_inside_a_zip_opens_through_a_working_copy() {
    let mut door = Door::new().await;
    let inside = at("site.zip/www/index.html");
    assert_eq!(
        door.editing.open_path(inside.clone(), sftp(), false).await,
        Ok(OpenPathOutcome::WorkingCopyOnItsWay)
    );
    assert_eq!(door.asked(), [row(&inside, false)]);
    assert!(
        door.editing
            .server_file(Some(&test_volume_id(SFTP)), &at("site.zip"))
            .is_some()
    );

    let volumes = get_volume_manager();
    let disk = InMemoryVolume::new("disk").with_local_fs_access();
    volumes.register(&test_volume_id("disk-routing"), Arc::new(disk) as Arc<dyn Volume>);
    let is_in_a_zip = |path: &str| {
        door.editing
            .server_file(Some(&test_volume_id("disk-routing")), path)
            .map(|file| file.is_in_a_zip())
    };
    for path in [
        "/docs/a.zip/b.txt",
        "/docs/letter.docx/word/document.xml",
        "/docs/a.zip/letter.docx",
    ] {
        assert_eq!(is_in_a_zip(path), Some(true), "{path}");
    }
    for path in ["/docs/a.zip", "/docs/letter.docx", "/docs/b.txt"] {
        assert_eq!(is_in_a_zip(path), None, "{path}");
    }
}

#[tokio::test]
async fn a_search_result_is_found_on_the_deepest_server_that_holds_it() {
    let door = Door::new().await;
    let deeper = InMemoryVolume::new("etc")
        .with_root(format!("{ROOT}/etc"))
        .with_working_copies();
    get_volume_manager().register(&test_volume_id("sftp-deeper"), Arc::new(deeper) as Arc<dyn Volume>);
    let volume_of = |path: &str| door.editing.server_file_at(path).map(|file| file.volume_id.to_string());
    assert_eq!(volume_of(CONF).as_deref(), Some("sftp-deeper"));
    assert_eq!(volume_of(&format!("{ROOT}/srv/a.txt")).as_deref(), Some(SFTP));
}

#[tokio::test]
async fn a_selection_of_a_servers_files_opens_each_one() {
    let mut door = Door::new().await;
    let files: Vec<String> = ["a.txt", "b.txt", "c.pdf"].map(at).to_vec();
    let report = door.editing.open_selection(files.clone(), sftp()).await;
    assert_eq!((report.opened, report.stayed_closed), (3, Vec::new()));
    let wanted: Vec<_> = files.iter().map(|path| row(path, false)).collect();
    assert_eq!(door.asked(), wanted);
}

/// A search-results pane's volume is the snapshot, which the backend has no volume for.
#[tokio::test]
async fn a_mixed_selection_opens_what_it_can_and_names_the_rest_in_order() {
    let mut door = Door::new().await;
    let phone = ELSEWHERE[0].1.to_owned();
    // This OS's own kind of path: a Windows host has no `/gone.txt` to miss.
    let gone = crate::app_text::of_native(&door.rig.dir.join("gone.txt")).expect("a path");
    let files = vec![phone.clone(), at("a.txt"), gone.clone(), at("b.txt")];
    let report = door
        .editing
        .open_selection(files, Some(test_volume_id("search-results")))
        .await;
    assert_eq!(report.opened, 2);
    let closed: Vec<_> = report.stayed_closed.into_iter().map(|c| (c.path, c.reason)).collect();
    assert_eq!(
        closed,
        [(phone, StayedClosed::NotOnThisMac), (gone, StayedClosed::Gone)]
    );
    assert_eq!(door.asked(), [row(&at("a.txt"), false), row(&at("b.txt"), false)]);
}

#[test]
fn a_program_in_a_selection_is_named_as_one() {
    assert_eq!(
        not_opened_of(StayedClosed::RunsWhenOpened),
        RemoteEditNotOpened::RunsWhenOpened
    );
    let error = OpenPathError::NotOpened { exit_code: None };
    assert_eq!(not_opened_of(StayedClosed::NoApp), RemoteEditNotOpened::App { error });
}

#[tokio::test]
async fn one_server_sends_a_few_files_at_once_and_doesnt_hold_up_another() {
    let rig = Rig::new().await;
    let turns = rig.host.download_turns(&test_volume_id(SFTP));
    let taken = turns.clone().try_acquire_many_owned(4).expect("four at once");
    assert!(rig.host.download_turns(&test_volume_id(SFTP)).try_acquire().is_err());
    assert!(
        rig.host
            .download_turns(&test_volume_id("another"))
            .try_acquire()
            .is_ok()
    );
    drop(taken);
}

/// A download waiting for its turn cancels like a running one.
#[tokio::test]
async fn a_file_waiting_for_its_turn_can_be_canceled() {
    let rig = Rig::new().await;
    let turns = rig.host.download_turns(&super::rig::server_id());
    let _taken = turns.acquire_many_owned(4).await.expect("every turn");
    let handed = rig.ask(false).await;
    rig.until("it waits", |rig| rig.row().is_some()).await;
    super::act(&rig, super::Action::Stop(super::StopHow::TrashEdit));
    rig.until("nothing is left", |rig| {
        rig.row().is_none() && rig.session_folders() == 0
    })
    .await;
    assert!(handed.lock_ignore_poison().is_empty());
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod open_with {
    use cmdr_fs::app_path::{AppPathBuf, PathArithmetic as _};
    use cmdr_listing::testing::{TestListing, TestListingGuard};

    use super::*;
    use crate::menu::open_with::{Launch, OpenWithTarget, launch_with, rows_for_apps, server_files};
    use tauri::Manager as _;

    fn listing(entries: &[(&str, bool)]) -> TestListingGuard {
        let entries = entries
            .iter()
            .map(|(name, is_folder)| {
                let path = AppPathBuf::from_wire(&at(name)).expect("a path");
                let name = path.file_name().expect("a name").to_owned();
                cmdr_fs::entry::FileEntry::new(name, path, *is_folder, false)
            })
            .collect();
        TestListing::new()
            .volume(SFTP)
            .path(format!("{ROOT}/etc"))
            .entries(entries)
            .insert(crate::listing_host::listings(), "remote-edit-routing")
    }

    #[tokio::test]
    async fn a_pick_asks_for_a_copy_of_each_file_and_no_folder() {
        let mut door = Door::new().await;
        let app = tauri::test::mock_app();
        app.manage(Arc::clone(&door.editing));
        let listing = listing(&[("a.txt", false), ("conf.d", true), ("b.txt", false)]);
        let target = OpenWithTarget::app("/Applications/No Such App 12345678.app".into());
        let rows = [at("a.txt"), at("conf.d"), at("b.txt")];
        let launch = launch_with(app.handle(), &rows, target, Some(listing.id()));
        assert_eq!(launch, Launch::AfterCopy);
        assert_eq!(door.asked(), [row(&at("a.txt"), false), row(&at("b.txt"), false)]);
    }

    /// The menu asks which apps open a server's file by its name alone.
    #[tokio::test]
    async fn the_app_list_asks_by_the_files_names() {
        let door = Door::new().await;
        let listing = listing(&[("a.txt", false), ("conf.d", true)]);
        let rows = [
            at("a.txt"),
            at("conf.d"),
            at("site.zip/inside.txt"),
            at("site.tar/inside.txt"),
        ];
        let files = server_files(
            &door.editing,
            crate::listing_host::listings(),
            &rows,
            Some(listing.id()),
        );
        let names: Vec<String> = files.iter().map(|file| file.name()).collect();
        assert_eq!(names, ["a.txt", "inside.txt"]);
        assert!(server_files(&door.editing, crate::listing_host::listings(), &rows, None).is_empty());
    }

    /// Both "Open with" menus ask for a server's files by name, and offer nothing once a folder is
    /// among them: no app could be handed it.
    #[tokio::test]
    async fn a_menu_asks_by_name_for_a_servers_files_and_offers_nothing_beside_a_folder() {
        let door = Door::new().await;
        let listing = listing(&[("a.txt", false), ("conf.d", true)]);
        let split = |rows: &[String]| {
            let listings = crate::listing_host::listings();
            rows_for_apps(Some(&door.editing), listings, rows, Some(listing.id()), None)
        };
        let file = split(&[at("a.txt")]);
        assert_eq!(file.server_file_names, ["a.txt"]);
        assert!(file.native.is_empty() && !file.hold_a_folder_only_cmdr_reads);
        assert!(split(&[at("a.txt"), at("conf.d")]).hold_a_folder_only_cmdr_reads);
    }

    /// A folder in an archive on this disk, told by the listing or by whoever knows the row.
    #[tokio::test]
    async fn a_folder_in_an_archive_here_is_offered_to_no_app() {
        let door = Door::new().await;
        // allowed-fixed-temp-dir: only an absolute prefix for a pure path check; nothing is written.
        let row = std::env::temp_dir().join("test_user_1/bundle.zip/docs");
        let row = cmdr_fs::testing::app_path_of_native(&row).wire().into_owned();
        let split = |is_folder| {
            let listings = crate::listing_host::listings();
            let known = Some((row.as_str(), is_folder));
            rows_for_apps(Some(&door.editing), listings, std::slice::from_ref(&row), None, known)
        };
        assert!(split(true).hold_a_folder_only_cmdr_reads);
        assert!(!split(false).hold_a_folder_only_cmdr_reads);
    }
}

/// Cmdr's open rules are macOS's.
#[cfg(target_os = "macos")]
mod rules {
    use super::*;
    use crate::file_system::open_rules::rules::save_rule;
    use crate::file_system::open_rules::{OPEN_RULES, OpenRule, RuleApp};
    use crate::file_system::text_editor::OpenInEditorError;

    /// A rule for `.conf` whose app is on no Mac.
    fn missing_app() {
        let app = RuleApp {
            bundle_id: Some("com.example.no-such-app-12345678".to_owned()),
            path: "/Applications/No Such App 12345678.app".into(),
            display_name: "No Such App".to_owned(),
        };
        let rule = OpenRule {
            extensions: vec!["conf".to_owned()],
            open: Some(app.clone()),
            view: None,
            edit: Some(app),
        };
        OPEN_RULES
            .edit("a test", |rules| save_rule(rules, None, rule))
            .expect("saved");
    }

    fn names() -> (String, String) {
        ("conf".to_owned(), "No Such App".to_owned())
    }

    #[tokio::test]
    async fn a_rules_missing_app_is_said_before_anything_is_fetched() {
        let mut door = Door::new().await;
        missing_app();
        let (extension, app_name) = names();
        let opened = door.editing.open_path(CONF.to_owned(), sftp(), false).await;
        assert_eq!(opened, Err(OpenPathError::RuleAppMissing { extension, app_name }));
        let (extension, app_name) = names();
        let edited = open_in_editor_through(
            &door.editing,
            CONF.to_owned(),
            "system".to_owned(),
            false,
            false,
            sftp(),
        )
        .await;
        assert_eq!(edited, Err(OpenInEditorError::RuleAppMissing { extension, app_name }));
        assert_eq!(door.asked(), []);

        // The toast's way past the rule.
        let opened = door.editing.open_path(CONF.to_owned(), sftp(), true).await;
        assert_eq!(opened, Ok(OpenPathOutcome::WorkingCopyOnItsWay));
        let edited =
            open_in_editor_through(&door.editing, CONF.to_owned(), "system".to_owned(), false, true, sftp()).await;
        assert!(edited.is_ok());
        assert_eq!(door.asked(), [row(CONF, false), row(CONF, true)]);
    }

    #[tokio::test]
    async fn a_selection_names_the_file_whose_rules_app_is_gone() {
        let mut door = Door::new().await;
        missing_app();
        let report = door
            .editing
            .open_selection(vec![CONF.to_owned(), at("a.txt")], sftp())
            .await;
        let (extension, app_name) = names();
        assert_eq!(report.opened, 1);
        assert_eq!(report.stayed_closed.len(), 1);
        assert_eq!(report.stayed_closed[0].path, CONF);
        assert_eq!(
            report.stayed_closed[0].reason,
            StayedClosed::RuleAppMissing { extension, app_name }
        );
        assert_eq!(door.asked(), [row(&at("a.txt"), false)]);
    }
}
