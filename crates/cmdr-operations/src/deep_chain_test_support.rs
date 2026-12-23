//! [`ChainVolume`]: a folder chain of any depth, for the cells that prove a walk
//! keeps its depth on the heap (#1541).
//!
//! A local tree stops near 500 levels (macOS's 1,024-byte `PATH_MAX`), and a
//! debug walk's frames often fit that on a 2 MiB worker. A remote has no such
//! limit, so these cells walk a chain deeper than any frame-per-level walk
//! survives. Each listing costs one row, where `InMemoryVolume`'s scans its whole
//! store. And ❌ no call takes a path apart: at 3,000 levels a path is 6,000
//! characters, so reading it name by name in every call made the cell's time grow
//! with the square of the depth (seconds, near the 8 s cap, #2304). The chain holds
//! its longest path once, and any other is a prefix of it, so its length says its
//! level.

use cmdr_fs::app_path::AppPath;
use cmdr_fs::entry::FileEntry;
use cmdr_fs::volume::{Volume, VolumeError};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The chain's top folder: `/deep`, then `depth` nested `d` folders, with one
/// [`BOTTOM_FILE`] in the deepest.
pub(crate) const TOP: &str = "/deep";
/// The one file, at the bottom of the chain.
pub(crate) const BOTTOM_FILE: &str = "bottom.txt";
/// Its size, so a scan's byte total names it.
pub(crate) const BOTTOM_SIZE: u64 = 6;

/// `/deep/d/d/…`, read-only but for counting deletes: a delete succeeds and is
/// counted, and the chain still lists as it did (each walk lists a folder before
/// it deletes what's in it).
pub(crate) struct ChainVolume {
    /// The deepest folder's path. Every folder of the chain is a prefix of it.
    deepest: String,
    root: &'static AppPath,
    deletes: AtomicUsize,
}

/// One level's text.
const LEVEL: &str = "/d";

/// What sits at a path of the chain.
#[derive(Clone, Copy)]
enum Node {
    Folder,
    Bottom,
}

impl ChainVolume {
    pub(crate) fn new(depth: usize) -> Self {
        Self {
            deepest: format!("{TOP}{}", LEVEL.repeat(depth)),
            root: AppPath::from_normalized("/").expect("the root is canonical"),
            deletes: AtomicUsize::new(0),
        }
    }

    /// Deletes of every kind so far.
    pub(crate) fn deletes(&self) -> usize {
        self.deletes.load(Ordering::Relaxed)
    }

    /// What `path` is, by one comparison with the chain's own text.
    fn node(&self, path: &str) -> Option<Node> {
        if let Some(below) = self.deepest.strip_prefix(path) {
            let whole_levels = path.len() >= TOP.len() && below.len().is_multiple_of(LEVEL.len());
            return whole_levels.then_some(Node::Folder);
        }
        let below = path.strip_prefix(&*self.deepest)?;
        (below.strip_prefix('/') == Some(BOTTOM_FILE)).then_some(Node::Bottom)
    }

    /// The path of the one entry in the folder at `path`.
    fn child_of(&self, path: &str) -> String {
        match self.deepest.get(..path.len() + LEVEL.len()) {
            Some(child) => child.to_owned(),
            None => format!("{path}/{BOTTOM_FILE}"),
        }
    }

    fn entry(path: &str, node: Node) -> FileEntry {
        let name = path.rsplit('/').next().unwrap_or_default();
        match node {
            Node::Folder => FileEntry::test_row(name, path, true, false),
            Node::Bottom => FileEntry {
                size: Some(BOTTOM_SIZE),
                ..FileEntry::test_row(name, path, false, false)
            },
        }
    }

    fn deleted(&self, path: &AppPath) -> Result<(), VolumeError> {
        self.node(path.as_str())
            .ok_or_else(|| VolumeError::NotFound(path.as_str().to_owned()))?;
        self.deletes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

impl Volume for ChainVolume {
    fn name(&self) -> &str {
        "Chain"
    }
    fn root(&self) -> &AppPath {
        self.root
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
    fn list_directory<'a>(
        &'a self,
        path: &'a AppPath,
        _on_progress: Option<&'a (dyn Fn(cmdr_fs::volume::ListingProgress) + Sync)>,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<FileEntry>, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            let Some(Node::Folder) = self.node(path.as_str()) else {
                return Err(VolumeError::NotFound(path.as_str().to_owned()));
            };
            let child = self.child_of(path.as_str());
            let node = self.node(&child).expect("the chain's own child");
            Ok(vec![Self::entry(&child, node)])
        })
    }
    fn get_metadata<'a>(
        &'a self,
        path: &'a AppPath,
    ) -> Pin<Box<dyn Future<Output = Result<FileEntry, VolumeError>> + Send + 'a>> {
        Box::pin(async move {
            self.node(path.as_str())
                .map(|node| Self::entry(path.as_str(), node))
                .ok_or_else(|| VolumeError::NotFound(path.as_str().to_owned()))
        })
    }
    fn delete<'a>(&'a self, path: &'a AppPath) -> Pin<Box<dyn Future<Output = Result<(), VolumeError>> + Send + 'a>> {
        Box::pin(async move { self.deleted(path) })
    }
}
