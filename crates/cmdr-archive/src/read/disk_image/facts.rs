//! What an item is called and carries, as macOS shows it on the mounted image: the rules of
//! `docs/notes/disk-image-proof-2026-12.md`, each with a test in `rules_test.rs`.

use atlas_fs_core::fs::{FileSystem, Metadata, NodeId, Stream, Timestamp};
use atlas_hfsplus::unicode;
use cmdr_fs::metadata::Xattr;

use super::super::error::ArchiveError;
use super::super::link_target::LinkTarget;
use super::bytes::ImageBytes;
use super::{VolumeKind, damaged};
use crate::apple_double::{FINDER_INFO_XATTR, RESOURCE_FORK_XATTR, admissible_xattr_name};

/// The most one item's attributes may hold together, its resource fork included. They're
/// held in memory while the item is copied.
const MAX_XATTR_BYTES: u64 = 64 * 1024 * 1024;

/// The most attributes one item may have.
const MAX_XATTRS: usize = 4096;

/// Attributes a mounted image doesn't list: how the filesystem stores a compressed file, and
/// an access list, which macOS gives through other calls.
const HIDDEN_XATTRS: [&str; 2] = ["com.apple.decmpfs", "com.apple.system.Security"];

/// What an HFS+ volume keeps for itself in its root folder.
const HFS_JOURNAL_FILES: [&str; 2] = [".journal", ".journal_info_block"];

/// What a volume without a name is called.
const UNNAMED: &str = "Untitled";

/// Whether macOS hides the item `name` of a volume's root folder.
pub(super) fn is_volumes_own(kind: VolumeKind, name: &str) -> bool {
    kind == VolumeKind::HfsPlus && HFS_JOURNAL_FILES.contains(&name)
}

/// An item's name as one path component.
///
/// HFS+ stores names decomposed, and the library composes them. It also stores the `:` a
/// person sees in Terminal as `/`. A NUL, which HFS+ allows, shows as its symbol.
///
/// # Errors
///
/// `Damaged` for a name no filesystem driver would show: none, `.`, `..`, or one with a `/`.
pub(super) fn item_name(kind: VolumeKind, name: &str) -> Result<String, ArchiveError> {
    let shown = match kind {
        VolumeKind::HfsPlus => {
            let mut units = Vec::with_capacity(name.len());
            unicode::decompose(name, &mut units);
            String::from_utf16_lossy(&units).replace('/', ":")
        }
        VolumeKind::Apfs | VolumeKind::Disc => name.to_string(),
    }
    .replace('\0', "\u{2400}");
    if matches!(shown.as_str(), "" | "." | "..") || shown.contains('/') {
        return Err(damaged("an item with an impossible name"));
    }
    Ok(shown)
}

/// A volume's name as one path component, as the Finder's.
pub(super) fn volume_name(name: &str) -> String {
    let shown = name.replace('/', ":").replace('\0', "\u{2400}");
    match shown.as_str() {
        "" | "." | ".." => UNNAMED.to_string(),
        _ => shown,
    }
}

/// When the item was last changed, in Unix seconds.
///
/// The library reads an APFS date before 1970 as the latest one it can hold, so that one is
/// no date. macOS shows an HFS+ date before 1970 as 1970.
pub(super) fn modified(kind: VolumeKind, metadata: &Metadata) -> Option<i64> {
    let date = metadata.modified?;
    match kind {
        VolumeKind::HfsPlus => Some(date.unix_seconds().max(0)),
        VolumeKind::Disc => Some(date.unix_seconds()),
        VolumeKind::Apfs => (date != Timestamp::from_unix_nanos(i64::MAX)).then(|| date.unix_seconds()),
    }
}

/// The permission bits: ❌ never setuid, setgid, or sticky, as for every archive. macOS shows
/// an HFS+ item without any as 0755.
pub(super) fn mode(kind: VolumeKind, metadata: &Metadata) -> Option<u32> {
    match (metadata.owner, kind) {
        (Some(owner), _) => Some(u32::from(owner.mode) & 0o777),
        (None, VolumeKind::HfsPlus) => Some(0o755),
        (None, VolumeKind::Apfs | VolumeKind::Disc) => None,
    }
}

/// Where a link points, as text only.
///
/// # Errors
///
/// `Damaged` for a link whose target the library can't read: it answers none, without an
/// error.
pub(super) fn link_target(metadata: &Metadata) -> Result<LinkTarget, ArchiveError> {
    let target = metadata
        .link_target
        .as_deref()
        .ok_or_else(|| damaged("a link that points nowhere"))?;
    // The library puts U+FFFD where the target isn't text, which would be another target.
    if target.contains(char::REPLACEMENT_CHARACTER) {
        return Ok(LinkTarget::Unreadable);
    }
    Ok(LinkTarget::of_text(target))
}

/// The extended attributes of `node` as macOS lists them on the mounted image, its Finder
/// info and resource fork included.
///
/// # Errors
///
/// The library's, and `TooLarge` past the limits: ❌ never an item without its attributes.
pub(super) fn xattrs(
    bytes: &ImageBytes,
    files: &dyn FileSystem,
    kind: VolumeKind,
    node: NodeId,
) -> Result<Vec<Xattr>, ArchiveError> {
    let metadata = bytes.call(|| files.metadata(node))?;
    let listed = bytes.call(|| files.xattrs(node))?;
    if listed.len() > MAX_XATTRS {
        return Err(ArchiveError::TooLarge(format!(
            "{} attributes on one item",
            listed.len()
        )));
    }
    let mut left = MAX_XATTR_BYTES;
    let mut take = |size: u64| {
        left = left
            .checked_sub(size)
            .ok_or_else(|| ArchiveError::TooLarge(format!("more than {MAX_XATTR_BYTES} attribute bytes")))?;
        usize::try_from(size).map_err(|_| damaged("an attribute too long"))
    };
    let mut xattrs = Vec::new();
    if kind == VolumeKind::HfsPlus
        && let Some(info) = metadata.finder_info
        && let Some(value) = shown_finder_info(info, metadata.kind == atlas_fs_core::fs::NodeKind::Symlink)
    {
        xattrs.push(xattr(FINDER_INFO_XATTR, value.to_vec()));
    }
    for info in listed {
        let ours = xattrs.iter().any(|held| held.name == *info.name);
        if ours || info.name == RESOURCE_FORK_XATTR || HIDDEN_XATTRS.contains(&info.name.as_str()) {
            continue;
        }
        if !admissible_xattr_name(&info.name) {
            continue;
        }
        let max = take(info.size)?;
        let value = bytes
            .call(|| files.read_xattr(node, &info.name, max))?
            .filter(|value| value.len() == max)
            .ok_or_else(|| damaged("an attribute of another size than listed"))?;
        xattrs.push(xattr(&info.name, value));
    }
    if let Some(size) = metadata.resource_size.filter(|size| *size > 0) {
        let mut value = vec![0; take(size)?];
        bytes.call(|| {
            let fork = files.open(node, Stream::Resource)?;
            fork.read_at(0, &mut value)
        })?;
        xattrs.push(xattr(RESOURCE_FORK_XATTR, value));
    }
    Ok(xattrs)
}

fn xattr(name: &str, value: Vec<u8>) -> Xattr {
    Xattr {
        name: name.into(),
        value,
    }
}

/// HFS+ Finder info as macOS shows it: blank where the system keeps its own notes, and for a
/// link blank where its type and creator are. `None` when that leaves nothing. Copied as
/// stored, it makes `codesign` refuse the app it's on.
pub(super) fn shown_finder_info(mut info: [u8; 32], is_link: bool) -> Option<[u8; 32]> {
    info[16..24].fill(0);
    info[28..32].fill(0);
    if is_link {
        info[..8].fill(0);
    }
    (info != [0; 32]).then_some(info)
}
