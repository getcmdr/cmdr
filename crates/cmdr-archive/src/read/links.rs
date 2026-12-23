//! Where an archive's links point: what a parser hands over for one
//! ([`LinkTarget`]), and reading the target of a format that keeps it as the
//! entry's data. `DETAILS.md` § "Links".
//!
//! ❗ A target is an attacker's text. It's only ever handed out as text, ❌ never
//! joined onto a path, opened, or resolved here.

use std::collections::HashMap;
use std::sync::Arc;

use cmdr_fs::rt::Runtime;
use tokio::sync::OnceCell;

use super::error::ArchiveError;
use super::extract::SubtreeMember;
use super::index::{ArchiveIndex, EntryStore};
use super::name_encoding::ByteEncoding;
use super::reader::ArchiveEntryReader;
use super::source::ArchiveByteSource;

/// The longest target a link may have: what Linux's `symlink(2)` takes (`PATH_MAX`
/// less its NUL). macOS takes 1,023, which the destination says for itself.
pub(super) const MAX_LINK_TARGET_BYTES: usize = 4095;

/// The most bytes of targets read out of one archive's data and held. Past it the
/// rest are unreadable. Real targets are some 30 bytes, so this is a million links.
const MAX_HELD_TARGET_BYTES: usize = 32 * 1024 * 1024;

/// Where a link points, as its parser found it. Shared, since every hard link to a
/// link has the same one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LinkTarget {
    /// The header says.
    Text(Arc<str>),
    /// The header says, in bytes of an encoding only the archive's names can tell.
    Undecoded(Arc<[u8]>),
    /// It's the entry's data, read when somebody asks.
    InData,
    /// It says nothing anybody can use.
    Unreadable,
}

impl LinkTarget {
    /// A header's target. One that's no target at all is [`Self::Unreadable`].
    pub(super) fn of_bytes(target: &[u8]) -> Self {
        if !is_usable(target) {
            return Self::Unreadable;
        }
        match std::str::from_utf8(target) {
            Ok(text) => Self::Text(Arc::from(text)),
            Err(_) => Self::Undecoded(Arc::from(target)),
        }
    }

    /// A header's target that has been text all along, or was decoded with its name.
    pub(super) fn of_text(target: &str) -> Self {
        if is_usable(target.as_bytes()) {
            Self::Text(Arc::from(target))
        } else {
            Self::Unreadable
        }
    }

    /// What it reads as in the encoding of the archive's names, `None` when they
    /// don't tell.
    pub(super) fn decoded(self, encoding: Option<ByteEncoding>) -> Self {
        match (self, encoding) {
            (Self::Undecoded(bytes), Some(encoding)) => Self::of_text(&encoding.decode(&bytes)),
            (Self::Undecoded(_), None) => Self::Unreadable,
            (target, _) => target,
        }
    }

    /// How many bytes it holds, for the parser's budget.
    pub(super) fn held_bytes(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Undecoded(bytes) => bytes.len(),
            Self::InData | Self::Unreadable => 0,
        }
    }
}

/// Whether `symlink(2)` could hold `target`: not empty, not too long, and with no NUL,
/// which would end it early. Anything else is a fine target, a newline included.
fn is_usable(target: &[u8]) -> bool {
    !target.is_empty() && target.len() <= MAX_LINK_TARGET_BYTES && !target.contains(&0)
}

/// What [`ArchiveIndex::link_target`] answers for a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPointsAt {
    /// The target, exactly as the archive stores it.
    Target(Arc<str>),
    /// Nothing that could be made into a link: an empty target, one with a NUL, one
    /// too long, or one that isn't text.
    Unreadable,
}

/// What [`ArchiveIndex::link_target_from_headers`] knows without reading anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HeaderTarget {
    /// The whole answer, as [`ArchiveIndex::link_target`] gives it.
    Said(Option<LinkPointsAt>),
    /// The target is the entry's data: ask [`ArchiveIndex::link_target`].
    InData,
}

/// The targets a sequential archive keeps as data, by inner path, once one decode
/// has read them all: each on its own would decode the archive's prefix again.
pub(super) type TargetsInData = OnceCell<HashMap<String, Arc<str>>>;

impl ArchiveIndex {
    /// [`Self::link_target`] as far as the parse already knows, with no I/O, so a caller
    /// opens no source for a format that keeps targets in its headers.
    pub(crate) fn link_target_from_headers(&self, inner_path: &str) -> Result<HeaderTarget, ArchiveError> {
        let node = self
            .get(inner_path)
            .ok_or_else(|| ArchiveError::NotFound(inner_path.to_string()))?;
        if !node.is_symlink {
            return Ok(HeaderTarget::Said(None));
        }
        Ok(match self.held_link_target(&node.path) {
            Some(LinkTarget::InData) if fits(node.size) => HeaderTarget::InData,
            Some(LinkTarget::Text(text)) => HeaderTarget::Said(Some(LinkPointsAt::Target(Arc::clone(text)))),
            Some(LinkTarget::InData | LinkTarget::Undecoded(_) | LinkTarget::Unreadable) | None => {
                HeaderTarget::Said(Some(LinkPointsAt::Unreadable))
            }
        })
    }

    /// Where the link at `inner_path` points, or `None` for anything but a link.
    /// Most formats' parse holds it; a zip's, a 7z's, and a RAR 4's is read from
    /// `source` now, at most [`MAX_LINK_TARGET_BYTES`] of it whatever the entry claims.
    ///
    /// Dropping the future stops the decode behind it.
    pub async fn link_target(
        &self,
        inner_path: &str,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<Option<LinkPointsAt>, ArchiveError> {
        if let HeaderTarget::Said(answer) = self.link_target_from_headers(inner_path)? {
            return Ok(answer);
        }
        let node = self
            .get(inner_path)
            .ok_or_else(|| ArchiveError::NotFound(inner_path.to_string()))?;
        let target = if matches!(self.store(), EntryStore::SevenZ(_)) {
            let read = self
                .targets_in_data()
                .get_or_try_init(|| self.read_every_target(source, password, runtime))
                .await?;
            read.get(&node.path).cloned()
        } else {
            let reader = self
                .store()
                .open_link_data(&node.path, node.size, source, password, runtime)?;
            text_of(read_capped(reader).await?)
        };
        Ok(Some(target.map_or(LinkPointsAt::Unreadable, LinkPointsAt::Target)))
    }

    /// Every target this archive keeps as data, in one decode. One that isn't usable
    /// is missing from the answer.
    async fn read_every_target(
        &self,
        source: Arc<dyn ArchiveByteSource>,
        password: Option<&str>,
        runtime: &Runtime,
    ) -> Result<HashMap<String, Arc<str>>, ArchiveError> {
        let mut left = MAX_HELD_TARGET_BYTES;
        let wanted: HashMap<String, SubtreeMember> = self
            .links_in_data()
            .filter(|(_, size)| fits(Some(*size)))
            .filter(|(_, size)| {
                let size = usize::try_from(*size).unwrap_or(usize::MAX);
                let has_room = size <= left;
                left = left.saturating_sub(size);
                has_room
            })
            .map(|(path, size)| {
                let member = SubtreeMember {
                    inner_path: path.to_string(),
                    size,
                    modified: None,
                    mode: None,
                    xattrs: Vec::new(),
                };
                (path.to_string(), member)
            })
            .collect();
        let mut extract = self.store().spawn_subtree_extract(source, wanted, password, runtime);
        let mut targets = HashMap::new();
        while let Some(member) = extract.next_member().await? {
            let mut bytes = Vec::new();
            // Held to the member's size by the reader, which `fits` held to the limit.
            while let Some(chunk) = extract.next_chunk().await? {
                bytes.extend_from_slice(&chunk);
            }
            if let Some(text) = text_of(bytes) {
                targets.insert(member.inner_path, text);
            }
        }
        Ok(targets)
    }
}

/// Whether an entry of `size` bytes can be a target.
fn fits(size: Option<u64>) -> bool {
    size.is_some_and(|size| (1..=MAX_LINK_TARGET_BYTES as u64).contains(&size))
}

/// `reader`'s bytes, one more than a target may have at most: ❗ what the entry
/// claimed is a claim, and a few bytes can decode to gigabytes.
async fn read_capped(mut reader: ArchiveEntryReader) -> Result<Vec<u8>, ArchiveError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = reader.next_chunk().await {
        bytes.extend_from_slice(&chunk?);
        if bytes.len() > MAX_LINK_TARGET_BYTES {
            bytes.truncate(MAX_LINK_TARGET_BYTES + 1);
            break;
        }
    }
    Ok(bytes)
}

/// Data as a target: only the names of a tar tell an old encoding, so anything but
/// UTF-8 is unreadable.
fn text_of(bytes: Vec<u8>) -> Option<Arc<str>> {
    match LinkTarget::of_bytes(&bytes) {
        LinkTarget::Text(text) => Some(text),
        LinkTarget::Undecoded(_) | LinkTarget::InData | LinkTarget::Unreadable => None,
    }
}

#[cfg(test)]
#[path = "links_test.rs"]
mod links_test;
