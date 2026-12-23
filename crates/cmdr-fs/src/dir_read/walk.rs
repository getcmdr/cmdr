//! [`walk`]: a depth-first, pre-order tree walk over [`super::read_dir`], shaped like
//! `walkdir`'s (which holds `std`'s panicking reader). The parts Cmdr uses: depth limits,
//! `filter_entry`, `skip_current_dir`, and an error that knows its depth.
//!
//! Each folder is read whole and closed before its first child is yielded, so a walk holds
//! at most one open folder stream, however deep it goes. Entries come in the order the OS
//! lists them. The root is followed when it's a link (as `walkdir`'s default); a link
//! below it never is.
//!
//! It yields each path once. A mounted share can list two items under one name, and a folder no
//! lookup finds ([`crate::listed_once`]); [`Walk::unreached`] names what it couldn't get to.

use std::ffi::OsStr;
use std::fmt::{self, Write as _};
use std::io;
use std::path::{Path, PathBuf};

use super::platform::{SizedListing, list_with_sizes};
use super::{FileType, ReadDir};
use crate::file_identity::{NodeStat, SeenNodes, SizedNode};
use crate::listed_once::{ListedOnce, is_listed};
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
    stack: Vec<std::vec::IntoIter<Result<WalkEntry, WalkError>>>,
    /// The folder just yielded, descended into on the next turn unless skipped.
    pending: Option<(PathBuf, usize)>,
    open: Opener,
    /// Asked for each folder first, until it answers that it isn't offered here.
    with_sizes: Option<SizedLister>,
    unreached: Vec<PathBuf>,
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

    /// The items the walk couldn't get to so far, by the path their row spells: a second row under
    /// one name (that path opens the first), and a folder its own path doesn't find. A caller that
    /// has to account for every item asks when the walk is done. A FILE no lookup finds is yielded,
    /// and its metadata read fails.
    pub fn unreached(&self) -> &[PathBuf] {
        &self.unreached
    }

    /// `level` without the rows whose path is an earlier row's.
    fn each_path_once(&mut self, mut level: Vec<Result<WalkEntry, WalkError>>) -> Vec<Result<WalkEntry, WalkError>> {
        let mut rows = ListedOnce::default();
        level.retain(|row| match row {
            Ok(entry) if rows.repeats(entry.file_name()) => {
                self.unreached.push(entry.path.clone());
                false
            }
            _ => true,
        });
        level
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
        match std::fs::metadata(&root) {
            Ok(meta) => {
                let is_link = std::fs::symlink_metadata(&root).is_ok_and(|m| m.file_type().is_symlink());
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

    /// Reads `dir` whole. Its stream closes before this returns, a refused close logged.
    fn read_level(&mut self, dir: &Path, depth: usize) -> Result<Vec<Result<WalkEntry, WalkError>>, WalkError> {
        if let Some(level) = self.level_with_sizes(dir, depth) {
            return Ok(level);
        }
        let listing = (self.open)(dir).map_err(|source| WalkError {
            path: dir.to_path_buf(),
            depth,
            source,
        })?;
        let child_depth = depth + 1;
        let mut out = Vec::new();
        for item in listing {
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
        Ok(out)
    }

    /// `dir` read whole off its bulk listing, or `None` when there's none to have: the ordinary
    /// listing then reads it from scratch and words any refusal.
    fn level_with_sizes(&mut self, dir: &Path, depth: usize) -> Option<Vec<Result<WalkEntry, WalkError>>> {
        #[cfg(any(test, feature = "testing"))]
        if crate::testing::plays_twins_in(dir) {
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
        let level = entries.into_iter().map(|entry| {
            let file_type = FileType(entry.kind);
            Ok(WalkEntry {
                path: dir.join(entry.name),
                depth: depth + 1,
                file_type,
                followed: false,
                path_is_symlink: file_type.is_symlink(),
                listed: Some(entry.node),
            })
        });
        Some(level.collect())
    }

    /// Notes `entry` for descent when it's a folder the depth limit lets in.
    fn arm_descent(&mut self, entry: &WalkEntry) {
        if entry.file_type.is_dir() && entry.depth < self.max_depth {
            self.pending = Some((entry.path.clone(), entry.depth));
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
                self.arm_descent(&entry);
                if self.min_depth == 0 {
                    return Some(Ok(entry));
                }
                continue;
            }
            if let Some((dir, depth)) = self.pending.take() {
                match self.read_level(&dir, depth) {
                    Ok(level) => {
                        let level = self.each_path_once(level);
                        self.stack.push(level.into_iter());
                    }
                    Err(e) if depth > 0 && e.source.kind() == io::ErrorKind::NotFound && is_listed(&dir) => {
                        self.unreached.push(dir);
                    }
                    Err(e) => return Some(Err(e)),
                }
                continue;
            }
            let item = match self.stack.last_mut()?.next() {
                Some(item) => item,
                None => {
                    self.stack.pop();
                    continue;
                }
            };
            match item {
                Ok(entry) => {
                    self.arm_descent(&entry);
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
            std::fs::metadata(&self.path)
        } else {
            std::fs::symlink_metadata(&self.path)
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
            NodeStat::lstat(&self.path)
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
