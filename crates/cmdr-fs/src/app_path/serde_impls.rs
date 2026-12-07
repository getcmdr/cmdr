//! The wire: an app path is a plain JSON string, byte-identical to the `String` it replaces,
//! and `bindings.ts` names it `string`.
//!
//! Written as [`AppPath::to_text`] and read back through [`AppPathBuf::from_text`], the pair
//! every store and the app's literal-reading doors use (#1524), so a path that crosses to the
//! frontend and back is the path it was, whether a door or this impl reads it. While escapes
//! aren't live a name literally holding an escape-range code point writes that code point,
//! ❌ never its escaped spelling (which `from_text` would read as sixteen escapes, a path naming
//! no file, as the desktop app's `app_text::parse` does).
//!
//! A name `to_text` refuses (not Unicode text, which only a bridge value holds while escapes
//! are off) writes its own escaped spelling, losslessly: ❌ never a U+FFFD look-alike, which
//! could name a different, real file. Read back before escapes are live, that text reads as
//! literal and names no file (unless one literally named with those code points sits beside
//! it, the reverse of the operation log's N7 case), so such a value is a miss, not a wrong
//! hit. Once escapes are live both directions are the value's own spelling.
//!
//! `Deserialize` reads with this host's flavor, so an in-process format can't carry a path the
//! type would refuse. Persisted DTOs keep their `String` fields (no store migrates).

use std::borrow::Cow;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{AppPath, AppPathBuf};

/// The text `path` crosses the wire as: [`AppPath::to_text`], or for a name no literal text
/// spells, the value's own escaped spelling.
fn wire_text(path: &AppPath) -> Cow<'_, str> {
    path.to_text().unwrap_or(Cow::Borrowed(path.as_str()))
}

impl Serialize for AppPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&wire_text(self))
    }
}

impl Serialize for AppPathBuf {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&wire_text(self))
    }
}

impl<'de> Deserialize<'de> for AppPathBuf {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        AppPathBuf::from_text(&text).map_err(D::Error::custom)
    }
}

impl specta::Type for AppPathBuf {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
    }
}
