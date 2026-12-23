//! The name of one open listing, as a type of its own.
//!
//! A listing id, a volume id, and an operation id are all opaque text, and they sit
//! side by side in many signatures. As `&str`s they're interchangeable to the
//! compiler; as types they aren't. Only the IPC boundary sees a bare `String`, which
//! it wraps on the way in, so the generated bindings never name this type.

use std::fmt;

/// One open listing's id: the frontend mints it per navigation, and the engine
/// keys the listing's cache entry, its diffs, and its events on it.
///
/// One door in: [`from_wire`](Self::from_wire), at the IPC boundary. Tests take
/// `testing::test_listing_id`. ❌ No `From<String>`, `Deserialize`, `Deref`, or
/// `Borrow<str>`: a volume id or a path would pass as a listing's id through each.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ListingId(String);

impl ListingId {
    /// An id the frontend minted, coming back as text: an IPC argument. ❌ Never for text
    /// assembled here, and never past the IPC boundary: code further in holds the id already.
    pub fn from_wire(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// [`from_wire`](Self::from_wire), for the callers that still hold text past the boundary.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as the frontend spells it.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ListingId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
