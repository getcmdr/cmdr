//! What the ranking is handed: the visits of the drives that are connected, and a look at the
//! boot disk alone. The order is `cmdr_fs::go_to_name`'s own table.

use std::fs;

use cmdr_fs::testing::test_volume_id;

use super::*;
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

fn drive(id: &str, root: &str, connected: bool) -> Drive {
    Drive {
        id: test_volume_id(id),
        root: AppPathBuf::from_wire(root).expect("a root"),
        connected,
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
        recents: Vec::new(),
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

    let found = find_over(Some(store), drives, Duration::from_secs(30), asked("lantern")).await;

    assert_eq!(paths(&found), [under(SHARE_ROOT, "lantern trip")]);
    assert!(!found.visits_pending);
}

/// The recent and the current folder's own are there at once; "nothing matches" isn't known yet.
#[tokio::test]
async fn an_answer_that_could_not_wait_for_the_visits_says_so() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = store_with(dir.path(), &[("share", "/7", 3)]);
    let recents = (1..=7).map(|n| under(BOOT_ROOT, &format!("recent-{n}"))).collect();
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
    let found = find_over(None, Vec::new(), Duration::from_secs(30), asked).await;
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
    let found = find_over(None, Vec::new(), Duration::from_secs(30), asked).await;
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
    let found = find_over(None, Vec::new(), Duration::from_secs(30), asked).await;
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

fn boot_disk(elsewhere: &[&Path]) -> BootDisk {
    BootDisk {
        elsewhere: Some(elsewhere.iter().map(|path| path.to_path_buf()).collect()),
    }
}

#[test]
fn a_folder_missing_from_the_boot_disk_is_lost() {
    let dir = TestDir::new("go-to-name-lost");
    fs::create_dir_all(dir.join("here/deep")).expect("folders");
    fs::write(dir.join("file"), "x").expect("file");
    let disk = boot_disk(&[]);
    let lost = |rest: &str| disk.has_lost(&native_app_path(dir.join(rest)));

    assert!(!lost("here/deep"));
    assert!(lost("gone"));
    assert!(lost("gone/deeper"));
    assert!(lost("file"), "a file took its place");
}

/// It would answer "gone" if it were looked at.
#[test]
fn another_disk_is_never_looked_at() {
    let dir = TestDir::new("go-to-name-elsewhere");
    let mounted = dir.join("mounted");
    fs::create_dir_all(&mounted).expect("folder");
    let gone_there = native_app_path(mounted.join("gone"));
    assert!(boot_disk(&[]).has_lost(&gone_there), "the look itself works");
    assert!(!boot_disk(&[&mounted]).has_lost(&gone_there));
    assert!(
        !BootDisk { elsewhere: None }.has_lost(&gone_there),
        "no mount table, no look"
    );
}

/// A link is followed on this disk, and never onto another one.
#[cfg(unix)]
#[test]
fn a_link_is_followed_only_while_it_stays_on_the_boot_disk() {
    use std::os::unix::fs::symlink;
    let dir = TestDir::new("go-to-name-links");
    let real = fs::canonicalize(dir.join(".")).expect("real path");
    let mounted = real.join("mounted");
    fs::create_dir_all(real.join("folder/kept")).expect("folders");
    fs::create_dir_all(&mounted).expect("folder");
    symlink(&mounted, real.join("to-mounted")).expect("link");
    symlink("folder", real.join("near")).expect("link");
    symlink("../near", real.join("folder/up")).expect("link");
    symlink("loop", real.join("loop")).expect("link");
    let disk = boot_disk(&[&mounted]);
    let lost = |rest: &str| disk.has_lost(&native_app_path(real.join(rest)));

    assert!(!lost("to-mounted"));
    assert!(!lost("to-mounted/gone"), "the other disk isn't asked");
    assert!(!lost("near/kept"));
    assert!(lost("near/gone"));
    assert!(!lost("folder/up/kept"), "through two links");
    assert!(lost("folder/up/gone"));
    assert!(!lost("loop"), "a loop is nothing to know");
}

/// The real mount table: the boot disk's own root doesn't count as another disk.
#[test]
fn the_boot_disk_itself_is_looked_at() {
    let dir = TestDir::on_system_drive("go-to-name-boot");
    let drives = [drive("root", BOOT_ROOT, true)];
    assert!(BootDisk::of(&drives).has_lost(&native_app_path(dir.join("gone"))));
}
