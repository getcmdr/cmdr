//! The starting tree on the real disk, and reading it back for the oracle.
//! Two folders side by side, each drawn from one name pool, in a scratch
//! folder; beside that folder, neighbors no program may touch. Every file's
//! bytes and every link's target are unique, and every date a fixed instant.
//! The pool and why: `DETAILS.md` § "The tree".

use std::collections::BTreeMap;
use std::fs::FileTimes;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cmdr_fs::app_path::{AppPath, AppPathBuf};
use cmdr_fs::disk as fs;
use cmdr_fs::testing::AppTestDir;

use super::super::program::Layout;
use super::super::scripted_volume::Side;
use super::super::world::{EPOCH, SplitMix, app};
use super::program::World;
use crate::testing::start_native_of;
use crate::transfer::volume::{Node, Snapshot};

/// The engine's one volume's name, which the snapshot keys its entries by.
pub(super) const DISK: &str = "scratch disk";

/// The names a side draws from, chosen to clash across the two: a `name (1)` a
/// Rename collides with, a name that's a file on one side and a folder on the
/// other. No two differ by case or Unicode form alone: a Mac's disk and
/// Windows' hold those as one name.
const POOL: [&str; 10] = [
    "notes.txt",
    "album/one.bin",
    "a",
    "x (1).txt",
    "album/two.bin",
    "a/notes.txt",
    "album/inner/deep.bin",
    "x.txt",
    "docs/a/x (1).txt",
    "docs/x.txt",
];

/// Where a side's links sit and what each leads to, relative to its own
/// folder: a file, a folder, nothing, and the folder the link is in. Two sit
/// on names the pool also draws, so they clash with a file and a folder.
const LINKS: [(&str, &str); 4] = [
    ("shortcut", "x.txt"),
    ("album", "inbox"),
    ("x.txt", "nothing here"),
    ("docs/again", "."),
];

/// The empty folder every side starts with.
const INBOX: &str = "inbox";

/// What sits beside the scratch folder: the pool's own names, so a path that
/// climbed one level too far would land on one.
const NEIGHBORS: [&str; 4] = ["left/notes.txt", "left/album/one.bin", "right/x.txt", "notes.txt"];

/// How long a stopped transfer's background cleanup may take, inside nextest's
/// cap for one test. Only one that leaves something behind for good waits it out.
pub(super) const CLEANED_BY: Duration = Duration::from_secs(5);

/// A side's folder in the scratch folder.
pub(super) fn side_folder(side: Side) -> &'static str {
    match side {
        Side::A => "/left",
        Side::B => "/right",
    }
}

/// The scratch folder, and the neighbors around it. Dropping it removes both.
pub(super) struct Disk {
    outer: AppTestDir,
    /// Everything beside the scratch folder, as [`Disk::build`] left it.
    beside: BTreeMap<PathBuf, Option<Vec<u8>>>,
    root: PathBuf,
    root_app: AppPathBuf,
}

/// One entry as a pick sees it: its path from the scratch folder's root
/// (`/left/notes.txt`), and whether it's a real folder.
pub(super) type Entry = (AppPathBuf, bool);

impl Disk {
    /// A fresh scratch folder holding `world`'s tree.
    pub(super) fn build(world: &World) -> Self {
        let outer = AppTestDir::new("local_sequences");
        let root_app = AppPathBuf::from_wire(&format!("{}/scratch", outer.app_path().wire()))
            .expect("a scratch path is an app path");
        let mut disk = Self {
            beside: BTreeMap::new(),
            root: start_native_of(&root_app),
            root_app,
            outer,
        };
        for name in NEIGHBORS {
            write_file(&disk.beside(name), name.as_bytes(), EPOCH);
        }
        disk.beside = disk.everything_beside();
        fs::create_dir(&disk.root).expect("the scratch folder is new");
        let left = picks(world, Side::A);
        let right = match world.layout {
            Layout::Mirrored => left.clone(),
            _ => picks(world, Side::B),
        };
        disk.seed(world, Side::A, &left);
        disk.seed(world, Side::B, &right);
        disk.assert_contents_unique();
        disk
    }

    /// The scratch folder, as the OS spells it.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// The scratch folder, as the engine's events spell it.
    pub(super) fn root_text(&self) -> String {
        self.root_app.wire().into_owned()
    }

    /// `path` (from the scratch folder's root) as a start takes it.
    pub(super) fn start_path(&self, path: &AppPath) -> AppPathBuf {
        AppPathBuf::from_wire(&format!("{}{}", self.root_app.wire(), path.wire())).expect("a scratch path")
    }

    /// A neighbor's path.
    fn beside(&self, name: &str) -> PathBuf {
        let path = AppPathBuf::from_wire(&format!("{}/{name}", self.outer.app_path().wire()));
        start_native_of(&path.expect("a neighbor's path"))
    }

    fn native(&self, path: &str) -> PathBuf {
        start_native_of(&self.start_path(app(path)))
    }

    fn seed(&self, world: &World, side: Side, picks: &[usize]) {
        let folder = side_folder(side);
        let tag = match side {
            Side::A => 'l',
            Side::B => 'r',
        };
        let mut rng = rng(world, side, 1);
        fs::create_dir_all(self.native(&format!("{folder}/{INBOX}"))).expect("the inbox is new");
        for &at in picks {
            // A small file, or one just past a copy's 1 MiB chunk.
            let len = match rng.below(12) {
                0 => 1024 * 1024 + 1,
                _ => 16 + usize::try_from(rng.below(48)).expect("a small size"),
            };
            let bytes = tagged(&format!("{tag}{at}|"), len);
            let date = EPOCH + rng.below(3 * 365 * 86_400);
            let path = self.native(&format!("{folder}/{}", POOL[at]));
            // A pick whose name (or folder's name) the tree holds as the other kind stays out.
            if fs::symlink_metadata(&path).is_err() && fs::create_dir_all(parent(&path)).is_ok() {
                write_file(&path, &bytes, date);
            }
        }
        if world.links && links_keep_their_text() {
            for (at, (name, target)) in LINKS.iter().enumerate() {
                let path = self.native(&format!("{folder}/{name}"));
                if rng.below(2) == 0
                    || fs::symlink_metadata(&path).is_ok()
                    || fs::create_dir_all(parent(&path)).is_err()
                {
                    continue;
                }
                // As many `./` as make this target's text its own: the oracle
                // tracks a link by it.
                let own = "./".repeat(1 + at + if side == Side::A { 0 } else { LINKS.len() });
                cmdr_fs::testing::symlink(format!("{own}{target}"), &path).expect("a scratch link");
            }
        }
    }

    /// Another program saves over the file at `path`, in place.
    pub(super) fn touch(&self, path: &AppPath, n: u8) {
        let bytes = tagged(&format!("touch{n}|"), 20 + usize::from(n));
        // After every seeded date, and still long before any operation starts.
        let date = EPOCH + 4 * 365 * 86_400 + u64::from(n);
        write_file(&self.native(&path.wire()), &bytes, date);
    }

    /// Every entry now, as the oracle reads it: paths from the scratch folder's
    /// root, dates in nanoseconds (the local engine compares them that finely), a
    /// link as a file holding its target's text ([`link_node_bytes`]).
    pub(super) fn snapshot(&self) -> Snapshot {
        let mut snapshot = Snapshot::new();
        snapshot.insert_volume(DISK);
        self.walk(|path, node, _| snapshot.insert(DISK, path, node));
        snapshot
    }

    /// The entries of `side`'s folder a step can pick: depth one and two, no
    /// scratch names, sorted.
    pub(super) fn entries(&self, side: Side) -> Vec<Entry> {
        self.user_entries(side, |depth| depth <= 2)
    }

    /// `side`'s regular files at any depth, sorted: what a touch picks from.
    pub(super) fn files(&self, side: Side) -> Vec<AppPathBuf> {
        let mut files = Vec::new();
        self.walk(|path, node, is_link| {
            if node.bytes().is_some() && !is_link && is_under(path, side) && !is_scratch(path) {
                files.push(app(path).to_owned());
            }
        });
        files.sort();
        files
    }

    /// The folders a step can send things to: `side`'s own, then every real
    /// folder in it, sorted.
    pub(super) fn folders(&self, side: Side) -> Vec<AppPathBuf> {
        let mut folders = vec![app(side_folder(side)).to_owned()];
        let inside = self.user_entries(side, |_| true);
        folders.extend(inside.into_iter().filter(|(_, is_dir)| *is_dir).map(|(path, _)| path));
        folders
    }

    fn user_entries(&self, side: Side, wanted: impl Fn(usize) -> bool) -> Vec<Entry> {
        let mut entries = Vec::new();
        self.walk(|path, node, _| {
            // `/left/album/one.bin` is at depth two.
            if is_under(path, side) && !is_scratch(path) && wanted(path.matches('/').count() - 1) {
                entries.push((app(path).to_owned(), matches!(node, Node::Dir)));
            }
        });
        entries.sort();
        entries
    }

    /// Every entry under the scratch folder: its path from there, its node, and
    /// whether it's a link. Never through a link.
    fn walk(&self, mut each: impl FnMut(&str, Node, bool)) {
        let mut folders = vec![(self.root.clone(), String::new())];
        while let Some((folder, text)) = folders.pop() {
            for entry in cmdr_fs::dir_read::read_dir(&folder).expect("a scratch folder lists") {
                let entry = entry.expect("a scratch entry reads");
                let (path, name) = (entry.path(), entry.file_name());
                let text = format!("{text}/{}", name.to_str().expect("a harness name is text"));
                let meta = fs::symlink_metadata(&path).expect("a scratch entry stats");
                if meta.is_dir() {
                    each(&text, Node::Dir, false);
                    folders.push((path, text));
                    continue;
                }
                let is_link = meta.file_type().is_symlink();
                let bytes = if is_link {
                    let target = fs::read_link(&path).expect("a scratch link reads");
                    link_node_bytes(target.to_str().expect("a harness target is text"))
                } else {
                    fs::read(&path).expect("a scratch file reads")
                };
                let modified = meta.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok());
                let modified = modified.and_then(|since| u64::try_from(since.as_nanos()).ok());
                each(&text, Node::File { bytes, modified }, is_link);
            }
        }
    }

    /// Waits out the engine's background cleanups after a stopped transfer: they
    /// run on a thread nothing waits for (`cancellable.rs`), so a snapshot taken
    /// at once would read half of one. What's still there after `patience` is the
    /// judge's to see.
    pub(super) fn wait_for_cleanups(&self, before: &Snapshot, patience: Duration) {
        let no_new_scratch = || {
            let mut new = false;
            self.walk_names(|path| new |= is_scratch(path) && before.get(DISK, path).is_none());
            !new
        };
        cmdr_fs::testing::holds_within(patience, no_new_scratch);
    }

    /// Every entry's path, passing over what goes while it looks.
    fn walk_names(&self, mut each: impl FnMut(&str)) {
        let mut folders = vec![(self.root.clone(), String::new())];
        while let Some((folder, text)) = folders.pop() {
            for entry in cmdr_fs::dir_read::read_dir(&folder).into_iter().flatten().flatten() {
                let text = format!("{text}/{}", entry.file_name().to_string_lossy());
                each(&text);
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push((entry.path(), text));
                }
            }
        }
    }

    /// The oracle tracks a file by its bytes, so two holding the same would let
    /// one's loss hide behind the other.
    fn assert_contents_unique(&self) {
        let snapshot = self.snapshot();
        let mut seen = std::collections::BTreeSet::new();
        for (_, path, bytes) in snapshot.files() {
            assert!(seen.insert(bytes), "world: the bytes at {path} are another file's too");
        }
    }

    /// Every folder (`None`) and file (its bytes) beside the scratch folder.
    fn everything_beside(&self) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut beside = BTreeMap::new();
        let mut folders = vec![self.outer.native().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in cmdr_fs::dir_read::read_dir(&folder).expect("the outer folder lists") {
                let path = entry.expect("an entry beside it reads").path();
                if path == self.root {
                    continue;
                }
                let is_folder = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
                beside.insert(path.clone(), (!is_folder).then(|| fs::read(&path).unwrap_or_default()));
                if is_folder {
                    folders.push(path);
                }
            }
        }
        beside
    }

    /// Panics unless everything beside the scratch folder is as [`build`](Self::build)
    /// left it: nothing gone, nothing changed, nothing new.
    pub(super) fn assert_neighbors_untouched(&self) {
        let now = self.everything_beside();
        let differs = |path: &&PathBuf| self.beside.get(*path) != now.get(*path);
        let changed: Vec<&PathBuf> = self.beside.keys().chain(now.keys()).filter(differs).collect();
        assert!(
            changed.is_empty() && fs::is_dir(&self.root),
            "{}: beside it, {changed:?} went, came, or changed",
            super::fence::OUT_OF_BOUNDS
        );
    }
}

/// Whether a link made here holds the very target it was given, so a program's
/// links can be told apart. Not on Windows, which spells the target its own way
/// and may ask a privilege to make one.
pub(super) fn links_keep_their_text() -> bool {
    let probe = AppTestDir::new("local_sequences_links");
    let link = AppPathBuf::from_wire(&format!("{}/link", probe.app_path().wire())).expect("a probe's path");
    let (link, target) = (start_native_of(&link), "././nothing here");
    cmdr_fs::testing::symlink(target, &link).is_ok()
        && fs::read_link(&link).is_ok_and(|held| held.as_os_str() == target)
}

fn is_under(path: &str, side: Side) -> bool {
    path.strip_prefix(side_folder(side))
        .is_some_and(|rest| rest.starts_with('/'))
}

fn is_scratch(path: &str) -> bool {
    path.split('/').any(cmdr_fs::staging::is_cmdr_scratch_name)
}

fn parent(path: &Path) -> &Path {
    path.parent().expect("a scratch path has a folder")
}

/// What the oracle holds for a link to `target`: its text at its own length, led
/// by a mark no file here starts with, so a link that came back as a file
/// holding its target's text is another content. A link the volume makes on Windows spells its `/`
/// as `\` and leads to the same place, and no target here holds a `\` of its own.
fn link_node_bytes(target: &str) -> Vec<u8> {
    let mut bytes = target.replace('\\', "/").into_bytes();
    if let Some(lead) = bytes.first_mut().filter(|lead| **lead == b'.') {
        *lead = b'@';
    }
    bytes
}

/// `len` bytes that start with `tag`.
fn tagged(tag: &str, len: usize) -> Vec<u8> {
    let mut bytes = tag.as_bytes().to_vec();
    bytes.resize(len.max(tag.len()), b'.');
    bytes
}

/// Writes `bytes` at `path` in place, dated `secs` after the epoch, making its folders.
fn write_file(path: &Path, bytes: &[u8], secs: u64) {
    fs::create_dir_all(parent(path)).expect("a seeded folder");
    let mut file = fs::create(path).expect("a seeded file");
    file.write_all(bytes).expect("a seeded file writes");
    let date: SystemTime = UNIX_EPOCH + Duration::from_secs(secs);
    file.set_times(FileTimes::new().set_modified(date))
        .expect("a seeded file takes its date");
}

/// `side`'s generator for one use of it (`stream`, so each use draws its own numbers).
fn rng(world: &World, side: Side, stream: u64) -> SplitMix {
    let side = match side {
        Side::A => 0xa,
        Side::B => 0xb,
    };
    SplitMix::new(u64::from(world.seed) << 16 | side << 8 | stream)
}

/// Which pool names `side` draws, in pool order.
fn picks(world: &World, side: Side) -> Vec<usize> {
    let depth = match world.layout {
        Layout::Flat => 1,
        Layout::Nested => 2,
        Layout::Deep | Layout::Mirrored => 3,
    };
    let mut rng = rng(world, side, 0);
    let mut allowed: Vec<usize> = (0..POOL.len())
        .filter(|&at| POOL[at].split('/').count() <= depth)
        .collect();
    while allowed.len() > usize::from(world.files) {
        let out = usize::try_from(rng.below(allowed.len() as u64)).expect("an index");
        allowed.remove(out);
    }
    allowed
}
