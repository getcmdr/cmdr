//! The volumes of an image as entries, with every limit held while walking: the image says
//! what a folder holds, so it can say a folder holds itself, or a million others.

use std::collections::{HashMap, HashSet};

use atlas_fs_core::fs::{DirBatch, DirProgress, NodeId, NodeKind};

use super::super::error::ArchiveError;
use super::super::name::{MAX_COMPONENT_DEPTH, MAX_ENTRY_PATH_BYTES};
use super::super::raw::{PathBudget, RawEntry, TreeLimits};
use super::bytes::ImageBytes;
use super::disc::{self, Oddity};
use super::{ImageVolume, Member, VolumeKind, damaged, facts, unsupported};

/// How many entries of a folder are taken at a time. The library looks each one up before it
/// answers, and only between two answers can a walk through an APFS volume be stopped
/// (`disk.rs`), so ❌ not many.
const BATCH: usize = 8;

/// The most items of one folder on a disc that may share a name.
const MAX_NAMESAKES: usize = 100;

pub(super) struct Walked {
    pub(super) entries: Vec<(RawEntry, Member)>,
    /// Every folder's node, which carries attributes too.
    pub(super) folders: HashMap<String, Member>,
}

/// Every item of `volumes`: of a lone volume at the root, of several in a folder each.
pub(super) fn walk(bytes: &ImageBytes, volumes: &[ImageVolume], limits: TreeLimits) -> Result<Walked, ArchiveError> {
    let mut walk = Walk {
        bytes,
        entries: Vec::new(),
        folders: HashMap::new(),
        // The root.
        nodes: 1,
        limits,
        paths: PathBudget::new(limits.path_bytes),
    };
    if let [volume] = volumes {
        walk.volume(volume, 0, String::new())?;
    } else {
        let mut taken = HashSet::new();
        for (index, volume) in volumes.iter().enumerate() {
            // One image holds fewer volumes than this.
            let name = free_name(&volume.name, &mut taken, usize::MAX)?;
            let root = Member {
                volume: index,
                node: bytes.call(|| Ok(volume.files.root()))?,
            };
            walk.folder(name.clone(), None, root)?;
            walk.volume(volume, index, name)?;
        }
    }
    Ok(Walked {
        entries: walk.entries,
        folders: walk.folders,
    })
}

/// `name`, numbered as the Finder does when it's taken, up to `max`.
fn free_name(name: &str, taken: &mut HashSet<String>, max: usize) -> Result<String, ArchiveError> {
    let mut free = name.to_string();
    let mut number = 1;
    while !taken.insert(free.clone()) {
        number += 1;
        if number > max {
            return Err(damaged("too many items with one name"));
        }
        free = format!("{name} {number}");
    }
    Ok(free)
}

struct Walk<'a> {
    bytes: &'a ImageBytes,
    entries: Vec<(RawEntry, Member)>,
    folders: HashMap<String, Member>,
    nodes: usize,
    limits: TreeLimits,
    paths: PathBudget,
}

/// A folder still to list.
struct Pending {
    path: String,
    depth: usize,
    node: NodeId,
}

impl Walk<'_> {
    fn volume(&mut self, volume: &ImageVolume, index: usize, path: String) -> Result<(), ArchiveError> {
        let root = self.bytes.call(|| Ok(volume.files.root()))?;
        let mut seen = HashSet::from([root]);
        let depth = usize::from(!path.is_empty());
        let mut pending = vec![Pending {
            path,
            depth,
            node: root,
        }];
        while let Some(folder) = pending.pop() {
            self.list(volume, index, &folder, &mut seen, &mut pending)?;
        }
        Ok(())
    }

    fn list(
        &mut self,
        volume: &ImageVolume,
        index: usize,
        folder: &Pending,
        seen: &mut HashSet<NodeId>,
        pending: &mut Vec<Pending>,
    ) -> Result<(), ArchiveError> {
        let files = volume.files.as_ref();
        let mut stream = self.bytes.call(|| files.read_dir(folder.node))?;
        let mut batch = DirBatch::new();
        let mut names = HashSet::new();
        loop {
            batch.clear();
            let progress = self.bytes.call(|| stream.next_batch(&mut batch, BATCH))?;
            if batch.is_empty() && progress == DirProgress::More {
                return Err(damaged("a folder that never ends"));
            }
            for item in batch.iter() {
                if folder.node == files.root() && facts::is_volumes_own(volume.kind, item.name) {
                    continue;
                }
                let oddity = match &volume.disc {
                    Some(disc) => self.bytes.call(|| disc.oddity(item.node))?,
                    None => Oddity::None,
                };
                if oddity == Oddity::NotAnItem {
                    self.count(0)?;
                    continue;
                }
                let mut name = facts::item_name(volume.kind, item.name)?;
                if volume.kind == VolumeKind::Disc {
                    // A disc may hold several versions of a file, and one with short names
                    // alone runs different names together.
                    name = free_name(&name, &mut names, MAX_NAMESAKES)?;
                } else if !names.insert(name.clone()) {
                    return Err(damaged("two items with one name"));
                }
                let path = if folder.path.is_empty() {
                    name
                } else {
                    format!("{}/{name}", folder.path)
                };
                let member = Member {
                    volume: index,
                    node: item.node,
                };
                let metadata = self.bytes.call(|| files.metadata(item.node))?;
                let modified = facts::modified(volume.kind, &metadata);
                match metadata.kind {
                    NodeKind::Directory => {
                        // A folder met twice holds itself, or is hard-linked as in an old
                        // Time Machine backup. Following either could go on forever.
                        if !seen.insert(item.node) {
                            return Err(unsupported("a folder in two places"));
                        }
                        self.folder(path.clone(), modified, member)?;
                        if folder.depth + 1 >= MAX_COMPONENT_DEPTH {
                            return Err(ArchiveError::TooLarge("folders nested too deep".to_string()));
                        }
                        pending.push(Pending {
                            path,
                            depth: folder.depth + 1,
                            node: item.node,
                        });
                    }
                    // A pipe, a socket, or a device has nothing to read or copy. It still counts:
                    // its name is held as long as its folder is listed.
                    NodeKind::Other => self.count(path.len())?,
                    kind @ (NodeKind::File | NodeKind::Symlink) => {
                        let link = match kind {
                            NodeKind::Symlink
                                if volume.kind == VolumeKind::Disc
                                    && metadata.link_target.as_deref().is_none_or(str::is_empty) =>
                            {
                                Some(disc::link_in_content(self.bytes, files, item.node)?)
                            }
                            NodeKind::Symlink => Some(facts::link_target(&metadata)?),
                            _ => None,
                        };
                        let size = match oddity {
                            _ if link.is_some() => Some(0),
                            Oddity::Unreadable => None,
                            _ => metadata.size,
                        };
                        let entry = RawEntry {
                            name: path,
                            is_dir: false,
                            size,
                            link,
                            compressed_size: metadata.size.unwrap_or(0),
                            modified,
                            encrypted: false,
                            mode: facts::mode(volume.kind, &metadata),
                            xattrs: Vec::new(),
                            sidecar_xattrs: None,
                        };
                        self.push(entry, member)?;
                    }
                }
            }
            if progress == DirProgress::Done {
                return Ok(());
            }
        }
    }

    fn folder(&mut self, path: String, modified: Option<i64>, member: Member) -> Result<(), ArchiveError> {
        let entry = RawEntry {
            modified,
            ..RawEntry::named(&path, true)
        };
        self.push(entry, member)?;
        self.folders.insert(path, member);
        Ok(())
    }

    /// Takes an item whose path is `path_bytes` long out of what a tree may hold.
    fn count(&mut self, path_bytes: usize) -> Result<(), ArchiveError> {
        self.nodes += 1;
        if self.nodes > self.limits.nodes {
            return Err(ArchiveError::TooManyItems { max: self.limits.nodes });
        }
        self.paths.take(path_bytes)
    }

    fn push(&mut self, entry: RawEntry, member: Member) -> Result<(), ArchiveError> {
        // The tree would leave a longer one out, and count it with the ones a copy can't
        // bring. No image a Mac made has one.
        if entry.name.len() > MAX_ENTRY_PATH_BYTES {
            return Err(ArchiveError::PathsTooLong {
                max: MAX_ENTRY_PATH_BYTES,
            });
        }
        self.count(entry.name.len())?;
        self.entries.push((entry, member));
        Ok(())
    }
}
