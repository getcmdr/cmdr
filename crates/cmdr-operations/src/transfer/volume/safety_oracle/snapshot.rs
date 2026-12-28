//! What both sides held at one moment: every path with its kind and bytes, per
//! volume, and every name classified as the user's, Cmdr's scratch, or a
//! rescue name the engine chose. The step oracle (`step.rs`) compares two of
//! these; it never reads a volume itself, so a hand-built pair judges exactly
//! like a pair taken off real doubles.

use std::collections::BTreeMap;
use std::sync::Arc;

use cmdr_fs::app_path::{AppPath, PathFlavor};
use cmdr_fs::metadata::AttributeState;
use cmdr_fs::name_fold::differ_only_in_form;
use cmdr_fs::staging::is_cmdr_scratch_name;
use cmdr_fs::volume::host::VolumeHost;
use cmdr_fs::volume::{InMemoryVolume, Volume};

use crate::unique_name::{is_recovered_name, recovered_marks};

/// Reads an archive file's entries for the snapshot (`archive::expand`).
#[path = "archive_read.rs"]
mod archive;

/// Whether a file at `path` is one the snapshot tries to expand: a `.zip`
/// name, or an archive's scratch sibling (an upload temp, or the aside a swap
/// moved the original to), so an original whole only at its aside is still
/// judged by its entries, which wear the scratch class.
fn is_archive_name(path: &str) -> bool {
    let leaf = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    leaf.ends_with(".zip") || (name_class(path) == NameClass::Scratch && leaf.contains(".zip.cmdr-"))
}

/// One entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Node {
    /// A folder.
    Dir,
    /// A file, with its bytes and its modified time (seconds), which the
    /// conditional policies read.
    File {
        /// Every byte the file holds.
        bytes: Vec<u8>,
        /// Its modified time, when the volume reports one.
        modified: Option<u64>,
    },
}

impl Node {
    /// The file's bytes, `None` for a folder.
    pub(crate) fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Dir => None,
            Self::File { bytes, .. } => Some(bytes),
        }
    }
}

/// One entry, unchanged: a folder that's still one, or a file with the same bytes.
pub(crate) fn same(one: Option<&Node>, other: Option<&Node>) -> bool {
    match (one, other) {
        (None, None) | (Some(Node::Dir), Some(Node::Dir)) => true,
        (Some(one), Some(other)) => one.bytes().is_some() && one.bytes() == other.bytes(),
        _ => false,
    }
}

/// Whose name a path wears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NameClass {
    /// A name a person chose (or would recognize as theirs).
    User,
    /// Cmdr's scratch space somewhere on the path (`cmdr_fs::staging::is_cmdr_scratch_name`:
    /// temps, asides, `.cmdr-deleting` folders). Bytes held only here are the
    /// engine's, which the next transfer into that folder may reap on sight.
    Scratch,
    /// A ` (recovered)` name the engine chose to get committed bytes out of
    /// scratch space (`unique_name.rs`).
    Rescue,
}

/// What follows an archive's path in the names of its expanded entries
/// (`/box.zip!/album/one.bin`): a namespace of its own, so a plain transfer of
/// the archive FILE never maps its entries as files of their own, while
/// everything at or under the archive's path still reaches them.
pub(crate) const ARCHIVE_MARK: char = '!';

/// The path an entry `inner` (no leading `/`; empty for the archive's root)
/// of the archive at `archive` has in a snapshot.
pub(crate) fn entry_path(archive: &str, inner: &str) -> String {
    if inner.is_empty() {
        format!("{archive}{ARCHIVE_MARK}")
    } else {
        format!("{archive}{ARCHIVE_MARK}/{inner}")
    }
}

/// The archive file an expanded entry's path belongs to, or `path` itself.
pub(crate) fn outer_file(path: &str) -> &str {
    let marked = |at: usize| {
        let rest = &path[at + 1..];
        rest.is_empty() || rest.starts_with('/')
    };
    match path.char_indices().find(|&(at, ch)| ch == ARCHIVE_MARK && marked(at)) {
        Some((at, _)) => &path[..at],
        None => path,
    }
}

/// The archive file `path` is a direct entry of (the innermost, for an entry
/// of an archive nested in another; the archive itself for its root folder
/// `<archive>!`), `None` for a path outside every archive.
pub(crate) fn archive_of(path: &str) -> Option<&str> {
    path.char_indices()
        .rev()
        .find(|&(at, ch)| ch == ARCHIVE_MARK && matches!(path[at + 1..].chars().next(), None | Some('/')))
        .map(|(at, _)| &path[..at])
}

/// Classifies `path`: scratch if any component is, else rescue by its leaf.
/// An archive's entry wears its archive file's class: the entries of an
/// archive the engine rescued, or set aside, are as unaccounted as the
/// archive.
pub(crate) fn name_class(path: &str) -> NameClass {
    if path.split('/').any(is_cmdr_scratch_name) || outer_file(path).split('/').any(is_cmdr_scratch_name) {
        NameClass::Scratch
    } else if outer_file(path).rsplit('/').next().is_some_and(is_recovered_name) {
        NameClass::Rescue
    } else {
        NameClass::User
    }
}

/// How many ` (recovered)` marks the leaf of `path` (its archive file's, for
/// an entry) wears; see [`recovered_marks`].
pub(crate) fn recovered_marks_of(path: &str) -> usize {
    outer_file(path).rsplit('/').next().map_or(0, recovered_marks)
}

/// Whether `path` is `root` or inside it. An archive's expanded entries are
/// inside the archive file's path.
pub(crate) fn is_at_or_under(path: &str, root: &str) -> bool {
    path == root
        || root == "/"
        || path.strip_prefix(root).is_some_and(|rest| {
            rest.starts_with('/')
                || rest
                    .strip_prefix(ARCHIVE_MARK)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// Every volume's entries at one moment, keyed by the volume's NAME (what a
/// leftover group's `volume_name` says), then by path. The volume's root is
/// implied, never listed.
// DEFAULT-OK: an empty snapshot holds no volume, which claims nothing about any disk.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Snapshot {
    volumes: BTreeMap<String, BTreeMap<String, Node>>,
    /// What each held entry wears (`Volume::read_attributes`, a link as the link), per
    /// volume and path: what the attributes clauses compare. Archive entries have none.
    attributes: BTreeMap<String, BTreeMap<String, AttributeState>>,
}

impl Snapshot {
    /// An empty snapshot.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Records `node` at `path` on `volume`.
    pub(crate) fn insert(&mut self, volume: &str, path: &str, node: Node) {
        self.volumes
            .entry(volume.to_owned())
            .or_default()
            .insert(path.to_owned(), node);
    }

    /// Records what the entry at `path` on `volume` wears, for a hand-built cell.
    #[cfg(test)]
    pub(crate) fn insert_attributes(&mut self, volume: &str, path: &str, state: AttributeState) {
        self.attributes
            .entry(volume.to_owned())
            .or_default()
            .insert(path.to_owned(), state);
    }

    /// Records `volume` with no entries, so it counts as taken.
    pub(crate) fn insert_volume(&mut self, volume: &str) {
        self.volumes.entry(volume.to_owned()).or_default();
    }

    /// Takes everything `store` holds, under its name. Read off the store
    /// itself, under every wrapper a test stacks on it, so a snapshot makes no
    /// call a trace or a fault counts.
    ///
    /// Every `.zip`-named file outside scratch space that reads whole (every
    /// entry decompresses, and the app's own reader lists it) is expanded
    /// too: its entries as the reader's tree shows them, at [`entry_path`]s,
    /// under a folder at `<archive>!`. One that doesn't read whole stays a
    /// plain file, which is what a torn archive looks like (clause 6).
    /// `host` is the one the engine's archive volumes run on.
    pub(crate) async fn add_store(&mut self, store: &Arc<InMemoryVolume>, host: &VolumeHost) {
        let name = store.name().to_owned();
        self.insert_volume(&name);
        for entry in store.held_entries() {
            let path = entry.path.wire();
            if let Ok(app) = AppPath::from_normalized_as(&path, PathFlavor::Posix)
                && let Ok(state) = store.read_attributes(app).await
            {
                self.attributes
                    .entry(name.clone())
                    .or_default()
                    .insert(path.clone().into_owned(), state);
            }
            let node = if entry.is_directory {
                Node::Dir
            } else {
                let bytes = read_store_file(store, &path).await;
                if is_archive_name(&path)
                    && let Some(entries) = archive::expand(store, &path, &bytes, host).await
                {
                    self.insert(&name, &entry_path(&path, ""), Node::Dir);
                    for (inner, node) in entries {
                        self.insert(&name, &entry_path(&path, &inner), node);
                    }
                }
                Node::File {
                    bytes,
                    modified: entry.modified_at,
                }
            };
            self.insert(&name, &path, node);
        }
    }

    /// Whether the file at `path` on `volume` read whole as an archive, so its
    /// entries are in this snapshot.
    pub(crate) fn is_expanded(&self, volume: &str, path: &str) -> bool {
        matches!(self.get(volume, &entry_path(path, "")), Some(Node::Dir))
    }

    /// Every expanded archive's file: `(volume, path)`.
    pub(crate) fn archives(&self) -> Vec<(String, String)> {
        self.volumes
            .iter()
            .flat_map(|(volume, entries)| {
                entries.keys().filter_map(move |path| {
                    let archive = path.strip_suffix(ARCHIVE_MARK)?;
                    matches!(entries.get(archive), Some(Node::File { .. }))
                        .then(|| (volume.clone(), archive.to_owned()))
                })
            })
            .collect()
    }

    /// The entry at `path` on `volume`.
    pub(crate) fn get(&self, volume: &str, path: &str) -> Option<&Node> {
        self.volumes.get(volume)?.get(path)
    }

    /// The entry `path` names on `volume` as the engine finds it: each
    /// component by its exact bytes, else by the one sibling that differs from
    /// it only in Unicode form, which takes the name (`../DETAILS.md` §
    /// "Look-alike names and new-name spelling"). Answers the stored path.
    /// Inside an archive, names are exact: its index looks an inner path up
    /// by its bytes.
    pub(crate) fn find(&self, volume: &str, path: &str) -> Option<(String, &Node)> {
        let entries = self.volumes.get(volume)?;
        let mut at = String::new();
        let mut in_archive = false;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            let exact = format!("{at}/{name}");
            in_archive |= name.ends_with(ARCHIVE_MARK);
            if entries.contains_key(&exact) || in_archive {
                at = exact;
                continue;
            }
            let prefix = format!("{at}/");
            at = entries
                .keys()
                .filter_map(|key| key.strip_prefix(&prefix))
                .find(|child| !child.contains('/') && differ_only_in_form(child, name))
                .map(|child| format!("{prefix}{child}"))?;
        }
        entries.get(&at).map(|node| (at.clone(), node))
    }

    /// What every held entry on `volume` wears, in path order.
    pub(crate) fn attributes(&self, volume: &str) -> impl Iterator<Item = (&str, &AttributeState)> {
        self.attributes
            .get(volume)
            .into_iter()
            .flat_map(|entries| entries.iter().map(|(path, state)| (path.as_str(), state)))
    }

    /// What the entry at `path` on `volume` wears, when it's held and reads.
    pub(crate) fn attributes_at(&self, volume: &str, path: &str) -> Option<&AttributeState> {
        self.attributes.get(volume)?.get(path)
    }

    /// Every volume this snapshot took.
    pub(crate) fn volume_names(&self) -> impl Iterator<Item = &str> {
        self.volumes.keys().map(String::as_str)
    }

    /// Every entry on `volume`, in path order.
    pub(crate) fn entries(&self, volume: &str) -> impl Iterator<Item = (&str, &Node)> {
        self.volumes
            .get(volume)
            .into_iter()
            .flat_map(|entries| entries.iter().map(|(path, node)| (path.as_str(), node)))
    }

    /// Every entry at or under `root` on `volume`, in path order.
    pub(crate) fn under<'a>(&'a self, volume: &'a str, root: &'a str) -> impl Iterator<Item = (&'a str, &'a Node)> {
        self.entries(volume).filter(move |(path, _)| is_at_or_under(path, root))
    }

    /// Every file on every volume: `(volume, path, bytes)`.
    pub(crate) fn files(&self) -> impl Iterator<Item = (&str, &str, &[u8])> {
        self.volumes.iter().flat_map(|(volume, entries)| {
            entries
                .iter()
                .filter_map(move |(path, node)| Some((volume.as_str(), path.as_str(), node.bytes()?)))
        })
    }

    /// A listing of every entry, for a failure message.
    pub(crate) fn listing(&self) -> String {
        let mut out = String::new();
        for (volume, entries) in &self.volumes {
            for (path, node) in entries {
                let kind = match node {
                    Node::Dir => "dir".to_owned(),
                    Node::File { bytes, .. } => format!("{} bytes {:?}", bytes.len(), head(bytes)),
                };
                out.push_str(&format!("\n    {volume}:{path} ({kind})"));
            }
        }
        out
    }
}

/// A file's first bytes, readable: what a failure message names it by (the
/// harness's bytes lead with a unique tag).
pub(crate) fn head(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(8)]).into_owned()
}

async fn read_store_file(store: &InMemoryVolume, path: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let Ok(app) = AppPath::from_normalized_as(path, PathFlavor::Posix) else {
        return bytes;
    };
    if let Ok(mut stream) = store.open_read_stream(app).await {
        while let Some(Ok(chunk)) = stream.next_chunk().await {
            bytes.extend_from_slice(&chunk);
        }
    }
    bytes
}
