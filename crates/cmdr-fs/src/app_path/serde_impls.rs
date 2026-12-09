//! The wire: an app path is a plain JSON string, byte-identical to the `String` it replaces,
//! and `bindings.ts` names it `string`.
//!
//! Written as [`AppPath::to_text`] and read back through [`AppPathBuf::from_text`], the pair
//! every store and the app's literal-reading doors use (#1524), so a path that crosses to the
//! frontend and back is the path it was, whether a door or this impl reads it. Both directions
//! are the value's own spelling, escapes and all (live since 10f), so a name that isn't Unicode
//! text crosses losslessly, ❌ never as a U+FFFD look-alike that could name a different, real
//! file.
//!
//! `Deserialize` reads with this host's flavor, so an in-process format can't carry a path the
//! type would refuse. Persisted DTOs keep their `String` fields (no store migrates).

use std::borrow::Cow;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{AppName, AppNameBuf, AppPath, AppPathBuf};

impl Serialize for AppPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.wire())
    }
}

impl Serialize for AppPathBuf {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.wire())
    }
}

impl Serialize for AppName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.wire())
    }
}

impl Serialize for AppNameBuf {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.wire())
    }
}

/// A name reads back through the listed-name door, [`AppName::to_text`]'s exact inverse: the
/// name's own spelling, escapes live.
impl<'de> Deserialize<'de> for AppNameBuf {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        AppName::from_listed_text(&text)
            .map(Cow::into_owned)
            .map_err(D::Error::custom)
    }
}

impl specta::Type for AppNameBuf {
    fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
        <String as specta::Type>::definition(types)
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
