//! What a Change attributes operation couldn't change, counted per typed reason: the
//! completion's [`AttributeSkips`]. Same floor rule as the rest of `types`: ❌ nothing here
//! may `use` a `cmdr-operations` sibling.

use serde::{Deserialize, Serialize};

/// What a Change attributes operation left as it was, per typed reason, for the
/// done state to word ("You don't own 3 of these"). Typed counts, never a
/// sentence. Each count is ITEMS, except [`Self::other_drive`],
/// [`Self::unreadable`], and [`Self::unavailable`], which count the FOLDERS the
/// walk didn't enter (what's inside them was never listed).
/// `crates/cmdr-operations/src/attributes/DETAILS.md` § "Skips".
// DEFAULT-OK: nothing skipped is every count at zero.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AttributeSkips {
    /// Items someone else owns (`EPERM` on an item wearing no lock).
    pub not_owner: u32,
    /// Items whose own permissions or folder refused access (`EACCES`, or a
    /// backend's refusal with no errno).
    pub no_access: u32,
    /// Items wearing a lock the change didn't clear (Locked, append-only), or a
    /// system lock only an administrator clears.
    pub locked: u32,
    /// Items on a volume that refused the write as read-only.
    pub read_only_volume: u32,
    /// Links, never followed and never changed.
    pub link: u32,
    /// Folders where another drive is mounted: never entered.
    pub other_drive: u32,
    /// Folders the walk couldn't list, even after their own change: what's
    /// inside them stayed as it was.
    pub unreadable: u32,
    /// Items gone, or replaced by another item, between the scan and their write.
    pub vanished: u32,
    /// Items changed, but not exactly as asked: the filesystem kept some bits
    /// (a kernel drops setgid on a group the owner isn't in). Their change is
    /// journaled and undoable like any other.
    pub not_fully_applied: u32,
    /// Folders on a filesystem where nothing can change (a FAT stick inside the
    /// selection), selected items on one (beside items that can change), or items
    /// the volume answered it doesn't support.
    pub unavailable: u32,
    /// Items the volume refused for a reason none of the above names.
    pub other: u32,
}

/// One skip's reason: a field of [`AttributeSkips`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttributeSkip {
    NotOwner,
    NoAccess,
    Locked,
    ReadOnlyVolume,
    Link,
    OtherDrive,
    Unreadable,
    Vanished,
    NotFullyApplied,
    Unavailable,
    Other,
}

impl AttributeSkips {
    /// Counts `items` more of `reason`.
    pub(crate) fn add(&mut self, reason: AttributeSkip, items: usize) {
        let field = match reason {
            AttributeSkip::NotOwner => &mut self.not_owner,
            AttributeSkip::NoAccess => &mut self.no_access,
            AttributeSkip::Locked => &mut self.locked,
            AttributeSkip::ReadOnlyVolume => &mut self.read_only_volume,
            AttributeSkip::Link => &mut self.link,
            AttributeSkip::OtherDrive => &mut self.other_drive,
            AttributeSkip::Unreadable => &mut self.unreadable,
            AttributeSkip::Vanished => &mut self.vanished,
            AttributeSkip::NotFullyApplied => &mut self.not_fully_applied,
            AttributeSkip::Unavailable => &mut self.unavailable,
            AttributeSkip::Other => &mut self.other,
        };
        *field = field.saturating_add(u32::try_from(items).unwrap_or(u32::MAX));
    }

    /// Every count added up.
    pub fn total(&self) -> u32 {
        let Self {
            not_owner,
            no_access,
            locked,
            read_only_volume,
            link,
            other_drive,
            unreadable,
            vanished,
            not_fully_applied,
            unavailable,
            other,
        } = *self;
        not_owner
            + no_access
            + locked
            + read_only_volume
            + link
            + other_drive
            + unreadable
            + vanished
            + not_fully_applied
            + unavailable
            + other
    }
}
