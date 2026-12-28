//! [`walk`]: a depth-first, pre-order tree walk over [`super::read_dir`], shaped like
//! `walkdir`'s (which holds `std`'s panicking reader). The parts Cmdr uses: depth limits,
//! `filter_entry`, `skip_current_dir`, and an error that knows its depth.
//!
//! Each folder is read whole and closed before its first child is yielded, so a walk holds
//! at most one open folder stream, however deep it goes. Entries come in the order the OS
//! lists them. The root is followed when it's a link (as `walkdir`'s default); a link
//! below it never is.
//!
//! On a mount whose listings call a link the folder it points to, a folder the walk is already
//! inside is left out, neither yielded nor walked ([`crate::dir_read::hidden_loops`]);
//! [`Walk::loops_left_out`] says how many.
//!
//! It yields each path once. A mounted share can list two items under one name, and a folder no
//! lookup finds ([`crate::listed_once`]); [`Walk::unreached`] names what it couldn't get to.

use std::ffi::{OsStr, OsString};
use std::fmt::{self, Write as _};
use std::io;
use std::path::{Path, PathBuf};

use super::platform::{SizedListing, list_with_sizes};
use super::{FileType, ReadDir, lstat_listed};
use crate::dir_read::hidden_loops::{Entering, FolderFacts, LoopGuard, Place, too_deep_error};
use crate::file_identity::{NodeStat, SeenNodes, SizedNode};
use crate::listed_once::{ListedOnce, is_out_of_reach, still_repeated};
use crate::log_error::{ErrorLogText, ErrorText, write_plain};
use crate::log_private::LogPrivate;

/// Opens one folder of the walk. Production's is [`super::read_dir`]; a test swaps in one
/// whose close the OS refuses.
type Opener = fn(&Path) -> io::Result<ReadDir>;

fn open_default(path: &Path) -> io::Result<ReadDir> {
    super::read_dir(path)
}

/// Lists one folder with its entries' sizes and ids. Production's is the platform's; a test
/// swaps in one that answers what it needs.
type SizedLister = fn(&Path) -> SizedListing;

/// [`walk`] for a walk that totals sizes: the same entries, in the same order, where a file's
/// [`WalkEntry::sized`] comes off its folder's bulk listing wherever the OS and the filesystem
/// offer one (Windows), so the walk opens no file. A folder that won't list that way is read as
/// [`walk`] reads it.
pub fn walk_sizes<P: AsRef<Path>>(root: P) -> Walk {
    Walk {
        with_sizes: Some(list_with_sizes),
        ..walk(root)
    }
}

/// Walks `root` and everything under it, `root` itself first at depth 0.
pub fn walk<P: AsRef<Path>>(root: P) -> Walk {
    Walk {
        root: Some(root.as_ref().to_path_buf()),
        min_depth: 0,
        max_depth: usize::MAX,
        stack: Vec::new(),
        pending: None,
        open: open_default,
        with_sizes: None,
        guard: LoopGuard::default(),
        loops_left_out: 0,
        unreached: Vec::new(),
    }
}

/// The walk's iterator. See [`walk`].
pub struct Walk {
    /// The root, until it's been yielded.
    root: Option<PathBuf>,
    min_depth: usize,
    max_depth: usize,
    /// One level per folder being walked, each read whole.
    stack: Vec<Level>,
    /// The folder just yielded, descended into on the next turn unless skipped.
    pending: Option<Pending>,
    open: Opener,
    /// Asked for each folder first, until it answers that it isn't offered here.
    with_sizes: Option<SizedLister>,
    guard: LoopGuard,
    loops_left_out: usize,
    unreached: Vec<PathBuf>,
}

type Entries = Vec<Result<WalkEntry, WalkError>>;

/// A folder being walked: what's left of it, and where it sits on a mount that may hide links.
struct Level {
    entries: std::vec::IntoIter<Result<WalkEntry, WalkError>>,
    place: Option<Place>,
}

/// A folder to go into next.
struct Pending {
    dir: PathBuf,
    depth: usize,
    /// Known already when the folder above it sits on a mount that may hide links.
    place: Option<Place>,
}

/// What [`Walk::check`] says of a folder an entry names.
enum Checked {
    Fine(Option<Place>),
    Loop,
    TooDeep,
}

impl Walk {
    /// Yields nothing shallower than `depth` (it still walks through it).
    pub fn min_depth(mut self, depth: usize) -> Self {
        self.min_depth = depth;
        self
    }

    /// Goes no deeper than `depth`: a folder at `depth` is yielded, its contents aren't.
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Yields only entries `keep` accepts, and doesn't walk into a refused folder.
    pub fn filter_entry<P: FnMut(&WalkEntry) -> bool>(self, keep: P) -> FilterEntry<P> {
        FilterEntry { walk: self, keep }
    }

    /// Skips the rest of the folder last yielded: its contents if it was a folder, or else
    /// its remaining siblings (as `walkdir`'s).
    pub fn skip_current_dir(&mut self) {
        if self.pending.take().is_none() {
            self.stack.pop();
        }
    }

    /// How many folders the walk left out so far because they lead back to one it was already
    /// inside. A caller that has to account for every item (a move keeps its source) asks when
    /// the walk is done.
    pub fn loops_left_out(&self) -> usize {
        self.loops_left_out
    }

    /// The items the walk couldn't get to so far, by the path their row spells: a second row under
    /// one name (that path opens the first), and a folder its own path doesn't find. A caller that
    /// has to account for every item asks when the walk is done. A FILE no lookup finds is yielded,
    /// and its metadata read fails.
    pub fn unreached(&self) -> &[PathBuf] {
        &self.unreached
    }

    #[cfg(all(unix, test))]
    pub(super) fn opening_with(mut self, open: Opener) -> Self {
        self.open = open;
        self
    }

    #[cfg(test)]
    pub(super) fn listing_sizes_with(mut self, list: SizedLister) -> Self {
        self.with_sizes = Some(list);
        self
    }

    fn root_entry(&mut self, root: PathBuf) -> Result<WalkEntry, WalkError> {
        match crate::disk::metadata(&root) {
            Ok(meta) => {
                let is_link = crate::disk::symlink_metadata(&root).is_ok_and(|m| m.file_type().is_symlink());
                Ok(WalkEntry {
                    path: root,
                    depth: 0,
                    file_type: meta.file_type().into(),
                    followed: true,
                    path_is_symlink: is_link,
                    listed: None,
                })
            }
            Err(source) => Err(WalkError {
                path: root,
                depth: 0,
                source,
            }),
        }
    }

    /// Reads the pending folder whole, each path once ([`Self::unreached`] keeps the rest). Its
    /// stream closes before this returns, a refused close logged.
    fn read_level(&mut self, pending: Pending) -> Result<Level, WalkError> {
        let Pending { dir, depth, place } = pending;
        if let Some(entries) = self.level_with_sizes(&dir, depth) {
            // The bulk listing is Windows', where the walk's root settles this for the whole walk.
            let place = place.or_else(|| self.guard.start(&dir, None));
            return Ok(Level::of(entries, place));
        }
        let listing = (self.open)(&dir).map_err(|source| WalkError {
            path: dir.clone(),
            depth,
            source,
        })?;
        let place = place.or_else(|| self.guard.start(&dir, listing.device()));
        Ok(Level::of(self.entries_of(listing, &dir, depth), place))
    }

    fn entries_of(&mut self, listing: ReadDir, dir: &Path, depth: usize) -> Entries {
        let child_depth = depth + 1;
        let mut out = Vec::new();
        let mut rows = ListedOnce::default();
        let mut repeated = Vec::new();
        for item in listing {
            if let Ok(entry) = &item
                && rows.repeats(entry.file_name_ref())
            {
                repeated.push(entry.file_name());
                continue;
            }
            out.push(match item {
                Ok(entry) => match entry.file_type() {
                    Ok(file_type) => Ok(WalkEntry {
                        path: entry.path(),
                        depth: child_depth,
                        file_type,
                        followed: false,
                        path_is_symlink: file_type.is_symlink(),
                        listed: None,
                    }),
                    Err(source) => Err(WalkError {
                        path: entry.path(),
                        depth: child_depth,
                        source,
                    }),
                },
                Err(source) => Err(WalkError {
                    path: dir.to_path_buf(),
                    depth: child_depth,
                    source,
                }),
            });
        }
        self.note_repeated(dir, repeated);
        out
    }

    /// Keeps the rows that name an item no path reaches ([`Self::unreached`]).
    fn note_repeated(&mut self, dir: &Path, repeated: Vec<OsString>) {
        let confirmed = still_repeated(dir, repeated);
        self.unreached.extend(confirmed.into_iter().map(|name| dir.join(name)));
    }

    /// `dir` read whole off its bulk listing, or `None` when there's none to have: the ordinary
    /// listing then reads it from scratch and words any refusal.
    fn level_with_sizes(&mut self, dir: &Path, depth: usize) -> Option<Entries> {
        #[cfg(any(test, feature = "testing"))]
        if crate::dir_read::hidden_loops::played::plays(dir)
            || crate::testing::plays_twins_in(dir)
            || crate::testing::unreadable_folder::refuse_listing(dir).is_err()
        {
            return None;
        }
        let entries = match (self.with_sizes?)(dir) {
            SizedListing::Listed(entries) => entries,
            SizedListing::Failed => return None,
            SizedListing::NotOffered => {
                // The next folder's filesystem would answer the same: no open wasted on asking.
                self.with_sizes = None;
                return None;
            }
        };
        let mut rows = ListedOnce::default();
        let mut repeated = Vec::new();
        let mut level = Vec::with_capacity(entries.len());
        for entry in entries {
            if rows.repeats(&entry.name) {
                repeated.push(entry.name);
                continue;
            }
            let path = dir.join(&entry.name);
            let file_type = FileType(entry.kind);
            level.push(Ok(WalkEntry {
                path,
                depth: depth + 1,
                file_type,
                followed: false,
                path_is_symlink: file_type.is_symlink(),
                listed: Some(entry.node),
            }));
        }
        self.note_repeated(dir, repeated);
        Some(level)
    }

    /// Whether `entry` may be walked, by where the folder listing it sits.
    fn check(&mut self, entry: &WalkEntry) -> Checked {
        let Some(above) = self.stack.last().and_then(|level| level.place.as_ref()) else {
            return Checked::Fine(None);
        };
        if !entry.file_type.is_dir() {
            return Checked::Fine(None);
        }
        // Off the bulk listing where it names the folder, else one `lstat`.
        let facts = match entry.listed.as_ref().and_then(FolderFacts::listed) {
            Some(facts) => facts,
            None => lstat_listed(&entry.path)
                .as_ref()
                .map_or(FolderFacts::UNKNOWN, FolderFacts::from),
        };
        match self.guard.enter(Some(above), &entry.path, None, &facts) {
            Entering::Into(place) => Checked::Fine(place),
            Entering::LoopsBack => Checked::Loop,
            Entering::TooDeep => Checked::TooDeep,
        }
    }

    /// Notes `entry` for descent when it's a folder the depth limit lets in.
    fn arm_descent(&mut self, entry: &WalkEntry, place: Option<Place>) {
        if entry.file_type.is_dir() && entry.depth < self.max_depth {
            self.pending = Some(Pending {
                dir: entry.path.clone(),
                depth: entry.depth,
                place,
            });
        }
    }
}

impl Level {
    fn of(entries: Entries, place: Option<Place>) -> Self {
        Self {
            entries: entries.into_iter(),
            place,
        }
    }
}

impl Iterator for Walk {
    type Item = Result<WalkEntry, WalkError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(root) = self.root.take() {
                let entry = match self.root_entry(root) {
                    Ok(entry) => entry,
                    Err(e) => return Some(Err(e)),
                };
                self.arm_descent(&entry, None);
                if self.min_depth == 0 {
                    return Some(Ok(entry));
                }
                continue;
            }
            if let Some(pending) = self.pending.take() {
                match self.read_level(pending) {
                    Ok(level) => self.stack.push(level),
                    Err(e) if e.depth > 0 && is_out_of_reach(&e.path, &e.source) => {
                        self.unreached.push(e.path);
                    }
                    Err(e) => return Some(Err(e)),
                }
                continue;
            }
            let item = match self.stack.last_mut()?.entries.next() {
                Some(item) => item,
                None => {
                    self.stack.pop();
                    continue;
                }
            };
            match item {
                Ok(entry) => {
                    match self.check(&entry) {
                        Checked::Fine(place) => self.arm_descent(&entry, place),
                        Checked::Loop => {
                            self.loops_left_out += 1;
                            continue;
                        }
                        Checked::TooDeep => {
                            return Some(Err(WalkError {
                                path: entry.path,
                                depth: entry.depth,
                                source: too_deep_error(),
                            }));
                        }
                    }
                    if entry.depth >= self.min_depth {
                        return Some(Ok(entry));
                    }
                }
                Err(e) => return Some(Err(e)),
            }
        }
    }
}

/// [`Walk::filter_entry`]'s iterator.
pub struct FilterEntry<P> {
    walk: Walk,
    keep: P,
}

impl<P> FilterEntry<P> {
    /// As [`Walk::skip_current_dir`].
    pub fn skip_current_dir(&mut self) {
        self.walk.skip_current_dir();
    }

    /// As [`Walk::loops_left_out`].
    pub fn loops_left_out(&self) -> usize {
        self.walk.loops_left_out
    }

    /// As [`Walk::unreached`]. ❗ What `keep` would have refused is named too.
    pub fn unreached(&self) -> &[PathBuf] {
        self.walk.unreached()
    }
}

impl<P: FnMut(&WalkEntry) -> bool> Iterator for FilterEntry<P> {
    type Item = Result<WalkEntry, WalkError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            match self.walk.next()? {
                Ok(entry) if !(self.keep)(&entry) => {
                    if entry.file_type.is_dir() {
                        // Only a folder armed a descent; a refused file must not skip its
                        // siblings.
                        self.walk.pending = None;
                    }
                }
                other => return Some(other),
            }
        }
    }
}

/// One entry of a walk.
#[derive(Debug, Clone)]
pub struct WalkEntry {
    path: PathBuf,
    depth: usize,
    file_type: FileType,
    /// Whether `metadata` follows a link: true for the root only.
    followed: bool,
    path_is_symlink: bool,
    /// What its folder's bulk listing said of it, on a [`walk_sizes`] that got one.
    listed: Option<SizedNode>,
}

impl WalkEntry {
    /// The entry's full path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The entry's full path, owned.
    pub fn into_path(self) -> PathBuf {
        self.path
    }

    /// The entry's name (for a root with no name, like `/`, the whole path).
    pub fn file_name(&self) -> &OsStr {
        self.path.file_name().unwrap_or(self.path.as_os_str())
    }

    /// How far below the root it sits; the root is 0.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// What it is. For a root that's a link, what the link points at.
    pub fn file_type(&self) -> FileType {
        self.file_type
    }

    /// Whether the path itself is a link (a followed root's [`Self::file_type`] isn't).
    pub fn path_is_symlink(&self) -> bool {
        self.path_is_symlink
    }

    /// Its metadata: following the link for the root, not following one anywhere else.
    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        if self.followed {
            crate::disk::metadata(&self.path)
        } else {
            crate::disk::symlink_metadata(&self.path)
        }
    }

    /// Its metadata with the node's id and link count, following exactly where
    /// [`Self::metadata`] does: the read a size walk's hardlink dedup takes, so the facts
    /// describe the item the walk counts (a selected link to a file sizes as the file).
    /// ❌ Never `NodeStat::lstat(entry.path())`: it reads a followed root's link instead.
    pub fn node_stat(&self) -> io::Result<NodeStat> {
        if self.followed {
            NodeStat::stat(&self.path)
        } else {
            lstat_listed(&self.path)
        }
    }

    /// Its size and node, for a walk that totals sizes, following as [`Self::metadata`] does:
    /// off its folder's bulk listing on a [`walk_sizes`] that got one (no call at all), else
    /// [`Self::node_stat`]. ❗ A listed size is the folder's record of it, which lags a file
    /// another program holds open for writing (the root is always read itself): `DETAILS.md` § "A size walk lists in bulk".
    pub fn sized(&self) -> io::Result<SizedNode> {
        match self.listed {
            Some(listed) => Ok(listed),
            None => Ok(SizedNode::from(&self.node_stat()?)),
        }
    }

    /// Whether `sized`, this entry's own, is the first name of its file that a walk keeping
    /// `seen` meets, so a hard-linked file's bytes count once. A bulk listing carries no link
    /// count, so this reads the file's own, but only when its node came up before.
    pub fn is_first_sighting(&self, sized: &SizedNode, seen: &mut SeenNodes) -> bool {
        seen.first_sighting(sized, || self.node_stat().ok()?.link_count())
    }
}

/// A walk couldn't read an entry or a folder.
#[derive(Debug)]
pub struct WalkError {
    path: PathBuf,
    depth: usize,
    source: io::Error,
}

impl WalkError {
    /// The path it couldn't read.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The depth of the entry it's about: a folder that wouldn't open carries its own depth.
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// The OS's error.
    pub fn io_error(&self) -> &io::Error {
        &self.source
    }

    /// The OS's error, owned.
    pub fn into_io_error(self) -> io::Error {
        self.source
    }
}

impl From<WalkError> for io::Error {
    fn from(e: WalkError) -> Self {
        e.source
    }
}

impl fmt::Display for WalkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_plain(self, f)
    }
}

impl ErrorLogText for WalkError {
    fn write_log_text(&self, out: &mut ErrorText<'_>) -> fmt::Result {
        out.write_str("IO error for operation on ")?;
        out.value(LogPrivate::path(self.path.as_os_str()))?;
        write!(out, ": {}", self.source)
    }
}

impl std::error::Error for WalkError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}
