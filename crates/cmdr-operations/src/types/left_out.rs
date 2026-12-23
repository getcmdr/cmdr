//! What a compress left out of its new archive: the completion's [`LeftOutOfArchive`]. Same
//! floor rule as the rest of `types`: ❌ nothing here may `use` a `cmdr-operations` sibling.

use serde::{Deserialize, Serialize};

/// What a compress left out of its new archive, so nobody takes the archive for a complete copy.
/// Typed, never a sentence: the FE words it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LeftOutOfArchive {
    /// How many items, a folder with everything in it counting once.
    pub item_count: u32,
    /// The names of the first few, in the order the compress met them.
    pub names: Vec<String>,
    pub reason: LeftOutReason,
}

/// Why a compress left items out, over all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum LeftOutReason {
    /// Every one is a symbolic link, which Cmdr doesn't pack.
    Links,
    /// Every one is a socket, a pipe, or a device.
    SpecialFiles,
    /// Some of each.
    LinksAndSpecialFiles,
    /// At least one for another reason: a name no archive can hold, a second item of one name the
    /// person chose to skip, or one an agent may not touch.
    Other,
}
