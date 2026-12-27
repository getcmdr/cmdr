//! The directory tree an archive's entries imply: its nodes, and the pure builder that places each
//! accepted entry, resolves collisions, and holds the caps on nodes and path bytes.

use std::collections::HashMap;
use std::sync::Arc;

use super::super::error::ArchiveError;
use super::super::raw::PathBudget;
use super::super::unlisted::UnlistedFiles;

/// One node in the synthetic tree: a file, a directory (explicit or implied),
/// or a symlink. Archive-native — the volume layer maps this onto `FileEntry`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveNode {
    /// Final path component (the display name).
    pub name: String,
    /// Full inner path relative to the archive root, `/`-separated, no leading
    /// or trailing slash. The root directory is the empty string.
    pub path: String,
    /// Whether this node is a directory, explicit in the archive or implied by
    /// a deeper entry's path.
    pub is_dir: bool,
    /// Whether the archive recorded this entry as a symlink.
    pub is_symlink: bool,
    /// Uncompressed size in bytes. `None` for directories (synthetic dirs have
    /// no size; explicit dir entries carry a zero size we still report as None).
    pub size: Option<u64>,
    /// Compressed size in bytes. `None` for directories.
    pub compressed_size: Option<u64>,
    /// Last-modified time as a Unix timestamp in seconds. `None` for synthetic
    /// directories (inferred, so no real timestamp).
    pub modified: Option<i64>,
    /// Whether extracting this entry is blocked because it's encrypted.
    pub encrypted: bool,
    /// The POSIX permission bits (`0o777` and below) the archive recorded, when
    /// it recorded any. `None` for a synthetic directory and for a format or a
    /// writer that stores no unix mode, which is the honest answer: a
    /// Windows-made zip knows about a read-only flag and nothing else.
    ///
    /// The volume layer maps this onto `FileEntry::permissions`, and the copy
    /// engine puts it on what an extract writes, so a `None` guessed at as
    /// `0o644` would be a claim about the source that nobody made.
    pub mode: Option<u32>,
}

/// What the tree holds for one node. Its path is the map key and its name the
/// path's last part, so a path is stored once however many places name it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NodeFacts {
    pub(super) is_dir: bool,
    pub(super) is_symlink: bool,
    pub(super) size: Option<u64>,
    pub(super) compressed_size: Option<u64>,
    pub(super) modified: Option<i64>,
    pub(super) encrypted: bool,
    pub(super) mode: Option<u32>,
}

impl NodeFacts {
    /// A directory dated `modified` (`None` for one only implied by a deeper
    /// entry's path). Nothing recorded a mode for a synthesized one.
    fn dir(modified: Option<i64>) -> Self {
        Self {
            is_dir: true,
            is_symlink: false,
            size: None,
            compressed_size: None,
            modified,
            encrypted: false,
            mode: None,
        }
    }

    /// The node as callers see it, at `path`.
    pub(super) fn at(&self, path: &str) -> ArchiveNode {
        ArchiveNode {
            name: leaf_name(path).to_string(),
            path: path.to_string(),
            is_dir: self.is_dir,
            is_symlink: self.is_symlink,
            size: self.size,
            compressed_size: self.compressed_size,
            modified: self.modified,
            encrypted: self.encrypted,
            mode: self.mode,
        }
    }
}

/// The lightweight, pure input to [`build_tree`]: one accepted entry, already
/// sanitized. Decoupled from `rc_zip::Entry` so the tree builder can be tested
/// with hand-built seeds (no zip bytes, no field-heavy `Entry` construction).
#[derive(Debug, Clone)]
pub(super) struct NodeSeed {
    /// Sanitized inner path: non-empty, no leading/trailing slash, no `..`.
    pub(super) path: Arc<str>,
    pub(super) facts: NodeFacts,
}

/// The built tree: every node by inner path (files and dirs, the root `""`
/// included), plus each directory's child paths, pre-sorted directories-first
/// then by case-insensitive name.
pub(super) type BuiltTree = (HashMap<Arc<str>, NodeFacts>, HashMap<Arc<str>, Vec<Arc<str>>>);

/// Builds the directory tree from accepted entry seeds. Pure — no I/O — so the
/// synthetic-dir logic (implied ancestors, explicit-vs-implied, collisions) is
/// unit-tested directly. `TooManyItems` past `max_nodes` nodes, `PathsTooLong`
/// past `paths`. Notes each file that got no node in `unlisted`.
pub(super) fn build_tree(
    seeds: Vec<NodeSeed>,
    max_nodes: usize,
    mut paths: PathBudget,
    unlisted: &mut UnlistedFiles,
) -> Result<BuiltTree, ArchiveError> {
    let mut tree = Tree::default();
    tree.nodes.insert(Arc::from(""), NodeFacts::dir(None));

    for seed in seeds {
        let held = tree.path_bytes;
        tree.place(seed, unlisted);

        // Backstops against the many-entries amplification axis: refuse an
        // oversized tree rather than risk an OOM. One seed adds at most
        // MAX_COMPONENT_DEPTH nodes, each path within MAX_ENTRY_PATH_BYTES, so we
        // overshoot a cap by a bounded margin before catching it here.
        if tree.nodes.len() > max_nodes {
            return Err(ArchiveError::TooManyItems { max: max_nodes });
        }
        paths.take(tree.path_bytes - held)?;
    }

    tree.sort_children();
    Ok((tree.nodes, tree.children))
}

/// A directory tree being built. Every path in it is one shared string.
// DEFAULT-OK: an empty tree, which `build_tree` gives its root.
#[derive(Default)]
struct Tree {
    nodes: HashMap<Arc<str>, NodeFacts>,
    children: HashMap<Arc<str>, Vec<Arc<str>>>,
    /// The length of every node's path, summed.
    path_bytes: usize,
}

impl Tree {
    /// Places one entry and the ancestors its path implies, or notes a file with no place left
    /// in `unlisted`.
    fn place(&mut self, seed: NodeSeed, unlisted: &mut UnlistedFiles) {
        // Path collisions are resolved first-writer-wins. If an ancestor path is
        // already a FILE, this entry can't be placed under it — drop it rather
        // than leaving it as an unreachable orphan.
        if !self.ensure_ancestors(&seed.path) {
            if !seed.facts.is_dir {
                unlisted.note(&seed.path);
            }
            return;
        }
        if seed.facts.is_dir {
            // Create the dir, or upgrade an implied one with its real mtime. If a
            // file already holds this exact path, `upsert_dir` returns false and
            // the file wins — drop the dir entry.
            self.upsert_dir(&seed.path, seed.facts.modified);
            return;
        }
        match self.nodes.get_mut(&seed.path) {
            // Yield to an existing directory at this path (the directory, with
            // children, wins).
            Some(node) if node.is_dir => unlisted.note(&seed.path),
            // An earlier file of the same name: the later duplicate wins.
            Some(node) => *node = seed.facts,
            None => self.insert(seed.path, seed.facts),
        }
    }

    /// Ensures every ancestor directory of `path` exists as a synthetic dir node,
    /// shallowest-first, so a parent is always created before its child. Returns
    /// `false` if an ancestor path is already occupied by a FILE (so `path` can't
    /// be placed under it); the caller drops the entry.
    fn ensure_ancestors(&mut self, path: &str) -> bool {
        path.match_indices('/')
            .all(|(end, _)| self.upsert_dir(&path[..end], None))
    }

    /// Inserts a directory node at `dir_path` (creating it if absent) and links it
    /// into its parent. If it already exists as a synthetic dir and `modified` is
    /// `Some` (an explicit entry), upgrades its timestamp. Returns `false` if a FILE
    /// already holds this exact path (first-writer-wins: the file keeps it).
    fn upsert_dir(&mut self, dir_path: &str, modified: Option<i64>) -> bool {
        match self.nodes.get_mut(dir_path) {
            Some(node) if node.is_dir => {
                // Existing dir: let an explicit entry fill in the real mtime.
                if node.modified.is_none() {
                    node.modified = modified;
                }
                true
            }
            Some(_) => false, // a file already claimed this path
            None => {
                self.insert(Arc::from(dir_path), NodeFacts::dir(modified));
                true
            }
        }
    }

    /// Adds a node at a path the tree doesn't hold yet, and links it into its
    /// parent, whose node is already there.
    fn insert(&mut self, path: Arc<str>, facts: NodeFacts) {
        self.path_bytes += path.len();
        let parent = parent_path(&path);
        match self.children.get_mut(parent) {
            Some(siblings) => siblings.push(Arc::clone(&path)),
            None => {
                let parent = match self.nodes.get_key_value(parent) {
                    Some((shared, _)) => Arc::clone(shared),
                    None => Arc::from(parent),
                };
                self.children.insert(parent, vec![Arc::clone(&path)]);
            }
        }
        self.nodes.insert(path, facts);
    }

    /// Sorts every directory's children: directories first, then case-insensitive
    /// by name. Deterministic output for a stable listing.
    fn sort_children(&mut self) {
        let nodes = &self.nodes;
        for paths in self.children.values_mut() {
            // Each key built once, ❌ never per comparison: lowercasing there took
            // most of a big archive's parse.
            paths.sort_by_cached_key(|path| {
                let name = leaf_name(path);
                (!nodes[path].is_dir, name.to_lowercase(), Arc::clone(path))
            });
        }
    }
}

/// The final path component of an inner path.
fn leaf_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The parent directory of an inner path (`""` for a top-level entry).
fn parent_path(path: &str) -> &str {
    match path.rfind('/') {
        Some(idx) => &path[..idx],
        None => "",
    }
}

#[cfg(test)]
#[path = "tree_test.rs"]
mod tests;
