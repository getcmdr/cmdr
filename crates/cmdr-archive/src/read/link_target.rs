//! What a parser hands over for a link's target ([`LinkTarget`]), and what an index holds of
//! them. Its own file, so the parsers and the tree share it without needing the index that
//! answers from it (`links.rs`).
//!
//! ❗ A target is an attacker's text. It's only ever handed out as text, ❌ never
//! joined onto a path, opened, or resolved here.

use std::collections::HashMap;
use std::sync::Arc;

use tokio::sync::OnceCell;

use super::name_encoding::ByteEncoding;

/// The longest target a link may have: what Linux's `symlink(2)` takes (`PATH_MAX`
/// less its NUL). macOS takes 1,023, which the destination says for itself.
pub(super) const MAX_LINK_TARGET_BYTES: usize = 4095;

/// The targets a sequential archive keeps as data, by inner path, once one decode
/// has read them all: each on its own would decode the archive's prefix again.
pub(super) type TargetsInData = OnceCell<HashMap<String, Arc<str>>>;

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
