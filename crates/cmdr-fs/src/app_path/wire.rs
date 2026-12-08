//! The WIRE text of an app path or name, and the comparisons that read it.
//!
//! [`AppPath::wire`] and [`AppName::wire`] answer the text a value crosses IPC and a store as:
//! [`AppPath::to_text`], or for a name no literal text spells (only a bridge value while escapes
//! are off) the value's own escaped spelling, ❌ never a U+FFFD look-alike. It's what `Serialize`
//! writes, and for every value a listed row's text made (`AppPath::from_listed_row`,
//! `AppName::from_listed_text`) it's that text byte for byte, so a carrier that held a `String`
//! and now holds the typed value hands out the same bytes (`wire_test.rs` pins it). It's the
//! replacement for `Display` that `docs/specs/app-path-gate.md` names: an EXIT back to text, so
//! the gate's second half bans it by type, with a reasoned `expect` at the IPC, store, and log
//! exits.
//!
//! The `PartialEq<str>` family compares that same wire text, exactly, as the `String` it
//! replaces compared: `entry.name == "a.txt"` means what it meant. A comparison hands no text
//! out, so it isn't an exit. ❌ Never read it as a path comparison: `"/a/" != AppPath("/a")` by
//! text, while `Eq` between two app paths is component-wise.

use std::borrow::Cow;

use super::text::spelled_text_in;
use super::{AppName, AppNameBuf, AppPath, AppPathBuf, NotAnAppPath};

impl AppPath {
    /// The text this path crosses IPC and a store as: [`Self::to_text`], or for a name no
    /// literal text spells, its own escaped spelling. Borrowed for every path holding no escape.
    /// What a `FileEntry.path` row's `String` held, byte for byte. An exit back to text: a
    /// person reads [`Self::shown`], a log takes `LogPrivate`, and an OS takes `to_native`.
    pub fn wire(&self) -> Cow<'_, str> {
        self.to_text().unwrap_or(Cow::Borrowed(self.as_str()))
    }
}

impl AppName {
    /// The text this name is stored and sent as, [`AppPath::to_text`]'s rule for one name: the
    /// name's own spelling once escapes are live, until then its literal text, which
    /// [`AppName::from_listed_text`] reads back.
    ///
    /// # Errors
    ///
    /// [`NotAnAppPath::NotUnicode`] while escapes aren't live, for a name that isn't Unicode
    /// text.
    pub fn to_text(&self) -> Result<Cow<'_, str>, NotAnAppPath> {
        spelled_text_in(self.as_str(), super::ESCAPES_LIVE)
    }

    /// [`AppPath::wire`] for one name: what a `FileEntry.name`'s `String` held, byte for byte.
    pub fn wire(&self) -> Cow<'_, str> {
        self.to_text().unwrap_or(Cow::Borrowed(self.as_str()))
    }
}

/// `PartialEq` between a typed value and text, both ways, by the typed value's wire text.
macro_rules! eq_by_wire_text {
    ($($typed:ty),+) => {$(
        impl PartialEq<str> for $typed {
            fn eq(&self, other: &str) -> bool {
                self.wire() == other
            }
        }
        impl PartialEq<&str> for $typed {
            fn eq(&self, other: &&str) -> bool {
                self.wire() == *other
            }
        }
        impl PartialEq<String> for $typed {
            fn eq(&self, other: &String) -> bool {
                self.wire() == other.as_str()
            }
        }
        impl PartialEq<$typed> for str {
            fn eq(&self, other: &$typed) -> bool {
                other == self
            }
        }
        impl PartialEq<$typed> for &str {
            fn eq(&self, other: &$typed) -> bool {
                other == *self
            }
        }
        impl PartialEq<$typed> for String {
            fn eq(&self, other: &$typed) -> bool {
                other == self.as_str()
            }
        }
        impl PartialEq<Cow<'_, str>> for $typed {
            fn eq(&self, other: &Cow<'_, str>) -> bool {
                self.wire() == other.as_ref()
            }
        }
    )+};
}

eq_by_wire_text!(AppPath, AppPathBuf, AppName, AppNameBuf);

#[cfg(test)]
#[path = "wire_test.rs"]
mod tests;
