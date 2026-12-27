//! The vocabulary every part of a sync speaks: one side's tree ([`SyncTree`]), the
//! options a comparison runs with ([`CompareOptions`]), what a pair of entries is
//! ([`Verdict`]), what the run does with it ([`PlanAction`]), and the pair rows
//! ([`SyncPairs`]). Pure and wasm-clean, and with no logic beyond building the arenas.
//!
//! Sized for 1M+ entries per side: both arenas are flat `Vec`s indexed by `u32` ids
//! whose `Option` is four bytes, a folder's children are one contiguous run of ids,
//! and a pair row names its parent row instead of carrying a path. Layout and why:
//! `DETAILS.md` § "Memory layout".

use cmdr_fs::app_path::{AppName, RelativeAppPath};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::num::NonZeroU32;

use serde::{Deserialize, Serialize};

/// How far apart two modification times can be and still count as the same, in
/// seconds: the default of [`CompareOptions::tolerance_secs`]. FAT and many network
/// shares store time in 2 s steps, so a faithful copy can read a second or two off
/// its original. The same number as ⇧F2's (`cmdr-listing`'s `compare.rs`).
pub const DEFAULT_TOLERANCE_SECS: u64 = 2;

// ── One side's tree ──────────────────────────────────────────────────

/// What an entry is. A symlink is a leaf: a sync never follows one, it compares and
/// copies the link itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum NodeKind {
    /// A regular file.
    File,
    /// A folder.
    Dir,
    /// A symbolic link, whatever it points at.
    Symlink,
}

/// One entry of one side, as the walk found it: only what a comparison reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncNode {
    /// The name as the volume listed it (no folding, no normalization).
    pub name: String,
    /// What it is.
    pub kind: NodeKind,
    /// Its size in bytes, when the volume reports one. Folders carry `None`.
    pub size: Option<u64>,
    /// Its modification time in seconds since the Unix epoch, when the volume
    /// reports one (`FileEntry::modified_at`'s unit).
    pub mtime: Option<u64>,
}

/// An entry's place in ONE side's [`SyncTree`]. Never valid in the other side's tree.
///
/// Stored as the index plus one, so `Option<NodeId>` is four bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(NonZeroU32);

impl NodeId {
    /// The root folder, the one the user picked on that side.
    pub const ROOT: Self = Self(NonZeroU32::MIN);

    /// Its position in the tree's arena.
    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    fn from_index(index: usize) -> Option<Self> {
        u32::try_from(index)
            .ok()
            .and_then(|i| i.checked_add(1))
            .and_then(NonZeroU32::new)
            .map(Self)
    }
}

/// Whether a folder's children are known. A comparison treats a folder it couldn't
/// read as UNKNOWN, ❌ never as empty: an empty folder against a full one would
/// plan a mirror's deletes, or a copy over files nobody saw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildState {
    /// Not opened: a file or symlink, or a folder the walk didn't enter because
    /// Subfolders is off.
    NotRead,
    /// Listed; its children are every entry it holds (minus the walk's exclusions).
    Read,
    /// The listing failed (permission, a timed-out share, a vanished folder), or
    /// the walk refused to enter it: a folder already on its path down (a link
    /// loop a listing shows as a plain folder).
    Unreadable,
}

/// The arena's links for one node, beside its [`SyncNode`] so `node()` can hand
/// out a plain reference.
#[derive(Debug, Clone, Copy)]
struct Links {
    parent: Option<NodeId>,
    /// The first child's index; meaningful only when `child_count > 0`.
    first_child: u32,
    child_count: u32,
    children: ChildState,
    /// The walk left some of this folder's entries out of the tree (hidden ones,
    /// OS junk, a name that isn't one plain name): the folder holds more than its
    /// children say. Rides in `Links`' padding, so a node stays 16 bytes of links.
    left_out: bool,
    /// The folder lists this item, and no path reaches it ([`SyncTree::unreached`]).
    unreached: bool,
}

// `DETAILS.md` § "Memory layout" counts on it.
const _: () = assert!(size_of::<Links>() == 16);

/// A contiguous run of sibling ids: a folder's children. Iterates as [`NodeId`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeRange {
    /// The next id's index.
    start: u32,
    /// One past the last id's index.
    end: u32,
}

impl Iterator for NodeRange {
    type Item = NodeId;

    fn next(&mut self) -> Option<NodeId> {
        if self.start >= self.end {
            return None;
        }
        let id = NodeId::from_index(self.start as usize);
        self.start += 1;
        id
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.end.saturating_sub(self.start) as usize;
        (len, Some(len))
    }
}

impl ExactSizeIterator for NodeRange {}

/// One side's tree: an arena of [`SyncNode`]s rooted at [`NodeId::ROOT`], whose name
/// is empty (pairs are relative to the two roots). Built with [`SyncTreeBuilder`],
/// then read-only.
#[derive(Debug, Clone)]
pub struct SyncTree {
    nodes: Vec<SyncNode>,
    links: Vec<Links>,
    /// What the symlinks facing a symlink on the other side hold, as stored
    /// ([`SyncTree::link_target`]). Beside the arena, since few entries are links.
    link_targets: HashMap<NodeId, OsString>,
    /// The side may hold more than its listings say ([`SyncTree::may_hold_more`]).
    may_hold_more: bool,
}

impl SyncTree {
    /// The root folder.
    pub fn root(&self) -> NodeId {
        NodeId::ROOT
    }

    /// The entry `id` names. Panics on an id from another tree that's out of range.
    pub fn node(&self, id: NodeId) -> &SyncNode {
        &self.nodes[id.index()]
    }

    /// The folder holding `id`; `None` for the root.
    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.links[id.index()].parent
    }

    /// `id`'s children, in the order the volume listed them. Empty unless
    /// [`child_state`](Self::child_state) is [`ChildState::Read`].
    pub fn children(&self, id: NodeId) -> NodeRange {
        let links = &self.links[id.index()];
        NodeRange {
            start: links.first_child,
            end: links.first_child + links.child_count,
        }
    }

    /// Whether `id`'s children are known.
    pub fn child_state(&self, id: NodeId) -> ChildState {
        self.links[id.index()].children
    }

    /// Whether the walk left some of folder `id`'s entries out of the tree, so it
    /// holds more than [`children`](Self::children) says: a run never removes it,
    /// and a type conflict against it is `Unknown`.
    pub(crate) fn left_out(&self, id: NodeId) -> bool {
        self.links[id.index()].left_out
    }

    /// Whether no path reaches `id`, so whatever acts on its row would meet another item, or
    /// nothing: the second of two files a mounted share lists under one name, or a file listed
    /// under a name its own lookup doesn't find. Its row is `Unknown` and pairs with nothing.
    pub(crate) fn unreached(&self, id: NodeId) -> bool {
        self.links[id.index()].unreached
    }

    /// The target the symlink `id` holds, byte for byte. `None` when it wasn't read: the other side
    /// has no link under that name, or the volume can't say.
    pub(crate) fn link_target(&self, id: NodeId) -> Option<&OsStr> {
        self.link_targets.get(&id).map(OsString::as_os_str)
    }

    /// Notes what the symlink `id` holds ([`SyncTree::link_target`]). Only the host's walk (and the
    /// tests' trees) note one.
    #[cfg(any(cmdr_host, test))]
    pub(crate) fn note_link_target(&mut self, id: NodeId, target: OsString) {
        self.link_targets.insert(id, target);
    }

    /// Whether the side lists what it can and may hold more: an archive that was cut off
    /// (`Volume::listings_end_early`), or that holds files no listing shows
    /// (`Volume::unlisted_files`). What it doesn't list isn't known to be missing.
    pub(crate) fn may_hold_more(&self) -> bool {
        self.may_hold_more
    }

    /// Whether any entry is a symlink.
    #[cfg(cmdr_host)]
    pub(crate) fn holds_links(&self) -> bool {
        self.nodes.iter().any(|node| node.kind == NodeKind::Symlink)
    }

    /// How many entries the tree holds, the root included.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

/// Why a [`SyncTreeBuilder`] call changed nothing. Each one is a caller's bug, typed
/// so a walker can log it rather than panic mid-walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeBuildError {
    /// The node isn't a folder, so it has no children to set.
    NotAFolder,
    /// The folder's children were already set, or it was already marked unreadable:
    /// a folder is listed once, which is what keeps its children contiguous.
    AlreadyListed,
    /// The tree would pass `u32::MAX` entries.
    TooLarge,
}

/// Builds a [`SyncTree`] one folder listing at a time: the walker (or a test) adds
/// each listed folder's children in one call, so siblings stay contiguous. Several
/// listings in flight feed ONE builder, in whatever order they land.
#[derive(Debug, Clone)]
pub struct SyncTreeBuilder {
    tree: SyncTree,
}

impl Default for SyncTreeBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl SyncTreeBuilder {
    /// A tree holding only the root folder, its children not yet read.
    pub fn new() -> Self {
        let root = SyncNode {
            name: String::new(),
            kind: NodeKind::Dir,
            size: None,
            mtime: None,
        };
        let links = Links {
            parent: None,
            first_child: 0,
            child_count: 0,
            children: ChildState::NotRead,
            left_out: false,
            unreached: false,
        };
        Self {
            tree: SyncTree {
                nodes: vec![root],
                links: vec![links],
                link_targets: HashMap::new(),
                may_hold_more: false,
            },
        }
    }

    /// Reads the tree built so far (a walker resolves a folder's path through it).
    pub fn tree(&self) -> &SyncTree {
        &self.tree
    }

    /// Sets folder `parent`'s children to `children`, in that order, and marks it
    /// read. Returns their ids.
    pub fn add_children(
        &mut self,
        parent: NodeId,
        children: impl IntoIterator<Item = SyncNode>,
    ) -> Result<NodeRange, TreeBuildError> {
        self.check_unlisted_folder(parent)?;
        let first = self.tree.nodes.len();
        let start = u32::try_from(first).map_err(|_| TreeBuildError::TooLarge)?;
        for child in children {
            if NodeId::from_index(self.tree.nodes.len()).is_none() {
                self.tree.nodes.truncate(first);
                self.tree.links.truncate(first);
                return Err(TreeBuildError::TooLarge);
            }
            self.tree.nodes.push(child);
            self.tree.links.push(Links {
                parent: Some(parent),
                first_child: 0,
                child_count: 0,
                children: ChildState::NotRead,
                left_out: false,
                unreached: false,
            });
        }
        let end = u32::try_from(self.tree.nodes.len()).map_err(|_| TreeBuildError::TooLarge)?;
        let links = &mut self.tree.links[parent.index()];
        links.first_child = start;
        links.child_count = end - start;
        links.children = ChildState::Read;
        Ok(NodeRange { start, end })
    }

    /// Marks folder `dir` as one whose listing failed.
    pub fn mark_unreadable(&mut self, dir: NodeId) -> Result<(), TreeBuildError> {
        self.check_unlisted_folder(dir)?;
        self.tree.links[dir.index()].children = ChildState::Unreadable;
        Ok(())
    }

    /// Notes that the walk left some of folder `dir`'s entries out of the tree.
    /// Only the host's walk (and the tests' trees) mark one.
    #[cfg(any(cmdr_host, test))]
    pub(crate) fn mark_left_out(&mut self, dir: NodeId) {
        self.tree.links[dir.index()].left_out = true;
    }

    /// Notes that the side may hold more than it lists ([`SyncTree::may_hold_more`]). Only the host's
    /// walk (and the tests' trees) mark one.
    #[cfg(any(cmdr_host, test))]
    pub(crate) fn mark_may_hold_more(&mut self) {
        self.tree.may_hold_more = true;
    }

    /// Notes that no path reaches `id` ([`SyncTree::unreached`]). Only the host's walk (and the
    /// tests' trees) mark one.
    #[cfg(any(cmdr_host, test))]
    pub(crate) fn mark_unreached(&mut self, id: NodeId) {
        self.tree.links[id.index()].unreached = true;
    }

    /// The finished tree.
    pub fn build(self) -> SyncTree {
        self.tree
    }

    fn check_unlisted_folder(&self, id: NodeId) -> Result<(), TreeBuildError> {
        if self.tree.node(id).kind != NodeKind::Dir {
            return Err(TreeBuildError::NotAFolder);
        }
        if self.tree.child_state(id) != ChildState::NotRead {
            return Err(TreeBuildError::AlreadyListed);
        }
        Ok(())
    }
}

// ── Options ──────────────────────────────────────────────────────────

/// What makes two files with the same name count as equal.
// DEFAULT-OK: a preference default (TC's and ⇧F2's date-and-size), not a claim about disk state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CompareBy {
    /// Same size and modification times within the tolerance; otherwise the newer
    /// copy wins.
    #[default]
    DateAndSize,
    /// Same size. Dates are ignored, so no side is ever newer.
    SizeOnly,
    /// Same bytes, read in full. Pairs whose sizes match stay
    /// [`Verdict::ContentPending`] until the content pass reaches them.
    Content,
}

/// Which names a comparison looks at: whole-name patterns with `*` and `?` (the Filter
/// field's `*.jpg, !*.tmp`). An empty `include` takes every name; `exclude` wins over it.
// DEFAULT-OK: no filter at all is the state before the user types one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct NameFilter {
    /// Patterns a name must match one of; empty takes every name.
    pub include: Vec<String>,
    /// Patterns that leave a name out.
    pub exclude: Vec<String>,
}

/// How a comparison runs. `subfolders` and `include_hidden` decide what the walk
/// reads, so changing either re-walks; the rest only re-classify the trees in hand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct CompareOptions {
    /// What makes two files equal.
    pub by: CompareBy,
    /// How far apart two times may be and still count as the same, in seconds.
    pub tolerance_secs: u64,
    /// Two times exactly one hour apart (within the tolerance) count as the same: a
    /// FAT drive stores local time, so a daylight-saving change shifts every file.
    pub ignore_hour_shift: bool,
    /// Seconds added to every right-side time before comparing, for a side whose
    /// clock runs off (a camera card, an MTP phone in another time zone).
    pub time_offset_secs: i64,
    /// Compare the whole trees; off, only the two roots' own entries.
    pub subfolders: bool,
    /// Include hidden entries (dot-names and the platform's hidden flag). OS junk
    /// (`.DS_Store`, `._` sidecars) stays out either way.
    pub include_hidden: bool,
    /// Which names take part.
    pub filter: NameFilter,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            by: CompareBy::default(),
            tolerance_secs: DEFAULT_TOLERANCE_SECS,
            ignore_hour_shift: false,
            time_offset_secs: 0,
            subfolders: true,
            include_hidden: false,
            filter: NameFilter::default(),
        }
    }
}

// ── Verdicts and actions ─────────────────────────────────────────────

/// The two panes, as a sync names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SyncSide {
    /// The left pane's root.
    Left,
    /// The right pane's root.
    Right,
}

/// What a pair of same-named entries is, per [`CompareOptions`]. A row's arrow and
/// its view filter (`→ = ≠ ←`) come from this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// Only the left side has it.
    LeftOnly,
    /// Only the right side has it.
    RightOnly,
    /// Equal by the comparison asked for. Two folders present on both sides are
    /// `Equal` too: folders aren't compared by date (most remote backends can't
    /// set one), their rows sum their children.
    Equal,
    /// Different, and the left copy is newer.
    LeftNewer,
    /// Different, and the right copy is newer.
    RightNewer,
    /// Different, with no newer side: sizes or bytes differ while the times
    /// match, or dates aren't compared.
    Differs,
    /// A file on one side, a folder (or symlink) on the other.
    TypeConflict,
    /// Can't tell: a size or time the comparison needs is missing, a content read
    /// failed, or the pair sits under a folder one side couldn't read.
    Unknown,
    /// Compared by content, sizes match, and the bytes haven't been read yet.
    ContentPending,
}

/// What the content pass found for one pair whose sizes match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentOutcome {
    /// Every byte matched.
    Same,
    /// A byte differed, or one stream ended early.
    Differs,
    /// That side's file couldn't be read (or vanished); the pair's verdict is
    /// [`Verdict::Unknown`].
    Unreadable(SyncSide),
}

/// Which way a run moves files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SyncMode {
    /// Show the differences; plan nothing.
    CompareOnly,
    /// Newer and missing files both ways. Never deletes.
    BothWays,
    /// Newer and missing files left to right. Never deletes, never touches the left.
    UpdateRight,
    /// Make the right an exact copy of the left: copies, overwrites, and deletes
    /// what the left lacks. Never touches the left.
    MirrorRight,
}

/// What a run does with one pair. A copy onto an existing target is an overwrite
/// (it replaces the target, like F5's Overwrite); a copy over a
/// [`Verdict::TypeConflict`] deletes the target first, then copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum PlanAction {
    /// Nothing to do: equal, or the mode leaves this pair alone.
    Nothing,
    /// Copy the left entry to the right.
    CopyToRight,
    /// Copy the right entry to the left.
    CopyToLeft,
    /// Delete the left entry.
    DeleteLeft,
    /// Delete the right entry.
    DeleteRight,
    /// The user chose to leave a pair the plan would have acted on.
    Skip,
    /// The plan can't choose (an unknown or conflicting pair in a two-way mode);
    /// the run leaves it until the user picks.
    Undecided,
}

// ── Pair rows ────────────────────────────────────────────────────────

/// A row's place in [`SyncPairs`]. Stored as the index plus one, so
/// `Option<ItemId>` is four bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ItemId(NonZeroU32);

impl ItemId {
    /// Its position in the rows.
    pub fn index(self) -> usize {
        self.0.get() as usize - 1
    }

    pub(crate) fn from_index(index: usize) -> Option<Self> {
        u32::try_from(index)
            .ok()
            .and_then(|i| i.checked_add(1))
            .and_then(NonZeroU32::new)
            .map(Self)
    }
}

/// One pair: the same relative path on both sides, either side possibly absent.
/// Sixteen bytes. Its path isn't stored: the name is its node's, and the folders
/// above it are its parent rows' (`DETAILS.md` § "Memory layout").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncItem {
    /// The row of the folder pair holding this one; `None` at the roots' level.
    pub parent: Option<ItemId>,
    /// The left entry, in the left tree.
    pub left: Option<NodeId>,
    /// The right entry, in the right tree.
    pub right: Option<NodeId>,
    /// What the pair is.
    pub verdict: Verdict,
    /// How the left file's time compares to the right's, by the comparison's
    /// time rule (the offset, the tolerance, and the hour shift): `Greater` is
    /// left newer, `Equal` the same time. `None` for anything but two files (or
    /// two symlinks) that both carry a time, and when comparing by size only (the
    /// person said times don't count). Read where a verdict alone doesn't say
    /// which side is newer: update's default for a pair that `Differs`, and the
    /// review's older-over-newer group (`DETAILS.md` § "Planning a folder").
    pub time_order: Option<Ordering>,
    /// What the plan chose for it.
    pub default_action: PlanAction,
    /// What the run will do: `default_action` until the user changes it.
    pub action: PlanAction,
}

impl SyncItem {
    /// Whether a copy onto `to` replaces a newer entry there: the verdict names
    /// `to` newer, or the times do (a pair that `Differs` by size or content).
    pub(crate) fn target_is_newer(&self, to: SyncSide) -> bool {
        match to {
            SyncSide::Right => self.verdict == Verdict::RightNewer || self.time_order == Some(Ordering::Less),
            SyncSide::Left => self.verdict == Verdict::LeftNewer || self.time_order == Some(Ordering::Greater),
        }
    }
}

/// The pair rows of one comparison, in depth-first pre-order: a folder row comes
/// right before its subtree, so a subtree is one contiguous run of rows.
// DEFAULT-OK: no rows is the state before a comparison classifies anything.
#[derive(Debug, Clone, Default)]
pub struct SyncPairs {
    items: Vec<SyncItem>,
}

/// The rows would pass `u32::MAX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TooManyItems;

impl SyncPairs {
    /// No rows.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends a row and returns its id.
    pub fn push(&mut self, item: SyncItem) -> Result<ItemId, TooManyItems> {
        let id = ItemId::from_index(self.items.len()).ok_or(TooManyItems)?;
        self.items.push(item);
        Ok(id)
    }

    /// The row `id` names.
    pub fn get(&self, id: ItemId) -> &SyncItem {
        &self.items[id.index()]
    }

    /// The row `id` names, to change its verdict or action.
    pub fn get_mut(&mut self, id: ItemId) -> &mut SyncItem {
        &mut self.items[id.index()]
    }

    /// Every row in order.
    pub fn iter(&self) -> impl Iterator<Item = (ItemId, &SyncItem)> {
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| ItemId::from_index(i).map(|id| (id, item)))
    }

    /// How many rows there are.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }
}

/// `node`'s path under its root, as plain app names joined by `/`. `None` for a
/// name that isn't one plain name (the walk never keeps one).
pub fn rel_path(tree: &SyncTree, node: NodeId) -> Option<String> {
    let mut names = Vec::new();
    let mut next = Some(node);
    while let Some(id) = next {
        if id == tree.root() {
            break;
        }
        let name = AppName::from_listed_text(&tree.node(id).name).ok()?;
        names.push(name.wire().into_owned());
        next = tree.parent(id);
    }
    names.reverse();
    let joined = names.join("/");
    RelativeAppPath::new(&joined).ok().filter(|rel| !rel.is_empty())?;
    Some(joined)
}
