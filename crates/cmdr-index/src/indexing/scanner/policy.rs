//! What a walk may do to the ground under it ([`ScanRoot`]) and what it refuses to
//! descend into ([`WalkPolicy`]).

use super::exclusions::{ExclusionScope, ExclusionTier, should_exclude};
use crate::indexing::IndexPathSpace;
use crate::indexing::writer::WriteMessage;
use std::path::Path;

/// What the scan root IS, which decides what the scan may do to the ground under
/// it. Replaces an `is_volume_root` boolean, because the third case is exactly
/// the one a boolean couldn't say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::indexing) enum ScanRoot {
    /// The whole volume. The root maps to `ROOT_ID` whatever its path is, the
    /// epoch is seeded rather than read, and the per-child exclusion policy
    /// applies.
    Volume,
    /// A subtree the index already holds, rebuilt from scratch: descendants are
    /// deleted first and the walk re-inserts them under fresh ids.
    Rebuild,
    /// Ground the index has no claim on — a coverage frontier node. ❌ NOTHING is
    /// deleted: a search picked this directory precisely because nothing had
    /// listed it, and deleting under it would throw away whatever an earlier
    /// interrupted walk or a verification pass had already learned. The walk may
    /// only ADD.
    ///
    /// It rests on the root being genuinely empty in the index, which
    /// [`cover_subtree`](super::cover_subtree) checks before it walks: the walk allocates fresh ids for
    /// every name it finds, and `INSERT OR IGNORE` would silently drop a fresh row
    /// that collided with a pre-existing sibling, orphaning everything the walk
    /// then attributed to the id it dropped.
    Virgin,
}

impl ScanRoot {
    /// Whether this is the volume-root scan, which is what selects `ROOT_ID` and
    /// the seeded epoch.
    pub(super) fn is_volume(self) -> bool {
        self == ScanRoot::Volume
    }

    /// The writer message that carries this walk's rows. Only the volume walk feeds
    /// the writer's accumulator maps: it alone ends in the `Maps` aggregate that
    /// reads them, while a `Rebuild` or `Virgin` walk ends in
    /// `ComputeSubtreeAggregates` (`WriteMessage::InsertSubtreeEntries`).
    pub(super) fn insert_message(self, rows: Vec<crate::indexing::store::EntryRow>) -> WriteMessage {
        if self.is_volume() {
            WriteMessage::InsertEntriesV2(rows)
        } else {
            WriteMessage::InsertSubtreeEntries(rows)
        }
    }

    /// Whether this walk must stay on the device it started on.
    ///
    /// Only the search walk does. A search targets ONE volume (Decision 4), so
    /// crossing into another one has left its scope, and the other volume's rows
    /// belong to the other volume's index. A full scan pins nothing: the boot disk's
    /// own firmlinked directories already sit on another device than `/`, so it
    /// stops at other filesystems through the exclusion gate instead, by prefix and
    /// by the mount table ([`boot_tree_mounts`](super::boot_tree_mounts)).
    pub(super) fn stays_on_one_device(self) -> bool {
        self == ScanRoot::Virgin
    }
}

/// What one walk refuses to descend into, resolved before the walk starts.
///
/// Two rules, both about staying on the ground this walk owns, and neither one a
/// second source of scope:
///
/// - the **structural exclusion policy**, whose rules come from the volume KIND
///   ([`ExclusionScope`], never from `is_volume_root`) and which EVERY walk runs:
///   a walk writes the rows a full scan would write, or the index stops matching
///   itself;
/// - the **device** the walk started on, so a filesystem mounted inside the tree
///   is left to its own volume's index ([`ScanRoot::stays_on_one_device`]).
///
/// ⚠️ File Provider domains (Dropbox, iCloud Drive, Google Drive) are NOT a
/// boundary and must never become one: they report the same device as `$HOME`
/// and belong to the boot volume's scope. The guarded walker's stall detection is
/// what makes descending into a disconnected one safe, which is why this needs no
/// help from `cmdr_fs::file_provider::domain_id_for_dir` — that probe answers a
/// different question (where a volume ROOT sits, for the pseudo-filesystem rule).
#[derive(Debug, Clone)]
pub(super) struct WalkPolicy {
    /// What the scan root is, which decides what the walk may do to the ground
    /// under it.
    pub(super) root: ScanRoot,
    /// Which structural rules this volume kind gets.
    pub(super) scope: ExclusionScope,
    /// The device the walk's own root sits on, or `None` when this walk doesn't
    /// pin one (and so descends wherever the tree leads).
    ///
    /// The WALK's root, deliberately, not the volume's: a walk whose root is
    /// itself on a foreign device would otherwise cut away every one of its own
    /// children, list the root, and read as fully covered while holding nothing —
    /// the silent false-complete [`ExclusionTier`](super::exclusions::ExclusionTier) exists to prevent.
    pub(super) device: Option<u64>,
    /// How a path's device is read. Injected so a test can simulate a mount
    /// without one, the same way [`RootProbes`](super::exclusions::RootProbes) injects its two.
    pub(super) device_of: fn(&Path) -> Option<u64>,
}

impl WalkPolicy {
    /// The policy a walk of `mode` over `root` runs under.
    pub(super) fn for_walk(mode: ScanRoot, space: &IndexPathSpace, root: &Path) -> Self {
        Self::with_device_probe(mode, space, root, device_of)
    }

    /// The policy a read for a caller runs under (`ground_visitor.rs`): a cover walk's, except that it pins
    /// no device on the boot tree. There the exclusion gate already cuts the mounts that are other drives,
    /// and a pin would cut what the boot index holds, like a separate `/home` on Linux.
    pub(super) fn for_ground(space: &IndexPathSpace, root: &Path) -> Self {
        let policy = Self::for_walk(ScanRoot::Virgin, space, root);
        match policy.scope.tier() {
            ExclusionTier::BootDisk => Self { device: None, ..policy },
            ExclusionTier::MountRooted => policy,
        }
    }

    pub(super) fn with_device_probe(
        mode: ScanRoot,
        space: &IndexPathSpace,
        root: &Path,
        device_of: fn(&Path) -> Option<u64>,
    ) -> Self {
        Self {
            root: mode,
            scope: space.exclusion_scope().clone(),
            // A root whose device can't be read pins nothing: the walk is about to
            // fail to list it anyway, and a `None` pin that cut every child would
            // turn an unreadable root into a false-complete.
            device: mode.stays_on_one_device().then(|| device_of(root)).flatten(),
            device_of,
        }
    }

    /// Whether the structural policy excludes this child. Pure string work plus,
    /// for a directory actually named `proc` / `sys` / `dev`, the root probes.
    pub(super) fn excludes(&self, path_str: &str) -> bool {
        should_exclude(path_str, &self.scope)
    }

    /// Whether descending into this DIRECTORY would leave the volume the walk is
    /// covering: it sits on a different device, so something is mounted there.
    ///
    /// One `lstat` per directory the walk discovers, and only while a device is
    /// pinned — a full scan pays nothing. A device that can't be read is NOT a
    /// boundary: the walk descends, its read fails, and `visit_read_error` reports
    /// that honestly instead of this guessing.
    pub(super) fn leaves_the_volume(&self, path: &Path) -> bool {
        let Some(pinned) = self.device else { return false };
        (self.device_of)(path).is_some_and(|device| device != pinned)
    }
}

/// The device a path sits on. On a mount point this is the MOUNTED filesystem's,
/// which is what makes the difference from its parent's the boundary signal.
/// `None` where the OS can't name a device, so no walk ever cuts at a boundary there.
pub(super) fn device_of(path: &Path) -> Option<u64> {
    cmdr_fs::dir_read::as_listed(path)
        .symlink_metadata()
        .ok()
        .as_ref()
        .and_then(cmdr_fs::file_identity::device_of)
        .map(cmdr_fs::file_identity::DeviceId::raw)
}
