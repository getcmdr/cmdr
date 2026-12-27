//! What a ground read finds, how it ends, and that it leaves nothing behind.
//!
//! Through the public handle, over both ways a volume is read: a temp tree the guarded walker lists, and
//! an in-memory `Volume`.

use std::collections::BTreeSet;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::testing::{test_volume_id, wait_until};
use cmdr_fs::volume::{InMemoryVolume, ListingProgress, VolumeError, VolumeId};

use super::*;
use crate::indexing::handle::{Index, IndexError, TestInstallGuard};
use crate::indexing::hold::{self, Release};
use crate::indexing::host::volumes::FakeVolumeProvider;
use crate::indexing::lifecycle::state::RemovableStop;
use crate::indexing::paths::app_text::native_text;
use crate::indexing::read::coverage::CoverageDimension;
use crate::indexing::scanner::park::ParkHandle;

/// Far above what any read here takes on a loaded machine.
const PATIENCE: Duration = Duration::from_secs(7);

/// A volume, registered and never indexed. Field order is teardown order, as in the cover tests: the
/// seams go back before the lock does.
struct Drive {
    _installed: TestInstallGuard,
    data: tempfile::TempDir,
    root: String,
    index: Index,
    volume_id: VolumeId,
    _serialized: std::sync::MutexGuard<'static, ()>,
}

impl Drive {
    fn new(volume_id: VolumeId, root: &str, volume: Arc<dyn Volume>, is_share: bool) -> Self {
        let serialized = crate::indexing::handle::test_lock();
        let data = tempfile::tempdir().expect("index data dir");
        let volumes = FakeVolumeProvider::shared();
        volumes.register(&volume_id, volume);
        if is_share {
            volumes.mark_network(root);
        }
        let (index, installed) = Index::builder()
            .data_dir(data.path())
            .volumes(Arc::clone(&volumes) as Arc<_>)
            .install_for_test();
        Self {
            _installed: installed,
            data,
            root: root.to_string(),
            index,
            volume_id,
            _serialized: serialized,
        }
    }

    fn path(&self, relative: &str) -> String {
        format!("{}/{relative}", self.root)
    }

    fn start(&self, roots: &[&str], cancel: &CancellationToken) -> GroundRead {
        let roots = roots
            .iter()
            .map(|path| GroundRoot {
                path: self.path(path),
                known: false,
            })
            .collect();
        self.index
            .read_ground(&self.volume_id, roots, cancel)
            .expect("the volume can be read")
    }

    fn read(&self, roots: &[&str]) -> Found {
        Found::of(self.start(roots, &CancellationToken::new()))
    }

    /// Whether the index has any trace of the volume.
    fn has_an_index(&self) -> bool {
        self.data.path().join(format!("index-{}.db", self.volume_id)).exists() || state::is_active(&self.volume_id)
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = self.index.forget_volume(&self.volume_id);
    }
}

/// Everything one read said.
struct Found {
    roots: Vec<GroundRootSeen>,
    entries: Vec<GroundEntry>,
    listed: BTreeSet<i64>,
    unread: Vec<(i64, String, UnreadableCause)>,
    outcome: GroundOutcome,
}

impl Found {
    /// Take a read to its end, checking what every batch promises: numbers that ascend, and nothing
    /// ahead of the folder it's in.
    fn of(read: GroundRead) -> Self {
        let mut found = Self {
            roots: Vec::new(),
            entries: Vec::new(),
            listed: BTreeSet::new(),
            unread: Vec::new(),
            outcome: GroundOutcome::default(),
        };
        let mut seen = BTreeSet::new();
        while let Some(batch) = read.next_batch() {
            let mut ids: Vec<(i64, Option<i64>)> = batch.roots.iter().map(|root| (root.id, None)).collect();
            ids.extend(batch.entries.iter().map(|entry| (entry.id, Some(entry.parent))));
            ids.sort_unstable();
            for (id, parent) in ids {
                assert!(
                    seen.last().is_none_or(|last| *last < id),
                    "out of order: {id}, after {seen:?}"
                );
                assert!(
                    parent.is_none_or(|parent| seen.contains(&parent)),
                    "{id} is in {parent:?}"
                );
                seen.insert(id);
            }
            assert!(batch.entries.is_sorted_by_key(|entry| entry.id), "in id order");
            assert!(
                batch.listed.iter().all(|id| seen.contains(id)),
                "a listed folder has arrived"
            );
            found.roots.extend(batch.roots);
            found.entries.extend(batch.entries);
            found.listed.extend(batch.listed);
            found.unread.extend(batch.unread);
        }
        found.outcome = read.finish();
        found
    }

    fn paths(&self) -> BTreeSet<String> {
        self.entries
            .iter()
            .map(|found| native_text(&found.entry.path).into_owned())
            .collect()
    }

    fn named(&self, name: &str) -> &GroundEntry {
        self.entries
            .iter()
            .find(|found| found.entry.path.file_name().is_some_and(|own| own == name))
            .unwrap_or_else(|| panic!("no {name} in {:?}", self.paths()))
    }
}

// ── A local drive ────────────────────────────────────────────────────

/// A temp tree as a plugged-in drive. In the working folder, since `/tmp` is a place the walk leaves out
/// on Linux and a link on a Mac.
fn local(volume_id: VolumeId) -> (Drive, tempfile::TempDir) {
    let tree = tempfile::Builder::new()
        .prefix("cmdr-ground-read-")
        .tempdir_in(std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
        .expect("temp tree");
    let root = native_text(tree.path()).into_owned();
    let volume = InMemoryVolume::new("Drive").with_root(&root).with_local_fs_access();
    (Drive::new(volume_id, &root, Arc::new(volume), false), tree)
}

fn write(tree: &Path, files: &[&str]) {
    for file in files {
        let path = tree.join(file);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("dirs");
        std::fs::write(path, "four").expect("file");
    }
}

#[test]
fn a_local_read_finds_everything_and_leaves_no_index() {
    let (drive, tree) = local(test_volume_id("ground-local-test"));
    write(tree.path(), &["scope/a.txt", "scope/deep/er/b.txt", "beside.txt"]);
    std::fs::create_dir_all(tree.path().join("scope/empty")).expect("dir");

    let found = drive.read(&["scope"]);

    let expected =
        ["a.txt", "deep", "deep/er", "deep/er/b.txt", "empty"].map(|name| drive.path(&format!("scope/{name}")));
    assert_eq!(found.paths(), expected.into_iter().collect());
    assert_eq!(found.named("b.txt").entry.logical_size, Some(4));
    assert_eq!(found.named("b.txt").parent, found.named("er").id);
    assert_eq!(
        found.named("a.txt").parent,
        found.roots[0].id,
        "the root is a parent like any other"
    );
    // Every folder was listed: the root, `deep`, `er`, and the empty one.
    assert_eq!(found.listed.len(), 4);
    assert_eq!(
        found.outcome,
        GroundOutcome {
            finished: true,
            ..GroundOutcome::default()
        }
    );
    assert!(!drive.has_an_index(), "and nothing was written down");
    assert_eq!(
        drive
            .index
            .coverage(
                &drive.volume_id,
                &drive.path("scope"),
                CoverageDimension::Listing,
                usize::MAX
            )
            .expect("the volume answers")
            .expect("asked without a limit")
            .frontier,
        [drive.path("scope")],
        "the ground is as uncovered as it was"
    );
}

/// Whoever takes these paths has only text to go by, so each is the index's spelling of the place,
/// which leads back to the very file (#2037). The name's raw bytes read as text name no file.
#[test]
#[cfg(target_os = "linux")] // Only Linux makes a non-UTF-8 name
fn a_local_read_spells_a_name_that_is_not_utf8_as_the_index_does() {
    use std::os::unix::ffi::OsStrExt;
    let (drive, tree) = local(test_volume_id("ground-non-utf8-test"));
    let folder = tree.path().join(std::ffi::OsStr::from_bytes(b"d\xe9"));
    let file = folder.join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
    std::fs::create_dir(&folder).expect("dir");
    std::fs::write(&file, "four").expect("file");

    let found = drive.read(&["d\u{10FEE9}"]);

    let root = found.roots[0].entry.as_ref().expect("the root says what it is");
    assert_eq!(root.path.to_str(), Some(&*native_text(&folder)));
    let paths: Vec<_> = found.entries.iter().map(|found| found.entry.path.to_str()).collect();
    assert_eq!(paths, [Some(&*native_text(&file))]);
}

#[test]
fn a_read_finds_what_a_cover_walk_would_index() {
    // One policy: an entry only one of them keeps would be a search that changes with the index.
    let (drive, tree) = local(test_volume_id("ground-same-as-cover-test"));
    write(
        tree.path(),
        &[
            "s/a.txt",
            "s/.hidden/b",
            "s/proc/c",
            "s/node_modules/d/e.js",
            "s/.Spotlight-V100/f",
            "s/.Trashes/g",
        ],
    );
    let read = drive.read(&["s"]).paths();

    let walk = drive
        .index
        .cover(
            &drive.volume_id,
            vec![drive.path("s")],
            CoverageDimension::Listing,
            CancellationToken::new(),
        )
        .expect("the drive is walkable");
    let mut covered = BTreeSet::new();
    while let Some(batch) = walk.next_batch() {
        covered.extend(batch.iter().map(|entry| native_text(&entry.path).into_owned()));
    }
    let _ = walk.finish();
    // The cover walk reports the scope folder itself among its entries, a read apart from them.
    covered.remove(&drive.path("s"));
    assert_eq!(read, covered);
}

#[test]
fn a_read_beside_a_running_index_adds_nothing_to_it() {
    let (drive, tree) = local(test_volume_id("ground-beside-index-test"));
    write(tree.path(), &["indexed/a.txt", "other/b.txt"]);
    let walk = drive
        .index
        .cover(
            &drive.volume_id,
            vec![drive.path("indexed")],
            CoverageDimension::Listing,
            CancellationToken::new(),
        )
        .expect("the drive is walkable");
    let _ = walk.finish();
    let token = drive.index.coverage_token(&drive.volume_id);

    assert_eq!(drive.read(&["other"]).paths().len(), 1);

    assert!(drive.index.coverage_token(&drive.volume_id) == token, "no row went in");
}

#[test]
fn a_root_says_what_it_is_unless_the_caller_knows() {
    let (drive, tree) = local(test_volume_id("ground-roots-test"));
    write(tree.path(), &["one/a.txt", "two/b.txt", "file.txt"]);
    let root = |name: &str, known| GroundRoot {
        path: drive.path(name),
        known,
    };
    let roots = vec![
        root("one", false),
        root("two", true),
        root("gone", false),
        root("file.txt", false),
    ];
    let read = drive
        .index
        .read_ground(&drive.volume_id, roots, &CancellationToken::new())
        .expect("the drive can be read");
    let found = Found::of(read);

    let seen: Vec<(String, bool)> = found
        .roots
        .iter()
        .map(|root| (root.path.clone(), root.entry.is_some()))
        .collect();
    assert_eq!(seen, [(drive.path("one"), true), (drive.path("two"), false)]);
    assert!(
        found.roots[0]
            .entry
            .as_ref()
            .is_some_and(|entry| entry.is_directory && entry.modified_at.is_some())
    );
    // Neither a folder that went nor a file can be read, and neither is the drive's fault.
    assert_eq!(found.outcome.failed_roots, [drive.path("gone"), drive.path("file.txt")]);
    assert!(found.outcome.finished);
}

/// The index lists a folder for a while after it's deleted, so a search is sent to read it. There's
/// nothing left in it to miss, so the search mustn't say it came back short.
#[test]
fn a_folder_that_is_gone_from_the_disk_leaves_nothing_unread() {
    let (drive, tree) = local(test_volume_id("ground-vanished-test"));
    write(tree.path(), &["here/a.txt"]);
    let roots = ["gone", "here"].map(|name| GroundRoot {
        path: drive.path(name),
        known: true,
    });
    let read = drive
        .index
        .read_ground(&drive.volume_id, roots.to_vec(), &CancellationToken::new())
        .expect("the drive can be read");
    let found = Found::of(read);

    assert_eq!(found.unread, []);
    assert_eq!(
        found.outcome,
        GroundOutcome {
            finished: true,
            ..GroundOutcome::default()
        }
    );
    assert_eq!(found.named("a.txt").parent, found.roots[1].id);
    // Nobody saw it empty either: it may be back by the next search.
    assert!(!found.listed.contains(&found.roots[0].id));
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn a_second_name_for_a_file_is_told_apart() {
    let (drive, tree) = local(test_volume_id("ground-hardlink-test"));
    write(tree.path(), &["s/first"]);
    std::fs::hard_link(tree.path().join("s/first"), tree.path().join("s/second")).expect("link");
    let found = drive.read(&["s"]);
    let repeats: Vec<bool> = found.entries.iter().map(|entry| entry.repeats_a_hardlink).collect();
    assert_eq!(repeats.iter().filter(|repeat| **repeat).count(), 1, "{repeats:?}");
    // Both still show their size: only a folder's sum may leave one out.
    assert!(found.entries.iter().all(|entry| entry.entry.logical_size == Some(4)));
}

#[test]
fn a_cancelled_read_stops_and_says_it_is_cut_short() {
    let (drive, tree) = local(test_volume_id("ground-cancel-test"));
    write(tree.path(), &["s/deep/a.txt"]);
    let park = ParkHandle::arm(&tree.path().join("s"), 1);
    let cancel = CancellationToken::new();
    let read = drive.start(&["s"], &cancel);
    assert!(park.wait_until_parked(PATIENCE), "the read reaches the folder");
    cancel.cancel();
    park.release();
    assert!(!Found::of(read).outcome.finished);
}

#[test]
fn an_eject_stops_a_read_of_a_drive_nothing_has_indexed_and_waits_for_it() {
    // No index instance hears the stop for it, and a `readdir` in flight would refuse the unmount.
    let (drive, tree) = local(test_volume_id("ground-eject-test"));
    write(tree.path(), &["s/deep/a.txt"]);
    let park = ParkHandle::arm(&tree.path().join("s"), 1);
    let search = CancellationToken::new();
    let read = drive.start(&["s"], &search);
    assert!(park.wait_until_parked(PATIENCE), "the read reaches the folder");

    assert_eq!(
        drive.index.stop_removable_volume(&drive.volume_id, Duration::ZERO),
        RemovableStop::StillReleasing,
        "a worker is still in the drive"
    );
    park.release();
    assert!(!Found::of(read).outcome.finished, "the eject stopped it");
    assert!(!search.is_cancelled(), "and not the search");
    assert_eq!(hold::wait_until_released(&drive.volume_id, PATIENCE), Release::Released);
    assert_eq!(
        drive.index.stop_removable_volume(&drive.volume_id, Duration::ZERO),
        RemovableStop::NothingToStop
    );
}

#[test]
fn a_read_nobody_takes_stops_by_itself() {
    // It keeps nothing, so with nobody listening there's nothing left to read for.
    let (drive, tree) = local(test_volume_id("ground-dropped-test"));
    write(tree.path(), &["s/deep/a.txt"]);
    let park = ParkHandle::arm(&tree.path().join("s"), 1);
    let read = drive.start(&["s"], &CancellationToken::new());
    assert!(park.wait_until_parked(PATIENCE), "the read reaches the folder");
    drop(read);
    park.release();
    assert_eq!(hold::wait_until_released(&drive.volume_id, PATIENCE), Release::Released);
}

// ── A share ──────────────────────────────────────────────────────────

const SHARE_ROOT: &str = if cfg!(target_os = "macos") {
    "/Volumes/ground-share"
} else {
    "/media/ground-share"
};

/// A share that refuses some folders and goes away at others.
struct Share {
    inner: InMemoryVolume,
    refuses: Vec<String>,
    leaves_at: Option<String>,
}

type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

impl Volume for Share {
    cmdr_fs::plain_volume_answers!(plain =>
        delete_directory, resolved_path, backend_kind, links_land_last, listings_end_early, node_identity,
        reached_node, supports_local_fs_access, tells_links_apart, undecided_folder, unlisted_files,
        create_directory_errors_on_existing_dir, flush_writes, unknown_length_files,
    );
    fn name(&self) -> &str {
        self.inner.name()
    }
    fn root(&self) -> &AppPath {
        self.inner.root()
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        on_progress: Option<&'a (dyn Fn(ListingProgress) + Sync)>,
    ) -> Fut<'a, Result<Vec<FileEntry>, VolumeError>> {
        Box::pin(async move {
            let wire = path.wire().into_owned();
            if self.leaves_at.as_ref() == Some(&wire) {
                return Err(VolumeError::DeviceDisconnected("gone".into()));
            }
            if self.refuses.contains(&wire) {
                return Err(VolumeError::IoError {
                    message: "refused".into(),
                    raw_os_error: None,
                });
            }
            self.inner.list_directory(path, on_progress).await
        })
    }
    fn get_metadata<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<FileEntry, VolumeError>> {
        self.inner.get_metadata(path)
    }
    fn exists<'a>(&'a self, path: &'a AppPath) -> Fut<'a, bool> {
        self.inner.exists(path)
    }
    fn is_directory<'a>(&'a self, path: &'a AppPath) -> Fut<'a, Result<bool, VolumeError>> {
        self.inner.is_directory(path)
    }
}

/// A share holding `paths`, folders by their `/` at the end.
fn share(volume_id: VolumeId, paths: &[&str], refuses: &[&str], leaves_at: Option<&str>) -> Drive {
    let at = |path: &str| format!("{SHARE_ROOT}/{}", path.trim_end_matches('/'));
    let entries = paths
        .iter()
        .map(|path| {
            let is_folder = path.ends_with('/');
            let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
            FileEntry {
                size: (!is_folder).then_some(7),
                ..FileEntry::test_row(name, at(path), is_folder, false)
            }
        })
        .collect();
    let volume = Share {
        inner: InMemoryVolume::with_entries("Share", entries).with_root(SHARE_ROOT),
        refuses: refuses.iter().map(|path| at(path)).collect(),
        leaves_at: leaves_at.map(at),
    };
    Drive::new(volume_id, SHARE_ROOT, Arc::new(volume), true)
}

#[test]
fn a_share_is_read_through_its_volume_and_gets_no_index() {
    let drive = share(
        test_volume_id("ground-share-test"),
        &[
            "s/",
            "s/a.txt",
            "s/deep/",
            "s/deep/b.txt",
            "s/@eaDir/",
            "s/@eaDir/thumb.jpg",
        ],
        &[],
        None,
    );
    let found = drive.read(&["s"]);
    let expected = ["a.txt", "deep", "deep/b.txt", "@eaDir"].map(|name| drive.path(&format!("s/{name}")));
    assert_eq!(found.paths(), expected.into_iter().collect());
    assert_eq!(found.named("b.txt").parent, found.named("deep").id);
    assert_eq!(found.named("b.txt").entry.logical_size, Some(7));
    // A NAS's own folder is named and never entered.
    let folder = found.named("@eaDir").id;
    assert_eq!(
        found.unread,
        [(folder, drive.path("s/@eaDir"), UnreadableCause::Declined)]
    );
    assert!(found.outcome.finished && !found.outcome.abandoned_ground);
    assert!(!drive.has_an_index());
}

#[test]
fn a_whole_share_is_read_from_its_root() {
    // The in-memory volume has no entry for its own root, as some backends don't.
    let drive = share(
        test_volume_id("ground-share-root-test"),
        &["a.txt", "deep/", "deep/b.txt"],
        &[],
        None,
    );
    let roots = vec![GroundRoot {
        path: SHARE_ROOT.to_string(),
        known: false,
    }];
    let read = drive
        .index
        .read_ground(&drive.volume_id, roots, &CancellationToken::new())
        .expect("the share can be read");
    let found = Found::of(read);
    assert_eq!(found.outcome.failed_roots, [""; 0]);
    assert_eq!(found.paths().len(), 3, "{:?}", found.paths());
}

#[test]
fn a_folder_the_share_wont_list_is_named_and_the_rest_is_read() {
    let drive = share(
        test_volume_id("ground-share-refusal-test"),
        &["s/", "s/no/", "s/no/x", "s/yes/", "s/yes/deep/", "s/yes/deep/y"],
        &["s/no"],
        None,
    );
    let found = drive.read(&["s"]);
    assert!(found.paths().contains(&drive.path("s/yes/deep/y")));
    assert_eq!(
        found.unread,
        [(found.named("no").id, drive.path("s/no"), UnreadableCause::Abandoned)]
    );
    assert!(found.outcome.finished && found.outcome.abandoned_ground);
}

#[test]
fn a_share_that_goes_away_cuts_the_read_short_and_condemns_nothing() {
    let drive = share(
        test_volume_id("ground-share-leaves-test"),
        &["s/", "s/no/", "s/z/", "s/z/deep/", "s/z/deep/y", "t/", "t/x"],
        &["s/no"],
        Some("s/z"),
    );
    let found = drive.read(&["s", "t"]);
    assert!(!found.outcome.finished);
    assert!(found.unread.is_empty(), "{:?}", found.unread);
    assert!(
        found.roots.iter().all(|root| root.path != drive.path("t")),
        "nothing after it is asked for"
    );
}

#[test]
fn a_root_the_share_wont_open_is_a_failed_root() {
    let drive = share(
        test_volume_id("ground-share-failed-root-test"),
        &["s/", "t/", "t/x"],
        &["s"],
        None,
    );
    let found = drive.read(&["s", "t"]);
    assert_eq!(found.outcome.failed_roots, [drive.path("s")]);
    assert!(found.outcome.finished, "the share is still there");
    assert!(found.paths().contains(&drive.path("t/x")));
}

#[test]
fn a_volume_that_isnt_there_is_refused() {
    let drive = share(test_volume_id("ground-absent-test"), &["s/"], &[], None);
    let refused = drive
        .index
        .read_ground(&test_volume_id("nobody"), Vec::new(), &CancellationToken::new());
    assert!(matches!(refused.err(), Some(IndexError::NotIndexed { .. })));
    wait_until(PATIENCE, "nothing to hold the volume", || {
        !hold::is_held(&test_volume_id("nobody"))
    });
}
