//! What a LIVE watch puts on the loop's channel for each kind of change: inotify on Linux,
//! `ReadDirectoryChangesW` on Windows. A removal here can drop index rows, and silence
//! leaves them stale, so each kind is pinned against the real OS rather than a built event.

use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

use cmdr_fs::testing::watch_answers::{Folders, Heard};

use super::*;

/// A watched folder and what the watch says.
struct Watched {
    folders: Folders,
    heard: Heard<FsChangeEvent>,
    _backend: Box<dyn WatcherBackend>,
}

impl Watched {
    fn new(label: &str) -> Self {
        Self::over(Folders::new(label))
    }

    fn over(folders: Folders) -> Self {
        Self::on(Ground::of(&folders.watched), folders)
    }

    fn on(ground: Ground, folders: Folders) -> Self {
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let root = folders.watched.clone();
        let backend = NotifyBackend::start_on(ground, &root, std::slice::from_ref(&root), event_tx);
        let backend = Box::new(backend.expect("the watch starts"));
        let (reports_tx, reports) = channel();
        std::thread::spawn(move || {
            while let Some(event) = event_rx.blocking_recv() {
                if reports_tx.send(event).is_err() {
                    return;
                }
            }
        });
        let heard = Heard::on(&folders.watched, reports, |event: &FsChangeEvent| {
            // allowed-native-text: `event_path`'s spelling of a local path, read back for its name
            vec![PathBuf::from(&event.path)]
        });
        Self {
            folders,
            heard,
            _backend: backend,
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.folders.watched.join(name)
    }

    /// What the watch said about `path` since the last look, in order.
    fn said_about(&mut self, path: &Path) -> Vec<Said> {
        about(&self.heard.up_to_now(), path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Said {
    Created,
    Modified,
    Removed,
    Renamed,
}

fn said(event: &FsChangeEvent) -> Said {
    match &event.flags {
        flags if flags.item_removed => Said::Removed,
        flags if flags.item_renamed => Said::Renamed,
        flags if flags.item_created => Said::Created,
        flags if flags.item_modified => Said::Modified,
        flags => panic!("an event that says nothing: {flags:?}"),
    }
}

/// `path` in the spelling the index keys on, which is what the event must carry.
fn about(events: &[FsChangeEvent], path: &Path) -> Vec<Said> {
    let path = event_path(path);
    events.iter().filter(|event| event.path == path).map(said).collect()
}

/// A name that left: inotify pairs a move's halves and calls each a rename, and Windows
/// calls a move to another folder a removal.
fn left(said: &[Said]) -> bool {
    matches!(said.last(), Some(Said::Removed | Said::Renamed))
}

/// A name that arrived, as [`left`] puts it.
fn arrived(said: &[Said]) -> bool {
    said.iter().any(|said| matches!(said, Said::Created | Said::Renamed))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_is_heard_from_its_create_to_its_delete() {
    let mut watched = Watched::new("index-answers-file");
    let file = watched.file("a.txt");

    std::fs::write(&file, b"one").expect("create");
    assert!(watched.said_about(&file).contains(&Said::Created));

    std::fs::write(&file, b"two, longer").expect("change");
    let said = watched.said_about(&file);
    assert!(
        said.contains(&Said::Modified) && !said.contains(&Said::Removed),
        "{said:?}"
    );

    std::fs::remove_file(&file).expect("delete");
    assert_eq!(watched.said_about(&file).last(), Some(&Said::Removed));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_and_a_move_in_and_out_name_every_end_under_the_root() {
    let mut watched = Watched::new("index-answers-rename");
    let (old, new) = (watched.file("old.txt"), watched.file("new.txt"));
    let away = watched.folders.outside.join("away.txt");
    std::fs::write(&old, b"x").expect("create");
    watched.heard.up_to_now();

    std::fs::rename(&old, &new).expect("rename within");
    let events = watched.heard.up_to_now();
    assert!(left(&about(&events, &old)), "{events:?}");
    assert!(arrived(&about(&events, &new)), "{events:?}");

    std::fs::rename(&new, &away).expect("move out");
    let said = watched.said_about(&new);
    assert!(left(&said), "{said:?}");

    std::fs::rename(&away, &old).expect("move in");
    let said = watched.said_about(&old);
    assert!(arrived(&said), "{said:?}");
}

/// The last word on a file that came and went at once is that it's gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_created_and_deleted_at_once_ends_removed() {
    let mut watched = Watched::new("index-answers-blink");
    let file = watched.file("blink.txt");

    std::fs::write(&file, b"x").expect("create");
    std::fs::remove_file(&file).expect("delete");

    let said = watched.said_about(&file);
    assert_eq!(
        (said.first(), said.last()),
        (Some(&Said::Created), Some(&Said::Removed)),
        "{said:?}"
    );
}

/// inotify watches folder by folder, so the folders of a tree made in one go can exist
/// before their parent's watch does. Each is still named, and the deepest is watched.
#[tokio::test(flavor = "multi_thread")]
async fn a_tree_made_in_one_go_is_named_folder_by_folder_and_watched_to_its_bottom() {
    let mut watched = Watched::new("index-answers-tree");
    let folders = [watched.file("a"), watched.file("a/b"), watched.file("a/b/c")];

    std::fs::create_dir_all(&folders[2]).expect("create the tree");
    let mut events = watched.heard.up_to_now();
    // The walk that names the inner folders ends after the marker's own batch.
    let mut deep_heard = false;
    for round in 0..10 {
        let deep = folders[2].join(format!("deep-{round}.txt"));
        std::fs::write(&deep, b"x").expect("create at the bottom");
        events.extend(watched.heard.up_to_now());
        deep_heard = !about(&events, &deep).is_empty();
        if deep_heard {
            break;
        }
    }

    assert!(deep_heard, "the bottom folder is watched: {events:?}");
    for folder in &folders {
        assert!(
            about(&events, folder).contains(&Said::Created),
            "{folder:?}: {events:?}"
        );
    }
}

/// The OS really losing events: a watch whose reader is stuck while more happens than the OS
/// holds for it (inotify's queue, `ReadDirectoryChangesW`'s 64 KiB). `notify` 8 kept the
/// Windows loss to itself (#1128).
#[test]
fn events_the_os_dropped_ask_for_a_rescan_of_the_root() {
    use notify::Watcher;

    let folders = Folders::new("index-answers-overflow");
    let (stuck_tx, stuck) = channel();
    let (unstick, release) = channel::<()>();
    let (tx, events) = channel();
    let config = notify::Config::default().with_event_kinds(notify::EventKindMask::CORE);
    let mut watcher = notify::RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            if stuck_tx.send(()).is_ok() {
                // Returns at once from the second event on: the other end is gone by then.
                let _ = release.recv();
            }
            let _ = tx.send(event);
        },
        config,
    )
    .expect("a watcher");
    watcher
        .watch(&folders.watched, notify::RecursiveMode::Recursive)
        .expect("the watch arms");
    let (a, b) = (folders.watched.join("a.txt"), folders.watched.join("b.txt"));
    std::fs::write(&a, b"x").expect("create");
    stuck.recv_timeout(Duration::from_secs(15)).expect("the first event");

    // Two events a rename, and no two in a row alike, which inotify would merge.
    let most_held = std::fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
        .ok()
        .and_then(|held| held.trim().parse::<usize>().ok())
        .unwrap_or(4_000);
    for _ in 0..most_held / 4 + 100 {
        std::fs::rename(&a, &b).expect("rename");
        std::fs::rename(&b, &a).expect("rename back");
    }
    drop((stuck, unstick));

    let roots = WatchedRoots::default();
    note_watched(&roots, &folders.watched);
    let lost = std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(15)).ok())
        .filter_map(Result::ok)
        .find(notify::Event::need_rescan)
        .expect("the OS says it lost events");
    let anchors = translate_notify_event(lost, &AtomicU64::new(1), &roots);
    assert_eq!(anchors.len(), 1);
    assert_eq!(anchors[0].path, event_path(&folders.watched));
    assert!(anchors[0].flags.must_scan_sub_dirs);
}

/// inotify reports the root's own end and the backend forwards it: a branch that goes is a
/// removal the reconciler applies. (Windows ends the watch instead:
/// `forward::tests::a_watched_folder_deleted_on_windows_ends_the_watch_for_real`.)
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_root_that_is_deleted_or_renamed_says_so() {
    let mut deleted = Watched::new("index-answers-root-deleted");
    let root = event_path(&deleted.folders.watched);
    cmdr_fs::dir_read::remove_dir_all(&deleted.folders.watched).expect("delete the root");
    let last = deleted
        .heard
        .next_where(|event| event.path == root && said(event) != Said::Modified);
    assert_eq!(said(&last), Said::Removed);

    let mut renamed = Watched::new("index-answers-root-renamed");
    let root = event_path(&renamed.folders.watched);
    std::fs::rename(&renamed.folders.watched, renamed.folders.outside.join("elsewhere")).expect("rename the root");
    let last = renamed
        .heard
        .next_where(|event| event.path == root && said(event) != Said::Modified);
    assert_eq!(said(&last), Said::Renamed);
}

/// One folder inotify can't open used to refuse the whole root, so a drive holding one
/// (most Linux system drives do) had no live index at all.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_inotify_cannot_read_costs_only_itself() {
    use std::os::unix::fs::PermissionsExt;

    if cmdr_fs::testing::is_root() {
        return; // Root reads every folder.
    }
    let folders = Folders::new("index-answers-unreadable");
    let (walled, open) = (folders.watched.join("a-walled"), folders.watched.join("b-open"));
    for dir in [&walled, &open] {
        std::fs::create_dir_all(dir).expect("create a folder");
    }
    std::fs::set_permissions(&walled, std::fs::Permissions::from_mode(0o000)).expect("wall it off");

    let mut watched = Watched::over(folders);
    let file = open.join("a.txt");
    std::fs::write(&file, b"x").expect("create beside it");
    let said = watched.said_about(&file);

    std::fs::set_permissions(&walled, std::fs::Permissions::from_mode(0o700)).expect("let the cleanup in");
    assert!(said.contains(&Said::Created), "{said:?}");
}

/// Unmounting a drive empties nothing: its rows are what an unplugged drive's index IS. A
/// folder really deleted on it, watched just the same, is still a removal.
/// Needs `CAP_SYS_ADMIN`, so run it as root:
/// `cargo nextest run -p cmdr-index --run-ignored=ignored-only unmounting`.
#[cfg(target_os = "linux")]
#[ignore = "mounts a tmpfs, which needs CAP_SYS_ADMIN"]
#[tokio::test(flavor = "multi_thread")]
async fn unmounting_a_watched_drive_removes_nothing() {
    let folders = Folders::new("index-answers-unmount");
    let drive = folders.watched.join("drive");
    std::fs::create_dir(&drive).expect("create the mount point");
    let run = |program: &str, args: &[&str]| {
        let status = std::process::Command::new(program)
            .args(args)
            .arg(&drive)
            .status()
            .expect("run it");
        assert!(status.success(), "{program}");
    };
    run("mount", &["-t", "tmpfs", "none"]);
    std::fs::create_dir_all(drive.join("photos/2026")).expect("fill the drive");
    let gone = drive.join("music/live");
    std::fs::create_dir_all(&gone).expect("fill the drive");
    let mut watched = Watched::over(folders);

    std::fs::remove_dir(&gone).expect("delete a watched folder");
    assert_eq!(watched.said_about(&gone).last(), Some(&Said::Removed));

    run("umount", &[]);
    let events = watched.heard.up_to_now();

    assert!(
        events.iter().all(|event| said(event) != Said::Removed),
        "an unmount is not a delete: {events:?}"
    );
}

/// The boot disk's watch leaves out what its index does (`/proc`, `/sys`, a share mounted in a
/// home folder), and everything around that is still heard: beside it, above it, and in a
/// folder that arrives later, which no recursive watch covers.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn ground_left_out_is_not_watched_and_everything_around_it_is() {
    let folders = Folders::new("index-answers-left-out");
    let root = folders.watched.clone();
    let (out, deep_out) = (root.join("proc"), root.join("home/nas"));
    for dir in [&out, &deep_out, &root.join("home/docs/deep"), &root.join("etc/deep")] {
        std::fs::create_dir_all(dir).expect("create a folder");
    }
    let moved = folders.outside.join("moved");
    std::fs::create_dir_all(moved.join("deep")).expect("create a folder to move in");
    let ground = Ground::without(vec![out.clone(), deep_out.clone(), root.join("never-there")]);
    let mut watched = Watched::on(ground, folders);

    for silent in [out.join("1.txt"), deep_out.join("2.txt")] {
        std::fs::write(&silent, b"x").expect("write in left-out ground");
        assert_eq!(watched.said_about(&silent), [], "{silent:?}");
    }
    for heard in ["3.txt", "home/4.txt", "home/docs/deep/5.txt", "etc/deep/6.txt"].map(|name| root.join(name)) {
        std::fs::write(&heard, b"x").expect("write around it");
        assert!(watched.said_about(&heard).contains(&Said::Created), "{heard:?}");
    }

    std::fs::create_dir_all(root.join("home/new/deep")).expect("create in a split folder");
    std::fs::rename(&moved, root.join("home/moved")).expect("move into a split folder");
    cmdr_fs::dir_read::remove_dir_all(&deep_out).expect("take the left-out folder away");
    std::fs::create_dir(&deep_out).expect("and bring it back");
    watched.heard.up_to_now();
    for heard in ["home/new/deep/7.txt", "home/moved/deep/8.txt"].map(|name| root.join(name)) {
        std::fs::write(&heard, b"x").expect("write in what arrived");
        assert!(watched.said_about(&heard).contains(&Said::Created), "{heard:?}");
    }
    let silent = deep_out.join("9.txt");
    std::fs::write(&silent, b"x").expect("write in left-out ground that came back");
    assert_eq!(watched.said_about(&silent), []);

    // Moved within: the watch goes along, under the new name.
    std::fs::rename(root.join("home/moved"), root.join("home/renamed")).expect("rename in a split folder");
    watched.heard.up_to_now();
    let heard = root.join("home/renamed/deep/10.txt");
    std::fs::write(&heard, b"x").expect("write under the new name");
    assert!(watched.said_about(&heard).contains(&Said::Created));
}

/// Only the boot disk leaves ground out: a drive that carries a `proc` folder is watched whole.
#[cfg(target_os = "linux")]
#[test]
fn the_boot_disks_ground_leaves_kernel_file_systems_out() {
    for path in [
        Path::new("/proc"),
        Path::new("/sys"),
        Path::new("/dev"),
        Path::new("/run"),
    ] {
        assert!(Ground::of(Path::new("/")).leaves_out(path), "{path:?}");
    }
    for path in [
        Path::new("/"),
        Path::new("/home"),
        Path::new("/usr/lib"),
        Path::new("/process"),
    ] {
        assert!(!Ground::of(Path::new("/")).leaves_out(path), "{path:?}");
    }
    assert!(!Ground::of(Path::new("/media/usb")).leaves_out(Path::new("/media/usb/proc")));
}

/// Stopping ends the watch: nothing the forward thread holds keeps `notify` alive, or every
/// restart of a drive's index would leave its watches behind, out of the user's budget.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_watch_lets_its_channel_close() {
    let folders = Folders::new("index-answers-dropped");
    let ground = Ground::without(vec![folders.watched.join("proc")]);
    let Watched {
        folders: _folders,
        heard,
        _backend: backend,
    } = Watched::on(ground, folders);

    drop(backend);

    heard.hung_up();
}
