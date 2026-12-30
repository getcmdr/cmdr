//! What the ranking is handed: the visits of the drives a person can go to, and a look at the
//! boot disk alone. The order is `cmdr_fs::go_to_name`'s own table.

use std::fs;
use std::path::Path;

use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::test_volume_id;
use cmdr_listing::testing::TestListing;

use super::*;
use crate::listing_host::listings;
use crate::test_support::{TestDir, native_app_path};

const BOOT_ROOT: &str = if cfg!(windows) { "C:/" } else { "/" };
const SHARE_ROOT: &str = if cfg!(windows) {
    "//testnas/photos/"
} else {
    "/Volumes/photos"
};
const GONE_SHARE_ROOT: &str = if cfg!(windows) {
    "//testnas/gone/"
} else {
    "/Volumes/gone"
};

fn drive(id: &str, root: &str, reachable: bool) -> Drive {
    Drive {
        id: test_volume_id(id),
        root: AppPathBuf::from_wire(root).expect("a root"),
        reachable,
        lists_shares: false,
    }
}

fn under(root: &str, rest: &str) -> String {
    format!("{}/{rest}", root.trim_end_matches('/'))
}

fn store_with(dir: &Path, visits: &[(&str, &str, u32)]) -> Arc<VisitStore> {
    let store = Arc::new(VisitStore::new(dir));
    for (id, path, count) in visits {
        for at in 0..*count {
            let _asked = store.note(&test_volume_id(id), path, u64::from(at));
        }
    }
    store.save().expect("visits");
    store
}

fn asked(input: &str) -> Asked {
    Asked {
        input: input.into(),
        base_dir: under(BOOT_ROOT, "nowhere"),
        named_here: None,
        pane: None,
        places: Vec::new(),
        recents: Vec::new(),
    }
}

fn recent(path: String) -> RecentPathEntry {
    RecentPathEntry {
        id: path.clone(),
        timestamp: 1,
        path,
        is_file: false,
    }
}

fn paths(found: &FoundPlaces) -> Vec<&str> {
    found.rows.iter().map(|row| row.path.as_str()).collect()
}

/// Kept as each drive's own index path, shown as the app path. A drive that's away can't be
/// gone to.
#[tokio::test]
async fn connected_drives_offer_their_visited_folders_as_app_paths() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(
        dir.path(),
        &[("share", "/lantern trip", 3), ("away", "/lantern away", 9)],
    );
    let drives = vec![drive("share", SHARE_ROOT, true), drive("away", GONE_SHARE_ROOT, false)];

    let found = find_over(
        Some(store),
        drives,
        listings().clone(),
        Duration::from_secs(30),
        asked("lantern"),
    )
    .await;

    assert_eq!(paths(&found), [under(SHARE_ROOT, "lantern trip")]);
    assert!(!found.visits_pending);
}

/// The recent and the current folder's own are there at once; "nothing matches" isn't known yet.
#[tokio::test]
async fn an_answer_that_could_not_wait_for_the_visits_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(dir.path(), &[("share", "/7", 3)]);
    let recents = (1..=7)
        .map(|n| recent(under(BOOT_ROOT, &format!("recent-{n}"))))
        .collect();
    let named = under(BOOT_ROOT, "nowhere/7");
    let asked = Asked {
        recents,
        named_here: Some(GoToPathResolution::Directory {
            path: named.clone(),
            crossed_link: false,
        }),
        ..asked("7")
    };

    let found = find_over(
        Some(store),
        vec![drive("share", SHARE_ROOT, true)],
        listings().clone(),
        Duration::ZERO,
        asked,
    )
    .await;

    assert_eq!(paths(&found), [under(BOOT_ROOT, "recent-7"), named]);
    assert!(found.visits_pending);
}

/// A path the resolver only found an ancestor of names nothing here.
#[tokio::test]
async fn a_name_the_current_folder_does_not_hold_is_no_row() {
    let asked = Asked {
        named_here: Some(GoToPathResolution::NearestAncestor {
            requested: under(BOOT_ROOT, "nowhere/x"),
            ancestor_dir: BOOT_ROOT.into(),
        }),
        ..asked("x")
    };
    let found = find_over(None, Vec::new(), listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [""; 0]);
    assert!(!found.visits_pending);
}

/// A pane on its first start stands on `~` as such.
#[tokio::test]
async fn a_pane_on_the_tilde_is_in_the_home_folder() {
    let home = cmdr_fs::tilde::home_folder().expect("a home folder");
    let name = home.rsplit('/').next().expect("a name");
    let asked = Asked {
        base_dir: "~".into(),
        ..asked(name)
    };
    let found = find_over(None, Vec::new(), listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [home.as_str()]);
    assert!(found.rows[0].here);
}

/// A search-results pane's `sr-1` isn't a folder with that name.
#[tokio::test]
async fn a_search_results_pane_is_no_folder_to_be_in() {
    let asked = Asked {
        base_dir: "search-results://sr-1/".into(),
        ..asked("sr")
    };
    let found = find_over(None, Vec::new(), listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [""; 0]);
}

/// A cloud drive's folder is on the boot disk too, and can have been visited as either.
#[test]
fn forgetting_a_row_forgets_it_on_every_drive_that_holds_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let cloud_root = under(BOOT_ROOT, "home/cloud");
    let whole = to_store_path(&under(&cloud_root, "trips"), BOOT_ROOT).expect("on the boot disk");
    let store = store_with(
        dir.path(),
        &[
            ("root", &whole, 1),
            ("root", "/other", 1),
            ("cloud", "/trips", 2),
            ("share", "/trips", 3),
        ],
    );
    let drives = [
        drive("root", BOOT_ROOT, true),
        drive("cloud", &cloud_root, true),
        drive("share", SHARE_ROOT, true),
    ];

    forget_visits_in(&store, &drives, &under(&cloud_root, "trips")).expect("forget");

    let left: Vec<String> = ["root", "cloud", "share"]
        .into_iter()
        .flat_map(|id| store.visits(&test_volume_id(id)).into_keys())
        .collect();
    assert_eq!(left, ["/other", "/trips"], "the share's own folder stays");
}

/// A folder that's gone leaves the list only where the boot disk can tell: another drive's
/// isn't looked for, though the same look would find it missing.
#[tokio::test]
async fn a_folder_missing_from_the_boot_disk_is_left_out_and_another_drives_is_not() {
    let scratch = TestDir::on_system_drive("go-to-name");
    fs::create_dir_all(scratch.join("lantern-kept")).expect("folder");
    let root = native_app_path(&scratch).wire().into_owned();
    let as_stored = |name: &str| to_store_path(&under(&root, name), BOOT_ROOT).expect("on the boot disk");
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(
        dir.path(),
        &[
            ("root", &as_stored("lantern-kept"), 1),
            ("root", &as_stored("lantern-gone"), 9),
            ("cloud", "/lantern-gone", 5),
        ],
    );
    let boot = Drive {
        id: VolumeId::from_wire(DEFAULT_VOLUME_ID),
        ..drive("root", BOOT_ROOT, true)
    };
    let cloud_root = under(&root, "cloud");
    let drives = vec![boot, drive("cloud", &cloud_root, true)];

    let found = find_over(
        Some(store),
        drives,
        listings().clone(),
        Duration::from_secs(30),
        asked("lantern"),
    )
    .await;

    assert_eq!(
        paths(&found),
        [under(&cloud_root, "lantern-gone"), under(&root, "lantern-kept")]
    );
}

/// Years of folders that are all gone can't hold up a keystroke.
#[test]
fn looking_for_gone_folders_stops_when_its_time_is_up() {
    let path = AppPathBuf::from_wire(&under(BOOT_ROOT, "gone")).expect("a path");
    assert!(while_time_lasts(Duration::from_secs(60), |_| true)(&path));
    assert!(!while_time_lasts(Duration::ZERO, |_| panic!("looked"))(&path));
}

fn boot() -> Drive {
    Drive {
        id: VolumeId::from_wire(DEFAULT_VOLUME_ID),
        ..drive("root", BOOT_ROOT, true)
    }
}

/// A pane on `folder` with these rows, `/` after a folder's name.
fn pane_on(folder: &str, rows: &[&str]) -> cmdr_listing::testing::TestListingGuard {
    let entries = rows.iter().map(|row| {
        let (name, is_folder) = row.strip_suffix('/').map_or((*row, false), |name| (name, true));
        FileEntry::test_row(name, under(folder, name), is_folder, false)
    });
    TestListing::new()
        .path(folder)
        .entries(entries.collect())
        .insert(listings(), "go-to-name")
}

async fn found_on_screen(folder: &str, rows: &[&str], text: &str, include_hidden: bool, on: Drive) -> Vec<String> {
    let listing = pane_on(folder, rows);
    let asked = Asked {
        base_dir: folder.into(),
        pane: Some(PaneRows {
            listing_id: listing.id().to_string(),
            volume_id: on.id.to_string(),
            include_hidden,
        }),
        ..asked(text)
    };
    let found = find_over(None, vec![on], listings().clone(), Duration::from_secs(30), asked).await;
    paths(&found).into_iter().map(str::to_owned).collect()
}

#[tokio::test]
async fn folders_on_screen_are_offered_and_files_are_not_and_hidden_ones_follow_the_pane() {
    let folder = under(BOOT_ROOT, "nowhere");
    let rows = ["Documents/", "document.txt", ".docu/", "Music/"];
    let find = async |include_hidden| found_on_screen(&folder, &rows, "docu", include_hidden, boot()).await;
    assert_eq!(find(false).await, [under(&folder, "Documents")]);
    assert_eq!(find(true).await, [under(&folder, "Documents"), under(&folder, ".docu")]);
}

/// The drive is never asked, so a phone's or a server's folders are found like a disk's. A
/// server's shares are no folders to go to by path.
#[tokio::test]
async fn folders_on_screen_are_offered_on_a_phone_and_shares_are_not() {
    let phone = "mtp://testphone/65537";
    let burst = under(phone, "DCIM/Burst");
    // A phone's pane names its folders from the storage once someone went into one with Enter.
    for folder in [under(phone, "DCIM"), "/DCIM".to_owned()] {
        let on = drive("phone", phone, true);
        assert_eq!(
            found_on_screen(&folder, &["Burst/"], "burst", false, on).await,
            [burst.as_str()],
            "{folder}"
        );
    }

    let shares = Drive {
        lists_shares: true,
        ..drive("network", "smb://testnas/", true)
    };
    let found = found_on_screen("smb://testnas/", &["photos/"], "photos", false, shares).await;
    assert_eq!(found, [""; 0]);
}

/// The rows of a repo's `.git` view aren't on the disk, and neither is what an archive holds.
#[tokio::test]
async fn folders_that_no_path_leads_to_are_not_offered() {
    let git = under(BOOT_ROOT, "repo/.git");
    assert_eq!(
        found_on_screen(&git, &["branches/", "brand-hooks/"], "bran", false, boot()).await,
        [under(&git, "brand-hooks")]
    );
    let zip = under(BOOT_ROOT, "trips.zip");
    assert_eq!(found_on_screen(&zip, &["lake/"], "lake", false, boot()).await, [""; 0]);
}

#[tokio::test]
async fn a_pane_whose_rows_are_gone_offers_none() {
    let asked = Asked {
        pane: Some(PaneRows {
            listing_id: "long-gone".into(),
            volume_id: "root".into(),
            include_hidden: true,
        }),
        ..asked("x")
    };
    let found = find_over(None, Vec::new(), listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [""; 0]);
}

/// A server's recent is found by name, connected or not: opening it connects. One that's gone
/// from the boot disk isn't offered.
#[tokio::test]
async fn recents_are_found_by_name_and_gone_ones_are_left_out() {
    let scratch = TestDir::on_system_drive("go-to-recent");
    fs::create_dir_all(scratch.join("lantern-kept")).expect("folder");
    let root = native_app_path(&scratch).wire().into_owned();
    let server = "sftp://test_user_1@testnas.local:22/srv/lantern";
    let asked = Asked {
        recents: [
            server.to_owned(),
            under(&root, "lantern-gone"),
            under(&root, "lantern-kept"),
        ]
        .map(recent)
        .into(),
        ..asked("lantern")
    };
    let found = find_over(None, Vec::new(), listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [server.to_owned(), under(&root, "lantern-kept")]);
}

/// The frontend's roots come without their last `/`, and a phone's rows without its address.
#[tokio::test]
async fn rows_on_servers_and_phones_start_with_the_name_the_app_gives_them() {
    let phone = "mtp://testphone/65537";
    let listing = pane_on("/DCIM", &["Burst/"]);
    let named = |root: &str, name: &str| PlaceName {
        root: root.into(),
        name: name.into(),
    };
    let asked = Asked {
        pane: Some(PaneRows {
            listing_id: listing.id().to_string(),
            volume_id: test_volume_id("phone").to_string(),
            include_hidden: false,
        }),
        places: vec![
            named(phone, "Test phone"),
            named("sftp://test_user_1@testnas.local:22", "Testnas"),
        ],
        recents: vec![recent("sftp://test_user_1@testnas.local:22/srv/Burst".into())],
        ..asked("burst")
    };
    let drives = vec![drive("phone", phone, true)];
    let found = find_over(None, drives, listings().clone(), Duration::from_secs(30), asked).await;
    let parents: Vec<String> = found
        .rows
        .iter()
        .map(|row| row.parent.iter().map(|part| part.text.as_str()).collect())
        .collect();
    assert_eq!(parents, ["Testnas/srv", "Test phone/DCIM"]);
}

const SERVER: &str = "sftp://test_user_1@testnas.local:22";

fn server_id() -> VolumeId {
    cmdr_fs::volume::sftp_volume_id("testnas.local", 22, "test_user_1")
}

fn saved_server(app_root: &str) -> ServerPlace {
    ServerPlace {
        id: server_id(),
        name: "Testnas".into(),
        app_root: app_root.into(),
        landing_path: None,
        fs_type: "sftp",
        pinned: false,
        state: cmdr_fs::volume::ConnectionState::Saved,
    }
}

async fn found_on_the_server(store: &Arc<VisitStore>, app_root: &str) -> Vec<(String, String)> {
    let known = KnownDrives {
        volumes: Vec::new(),
        servers: vec![saved_server(app_root)],
    };
    let found = find(
        Some(Arc::clone(store)),
        known,
        listings().clone(),
        asked("lantern"),
        true,
    )
    .await;
    let rows = found.rows.into_iter();
    rows.map(|row| (row.path, row.parent.iter().map(|part| part.text.as_str()).collect()))
        .collect()
}

/// Nobody has connected the server since the launch: its visited folder shows by the server's
/// name all the same, and going there connects, as a recent does.
#[tokio::test]
async fn a_saved_servers_visited_folder_is_offered_before_it_is_connected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(dir.path(), &[(server_id().as_str(), "/srv/lantern", 2)]);
    assert_eq!(
        found_on_the_server(&store, SERVER).await,
        [(format!("{SERVER}/srv/lantern"), "Testnas/srv".to_owned())]
    );
}

/// The kept path counts from the server's top, so opening it at another folder leaves each kept
/// path meaning the folder it meant.
#[tokio::test]
async fn a_server_opened_at_another_folder_keeps_its_visits_where_they_were() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(
        dir.path(),
        &[
            (server_id().as_str(), "/srv/lantern", 2),
            (server_id().as_str(), "/home/lantern", 1),
        ],
    );
    let found = found_on_the_server(&store, &format!("{SERVER}/srv")).await;
    assert_eq!(found, [(format!("{SERVER}/srv/lantern"), "Testnas".to_owned())]);

    let known = KnownDrives {
        volumes: Vec::new(),
        servers: vec![saved_server(&format!("{SERVER}/srv"))],
    };
    forget_visits(&store, &known, &format!("{SERVER}/srv/lantern")).expect("its ×");
    let left: Vec<String> = store.visits(&server_id()).into_keys().collect();
    assert_eq!(left, ["/home/lantern"]);
}

/// Switched off, the list keeps the recents and the folders on screen, and offers no folder for
/// having been opened.
#[tokio::test]
async fn switched_off_visited_folders_are_not_offered_and_recents_are() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(dir.path(), &[("share", "/lantern trip", 3)]);
    store.set_counting(false);
    let recent_path = format!("{SERVER}/srv/lantern");
    let asked = Asked {
        recents: vec![recent(recent_path.clone())],
        ..asked("lantern")
    };
    let drives = vec![drive("share", SHARE_ROOT, true)];
    let found = find_over(Some(store), drives, listings().clone(), Duration::from_secs(30), asked).await;
    assert_eq!(paths(&found), [recent_path]);
    assert!(!found.visits_pending);
}
