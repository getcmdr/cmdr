//! How a read of file contents, and a refusal of one, is written down: by tool and by reason, ❌ never by path. The
//! names are tokens in the app's security log, so a renamed one is a format change.

use serde::{Deserialize, Serialize};

/// An AI tool that reads file contents or image-derived text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContentTool {
    /// `inspect_file`.
    InspectFile,
    /// `image_facts`.
    ImageFacts,
    /// `search_photos`.
    SearchPhotos,
    /// `multi_rename`.
    MultiRename,
    /// `cmdr://logs`, the one resource that reads a file's text.
    CmdrLogs,
    /// `about_item`: no contents, but what Cmdr's Full Disk Access reads about an item (where it
    /// was downloaded from, when it was last opened), which a process without it can't.
    AboutItem,
    /// `find_copies`: reads candidate files to compare them byte for byte, though it answers only
    /// places and counts, never a byte.
    FindCopies,
    /// The "Tell me about this" card's verdict, whose short look inside a file goes through
    /// `inspect_file`'s core and its gate.
    AboutVerdict,
}

/// Why an AI tool wasn't given a file's contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtectedContent {
    /// SSH, GPG, cloud, and tool credentials, and the OS keychains.
    Credentials,
    /// A browser's profile.
    BrowserData,
    /// Mail, Messages, or Notes.
    MessageStore,
    /// Cmdr's own data dir.
    CmdrData,
    /// The file's text holds a private key.
    PrivateKey,
}
