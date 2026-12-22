//! [`VolumeId`]: a volume's identity as a type only the funnel can mint.

use std::borrow::Borrow;
use std::fmt;

use serde::{Serialize, Serializer};

/// Which volume a path, an index, a grant, or a registration belongs to.
///
/// Two disks sharing one id send deletes to the wrong one, so an id can't be built by hand.
/// It comes from one of two places:
///
/// - **minted** by a function in [`volume::ids`](super), the only code that reaches the
///   private constructor;
/// - **adopted** by [`VolumeId::from_wire`], for text that already IS an id.
///
/// ❌ No `From<String>`, `FromStr`, `Default`, or `Deserialize`: each is a way in that no
/// search finds. A stored struct opts its field in with [`stored_volume_id`]. ❌ No `Deref`
/// or `AsRef<str>`: an id would pass as any `&str`, a path included.
///
/// On the wire and in every store it's a plain string, and `bindings.ts` calls it `string`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct VolumeId(String);

impl VolumeId {
    /// Wraps the text a funnel function assembled. Visible to `ids` alone.
    pub(super) fn minted(id: String) -> Self {
        Self(id)
    }

    /// An id that was minted before and comes back as text: an IPC argument, a store row, a
    /// setting. ❌ Never for text assembled here: that's a function in
    /// [`volume::ids`](super).
    pub fn from_wire(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    /// The id as text, for a log line, a file name, the store, or the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The edges of #1871's sweep: where an id meets a declaration that still says `String` or
/// `&str`. A slice that types the declaration deletes the call, and the last slice deletes
/// this block. ❌ Never a new caller in code that's already typed.
impl VolumeId {
    /// A minted id that reached here through a declaration still typed as text.
    /// [`from_wire`](Self::from_wire) is for text that really was serialized.
    pub fn from_unswept(id: &str) -> Self {
        Self(id.to_owned())
    }

    /// The id for a declaration still typed as text.
    pub fn into_unswept(self) -> String {
        self.0
    }
}

/// Lets a map keyed by `VolumeId` answer a lookup by `&str`. Sound because the id hashes and
/// compares exactly as its text does.
impl Borrow<str> for VolumeId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VolumeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for VolumeId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl specta::Type for VolumeId {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
    }
}

/// Reads a [`VolumeId`] back in a struct a store persists:
/// `#[serde(with = "cmdr_fs::volume::stored_volume_id")]` on the field. The stored form is
/// the plain string.
///
/// Spelled out per field because [`VolumeId`] has no `Deserialize` of its own.
pub mod stored_volume_id {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::VolumeId;

    /// Writes the id as its text.
    pub fn serialize<S: Serializer>(id: &VolumeId, serializer: S) -> Result<S::Ok, S::Error> {
        id.serialize(serializer)
    }

    /// Adopts the stored text ([`VolumeId::from_wire`]).
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<VolumeId, D::Error> {
        String::deserialize(deserializer).map(VolumeId::from_wire)
    }
}

#[cfg(test)]
#[path = "volume_id_test.rs"]
mod volume_id_test;
